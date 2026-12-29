//! The library file's tables. `PRAGMA user_version` says which version a file has; an older one
//! is brought up to date when it is opened.

use std::path::Path;

use rusqlite::Connection;

pub(super) const SCHEMA_V1: &str = "
    CREATE TABLE IF NOT EXISTS roots (path TEXT PRIMARY KEY);
    CREATE TABLE IF NOT EXISTS folders (path TEXT PRIMARY KEY, mtime INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS pictures (
        id INTEGER PRIMARY KEY,
        path TEXT NOT NULL UNIQUE,
        folder TEXT NOT NULL,
        size INTEGER NOT NULL,
        mtime INTEGER NOT NULL,
        taken INTEGER,
        fingerprint TEXT NOT NULL,
        missing_since INTEGER
    );
    CREATE INDEX IF NOT EXISTS pictures_folder ON pictures(folder);
    CREATE INDEX IF NOT EXISTS pictures_fingerprint ON pictures(fingerprint);
";

/// Version 2: what only the library knows (ratings, favourites, tags, albums), and when
/// each picture was first seen.
const SCHEMA_V2: &str = "
    ALTER TABLE pictures ADD COLUMN rating INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE pictures ADD COLUMN favourite INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE pictures ADD COLUMN added INTEGER;
    UPDATE pictures SET added = mtime;
    CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE);
    CREATE TABLE picture_tags (
        picture INTEGER NOT NULL REFERENCES pictures(id) ON DELETE CASCADE,
        tag INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
        PRIMARY KEY (picture, tag)
    );
    CREATE TABLE albums (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE, created INTEGER);
    CREATE TABLE album_pictures (
        album INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
        picture INTEGER NOT NULL REFERENCES pictures(id) ON DELETE CASCADE,
        position INTEGER NOT NULL,
        PRIMARY KEY (album, picture)
    );
";

/// Version 3: the folder an album copies pictures from outside the library into.
const SCHEMA_V3: &str = "ALTER TABLE albums ADD COLUMN folder TEXT;";

/// Version 9: albums in albums (`albums.rs`). `parent` is the album that an album is in, and a name must be
/// unique only within the same parent. SQLite can't change that rule in a table, so `albums` is made anew.
/// `album_pictures` is made anew first: its rows would be deleted together with the old `albums`.
/// (Renaming a table also changes the references to it in other tables.) `AUTOINCREMENT`: no id is used
/// twice, as Undo may still know a deleted album by its id. Rows that another program left, for a picture or
/// an album that doesn't exist, aren't copied: the new tables would refuse them.
const SCHEMA_V9: &str = "
    CREATE TABLE new_albums (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL COLLATE NOCASE,
        created INTEGER,
        parent INTEGER REFERENCES new_albums(id) ON DELETE CASCADE
    );
    INSERT INTO new_albums (id, name, created) SELECT id, name, created FROM albums;
    CREATE TABLE new_album_pictures (
        album INTEGER NOT NULL REFERENCES new_albums(id) ON DELETE CASCADE,
        picture INTEGER NOT NULL REFERENCES pictures(id) ON DELETE CASCADE,
        position INTEGER NOT NULL,
        stands_in_for INTEGER REFERENCES pictures(id) ON DELETE SET NULL,
        PRIMARY KEY (album, picture)
    );
    INSERT INTO new_album_pictures (album, picture, position, stands_in_for)
        SELECT album, picture, position, (SELECT id FROM pictures WHERE id = stands_in_for) FROM album_pictures
        WHERE album IN (SELECT id FROM albums) AND picture IN (SELECT id FROM pictures);
    DROP TABLE album_pictures;
    DROP TABLE albums;
    ALTER TABLE new_albums RENAME TO albums;
    ALTER TABLE new_album_pictures RENAME TO album_pictures;
    CREATE UNIQUE INDEX albums_place ON albums(COALESCE(parent, 0), name);
    CREATE INDEX album_pictures_picture ON album_pictures(picture);
    CREATE INDEX album_pictures_position ON album_pictures(album, position);
    CREATE INDEX album_pictures_stands_in_for ON album_pictures(stands_in_for)
        WHERE stands_in_for IS NOT NULL;
";

