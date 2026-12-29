//! The library file's tables. `PRAGMA user_version` says which version a file has; an older one
//! is brought up to date when it is opened.

use std::path::Path;
use std::time::Duration;

use rusqlite::Connection;

pub(super) const SCHEMA: &str = "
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

/// Version 9: the album that an album is in (`albums.rs`), and names that are one album's only in the same
/// place. That takes a new table. The one with the albums' pictures is made anew first, as the old
/// albums would take their pictures' places with them when they go. (Renaming a table changes what others
/// say of it too.) No number is used again: Undo may still know an album that is gone. What another program
/// left, of a picture or an album that isn't there, stays behind: the new tables wouldn't take it.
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
pub(super) const VERSION: i64 = 9;

/// Which Apertiph a library file is from.
pub(super) enum Age {
    /// It has no tables yet.
    New,
    Old,
    Current,
    FromNewerApertiph,
}

fn version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
}

pub(super) fn age(conn: &Connection) -> rusqlite::Result<Age> {
    Ok(match version(conn)? {
        ..1 => Age::New,
        1..VERSION => Age::Old,
        VERSION => Age::Current,
        _ => Age::FromNewerApertiph,
    })
}

/// Makes the tables a new file needs, and brings an older one up to date: all of it, or nothing. First
/// `keep` is called for an older one, while nobody else can change it. (Another Apertiph may do the same at
/// the same time: the version counts that is there once it's this one's turn.)
pub(super) fn bring_up_to_date(
    conn: &Connection,
    keep: impl FnOnce() -> rusqlite::Result<()>,
) -> rusqlite::Result<()> {
    if version(conn)? >= VERSION {
        return Ok(());
    }
    // The other one may take its time, with a large library; it isn't a reason to fail.
    conn.busy_timeout(Duration::from_secs(60))?;
    let tx = super::begin(conn)?;
    let from = version(&tx)?;
    if from < VERSION {
        if from > 0 {
            keep()?;
        }
        upgrade(&tx, from, VERSION)?;
        tx.commit()?;
    } else {
        drop(tx);
    }
    conn.busy_timeout(super::WAIT_FOR_LOCK)
}

/// The steps from one version to another, in a transaction of the caller's.
pub(super) fn upgrade(tx: &Connection, from: i64, to: i64) -> rusqlite::Result<()> {
    for version in from + 1..=to {
        match version {
            1 => tx.execute_batch(SCHEMA)?,
            2 => tx.execute_batch(SCHEMA_V2)?,
            3 => tx.execute_batch(SCHEMA_V3)?,
            4 => added_by_arrival(tx)?,
            // Pictures are known by their first bytes too, not only their name: every folder is looked
            // into again once (a folder is otherwise only when its date changes).
            5 => tx.execute_batch("UPDATE folders SET mtime = 0")?,
            // Place names looked up online (`places::place`), by position to 3 decimals.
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
            8 => albums_only_point(tx)?,
            _ => tx.execute_batch(SCHEMA_V9)?,
        }
    }
    tx.pragma_update(None, "user_version", to)
}

/// Version 8: an album only points to pictures. `outside`: one that lies where no scan looks (outside
/// the library's folders), which has an entry of its own. `trashed`: Apertiph itself put it in the trash.
/// `stands_in_for`: the picture that is gone and whose place in the album this copy of it has.
/// `albums.folder`, where an album's pictures were copied to, is gone. (The new indexes on
/// `album_pictures`: whether a picture is in an album is asked of each one outside, and the last place
/// for each that is added.)
fn albums_only_point(tx: &Connection) -> rusqlite::Result<()> {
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
    // Those in albums whose folder was taken out of the library: they may well be where they were.
    let roots = super::roots(tx)?;
    let in_albums: Vec<(i64, String)> = tx
        .prepare("SELECT id, path FROM pictures WHERE id IN (SELECT picture FROM album_pictures)")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (id, path) in in_albums {
        let path = Path::new(&path);
        if path.is_absolute() && !super::is_scanned(&roots, path) {
            tx.execute("UPDATE pictures SET outside = 1 WHERE id = ?1", [id])?;
        }
    }
    Ok(())
}

/// Version 4: `added` is when the file came to the computer (`arrived_of`), not when Apertiph first
/// saw it: pictures from a folder added to the library aren't all "Recently Added".
fn added_by_arrival(conn: &Connection) -> rusqlite::Result<()> {
    let rows: Vec<(i64, String)> = {
        let mut st = conn.prepare("SELECT id, path FROM pictures")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    for (id, path) in rows {
        if let Ok(meta) = std::fs::metadata(&path) {
            conn.execute(
                "UPDATE pictures SET added = MIN(COALESCE(added, ?2), ?2) WHERE id = ?1",
                rusqlite::params![id, super::arrived_of(&meta)],
            )?;
        }
    }
    Ok(())
}
