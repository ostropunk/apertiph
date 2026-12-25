//! The library file's tables. `PRAGMA user_version` says which version a file has; an older one
//! is brought up to date when it is opened.

use std::path::Path;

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

/// Version 2: what only the library knows (ratings, favourites, tags, gathered albums), and when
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

/// The version of the tables that this Snaps works with.
const VERSION: i64 = 8;

/// Which Snaps a library file is from.
pub(super) enum Age {
    /// It has no tables yet.
    New,
    Old,
    Current,
    FromNewerSnaps,
}

pub(super) fn age(conn: &Connection) -> rusqlite::Result<Age> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    Ok(match version {
        ..1 => Age::New,
        1..VERSION => Age::Old,
        VERSION => Age::Current,
        _ => Age::FromNewerSnaps,
    })
}

/// Makes the tables a new file needs, and brings an older file up to date (each step at once).
pub(super) fn bring_up_to_date(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(SCHEMA)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < 2 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V2} PRAGMA user_version = 2; COMMIT;"))?;
    }
    if version < 3 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V3} PRAGMA user_version = 3; COMMIT;"))?;
    }
    if version < 4 {
        added_by_arrival(conn)?;
    }
    if version < 5 {
        // Version 5: pictures are known by their first bytes too, not only their name: every
        // folder is looked into again once (a folder is otherwise only when its date changes).
        conn.execute_batch("BEGIN; UPDATE folders SET mtime = 0; PRAGMA user_version = 5; COMMIT;")?;
    }
    if version < 6 {
        // Version 6: place names looked up online (`places::place`), by position to 3 decimals.
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE IF NOT EXISTS places (
                 lat INTEGER NOT NULL, lon INTEGER NOT NULL, name TEXT NOT NULL, country TEXT NOT NULL,
                 PRIMARY KEY (lat, lon));
             PRAGMA user_version = 6;
             COMMIT;",
        )?;
    }
    if version < 7 {
        // Version 7: a picture's quick edits (`SavedEdits`).
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE IF NOT EXISTS edits (
                 picture INTEGER PRIMARY KEY REFERENCES pictures(id) ON DELETE CASCADE,
                 svg TEXT NOT NULL,
                 fingerprint TEXT NOT NULL);
             PRAGMA user_version = 7;
             COMMIT;",
        )?;
    }
    if version < 8 {
        albums_only_point(conn)?;
    }
    Ok(())
}

/// Version 8: an album only points to pictures. `outside`: one that lies where no scan looks (outside
/// the library's folders), which has an entry of its own. `trashed`: Snaps itself put it in the trash.
/// `albums.folder`, where an album's pictures were copied to, is gone. (The new indexes on
/// `album_pictures`: whether a picture is in an album is asked of each one outside, and the last place
/// for each that is added.)
fn albums_only_point(conn: &Connection) -> rusqlite::Result<()> {
    let tx = super::begin(conn)?;
    if tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? >= 8 {
        return Ok(()); // another Snaps was faster
    }
    tx.execute_batch(
        "ALTER TABLE pictures ADD COLUMN outside INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE pictures ADD COLUMN trashed INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE albums DROP COLUMN folder;
         CREATE INDEX pictures_outside ON pictures(path) WHERE outside;
         CREATE INDEX album_pictures_picture ON album_pictures(picture);
         CREATE INDEX album_pictures_position ON album_pictures(album, position);",
    )?;
    // Those in albums whose folder was taken out of the library: they may well be where they were.
    let roots = super::roots(&tx)?;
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
    tx.execute_batch("PRAGMA user_version = 8")?;
    tx.commit()
}

/// Version 4: `added` is when the file came to the computer (`arrived_of`), not when Snaps first
/// saw it: pictures from a folder added to the library aren't all "Recently Added".
fn added_by_arrival(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("BEGIN")?;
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
    conn.execute_batch("PRAGMA user_version = 4; COMMIT;")
}