/// The version of the tables that this Apertiph works with.
pub(super) const SCHEMA_VERSION: i64 = 9;

/// Runs the steps from version `from` to version `to`. The caller has begun the transaction
/// (`Tables::upgrade`).
pub(super) fn upgrade(tx: &Connection, from: i64, to: i64) -> rusqlite::Result<()> {
    for version in from + 1..=to {
        match version {
            1 => tx.execute_batch(SCHEMA_V1)?,
            2 => tx.execute_batch(SCHEMA_V2)?,
            3 => tx.execute_batch(SCHEMA_V3)?,
            4 => set_added_from_arrival(tx)?,
            // Pictures are now also recognised by their first bytes, not only by their name. So every folder is
            // looked into once more (a scan otherwise only looks into a folder whose date changed).
            5 => tx.execute_batch("UPDATE folders SET mtime = 0")?,
            // Place names looked up online (`places::place_at`), by position to 3 decimals.
            6 => tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS places (
                     lat INTEGER NOT NULL, lon INTEGER NOT NULL, name TEXT NOT NULL, country TEXT NOT NULL,
                     PRIMARY KEY (lat, lon))",
            )?,
            // A picture's quick edits (`SavedEdits`).
            7 => tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS edits (
                     picture INTEGER PRIMARY KEY REFERENCES pictures(id) ON DELETE CASCADE,
                     svg TEXT NOT NULL,
                     fingerprint TEXT NOT NULL)",
            )?,
            8 => make_albums_point_to_pictures(tx)?,
            _ => tx.execute_batch(SCHEMA_V9)?,
        }
    }
    Ok(())
}

/// Version 8: an album only points to pictures. The new columns:
/// - `outside`: the file lies where no scan looks (outside the library's folders).
/// - `trashed`: Apertiph itself put the file in the trash.
/// - `stands_in_for`: the missing picture whose place in the album this copy of it has.
///
/// `albums.folder`, where an album's pictures were copied to, is removed. The new indexes on
/// `album_pictures` make two frequent questions fast: whether a picture is in an album (asked for each one
/// outside), and which position in an album is the last (asked for each one added).
fn make_albums_point_to_pictures(tx: &Connection) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE pictures ADD COLUMN outside INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE pictures ADD COLUMN trashed INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE albums DROP COLUMN folder;
         CREATE INDEX pictures_outside ON pictures(path) WHERE outside;
         CREATE INDEX album_pictures_picture ON album_pictures(picture);
         CREATE INDEX album_pictures_position ON album_pictures(album, position);
         ALTER TABLE album_pictures ADD COLUMN
             stands_in_for INTEGER REFERENCES pictures(id) ON DELETE SET NULL;
         CREATE INDEX album_pictures_stands_in_for ON album_pictures(stands_in_for)
             WHERE stands_in_for IS NOT NULL;",
    )?;
    // Pictures in albums whose folder was taken out of the library: their files may still be there.
    let roots = super::roots(tx)?;
    let pictures_in_albums: Vec<(i64, String)> = tx
        .prepare("SELECT id, path FROM pictures WHERE id IN (SELECT picture FROM album_pictures)")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (id, path) in pictures_in_albums {
        let path = Path::new(&path);
        if path.is_absolute() && !super::is_in_scanned_folder(&roots, path) {
            tx.execute("UPDATE pictures SET outside = 1 WHERE id = ?1", [id])?;
        }
    }
    Ok(())
}

/// Version 4: `added` is when the file came to the computer (`arrival_secs`), not when Apertiph first
/// saw it: pictures from a folder added to the library aren't all "Recently Added".
fn set_added_from_arrival(conn: &Connection) -> rusqlite::Result<()> {
    let pictures: Vec<(i64, String)> = {
        let mut statement = conn.prepare("SELECT id, path FROM pictures")?;
        statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<Result<_, _>>()?
    };
    for (id, path) in pictures {
        if let Ok(metadata) = std::fs::metadata(&path) {
            conn.execute(
                "UPDATE pictures SET added = MIN(COALESCE(added, ?2), ?2) WHERE id = ?1",
                rusqlite::params![id, super::arrival_secs(&metadata)],
            )?;
        }
    }
    Ok(())
}
