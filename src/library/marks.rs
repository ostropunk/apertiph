//! What only the library knows about pictures: ratings, favourites, tags and gathered albums;
//! and keeping it when Snaps moves a file or it goes missing.
//!
//! All of these take paths; pictures the library doesn't hold (outside its folders) are skipped.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, ToSql, params};

use super::scan::WHOLE;
use super::{REWRITE_SECS, begin, now, text};

/// The library's record of a picture, if it holds one.
fn id_of(conn: &Connection, path: &Path) -> rusqlite::Result<Option<i64>> {
    conn.prepare_cached("SELECT id FROM pictures WHERE path = ?1")?
        .query_row([path.to_string_lossy()], |r| r.get(0))
        .optional()
}

/// The ids of those pictures that the library holds: they stay when a picture is renamed.
pub fn ids_of(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<Vec<i64>> {
    paths.iter().filter_map(|p| id_of(conn, p).transpose()).collect()
}

/// Whether a row of `pictures` has something that only the library knows, in SQL.
pub(super) const HAS_MARKS: &str = "(rating > 0 OR favourite
     OR EXISTS (SELECT 1 FROM picture_tags WHERE picture = pictures.id)
     OR EXISTS (SELECT 1 FROM album_pictures WHERE picture = pictures.id)
     OR EXISTS (SELECT 1 FROM edits WHERE picture = pictures.id))";

/// Gives the picture `to` the rating, the tags, the places in albums and the quick edits that `from`
/// has.
pub(super) fn copy_marks(conn: &Connection, from: i64, to: i64) -> rusqlite::Result<()> {
    for sql in [
        "UPDATE pictures SET (rating, favourite) = (SELECT rating, favourite FROM pictures WHERE id = ?1)
         WHERE id = ?2",
        "INSERT OR IGNORE INTO picture_tags (picture, tag)
         SELECT ?2, tag FROM picture_tags WHERE picture = ?1",
        "INSERT OR IGNORE INTO album_pictures (album, picture, position)
         SELECT album, ?2, position FROM album_pictures WHERE picture = ?1",
        "INSERT OR IGNORE INTO edits (picture, svg, fingerprint)
         SELECT ?2, svg, fingerprint FROM edits WHERE picture = ?1",
    ] {
        conn.execute(sql, [from, to])?;
    }
    Ok(())
}

/// Runs `sql` for each picture of `paths` the library holds (its id `?1`, then `args`), in one
/// transaction: one write to disk, not one a picture. Gives how many pictures it holds, and how
/// many rows changed.
fn each_picture(
    conn: &Connection,
    paths: &[PathBuf],
    sql: &str,
    args: &[&dyn ToSql],
) -> rusqlite::Result<(usize, usize)> {
    let tx = begin(conn)?;
    let ids = ids_of(&tx, paths)?;
    let mut changed = 0;
    {
        let mut st = tx.prepare_cached(sql)?;
        for id in &ids {
            let all: Vec<&dyn ToSql> =
                std::iter::once(id as &dyn ToSql).chain(args.iter().copied()).collect();
            changed += st.execute(all.as_slice())?;
        }
    }
    tx.commit()?;
    Ok((ids.len(), changed))
}

/// Puts a picture (`?2`) at the end of an album (`?1`); nothing if it's in it already.
pub(super) const APPEND_TO_ALBUM: &str = "INSERT OR IGNORE INTO album_pictures (album, picture, position)
     VALUES (?1, ?2, (SELECT COALESCE(MAX(position), 0) + 1 FROM album_pictures WHERE album = ?1))";

pub fn set_rating(conn: &Connection, paths: &[PathBuf], rating: u8) -> rusqlite::Result<usize> {
    let sql = "UPDATE pictures SET rating = ?2 WHERE id = ?1";
    Ok(each_picture(conn, paths, sql, params![rating.min(5)])?.0)
}

pub fn set_favourite(conn: &Connection, paths: &[PathBuf], on: bool) -> rusqlite::Result<usize> {
    Ok(each_picture(conn, paths, "UPDATE pictures SET favourite = ?2 WHERE id = ?1", params![on])?.0)
}

/// Trims, folds runs of spaces; empty is no name.
pub fn clean_name(name: &str) -> Option<String> {
    let n = name.split_whitespace().collect::<Vec<_>>().join(" ");
    (!n.is_empty()).then_some(n)
}

pub fn add_tag(conn: &Connection, paths: &[PathBuf], name: &str) -> rusqlite::Result<usize> {
    let Some(name) = clean_name(name) else { return Ok(0) };
    conn.execute("INSERT OR IGNORE INTO tags (name) VALUES (?1)", [&name])?;
    let tag: i64 = conn.query_row("SELECT id FROM tags WHERE name = ?1", [&name], |r| r.get(0))?;
    let sql = "INSERT OR IGNORE INTO picture_tags (picture, tag) VALUES (?1, ?2)";
    Ok(each_picture(conn, paths, sql, params![tag])?.0)
}

pub fn remove_tag(conn: &Connection, paths: &[PathBuf], name: &str) -> rusqlite::Result<usize> {
    let sql = "DELETE FROM picture_tags WHERE picture = ?1 AND tag = (SELECT id FROM tags WHERE name = ?2)";
    let (held, _) = each_picture(conn, paths, sql, params![name])?;
    // A tag no picture carries any more is gone.
    conn.execute("DELETE FROM tags WHERE id NOT IN (SELECT tag FROM picture_tags)", [])?;
    Ok(held)
}

/// A tag or album with how many shown pictures it holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub id: i64,
    pub name: String,
    pub count: usize,
}

fn named(conn: &Connection, sql: &str) -> rusqlite::Result<Vec<Named>> {
    let mut st = conn.prepare(sql)?;
    let rows = st.query_map([], |r| {
        Ok(Named { id: r.get(0)?, name: r.get(1)?, count: r.get::<_, i64>(2)? as usize })
    })?;
    rows.collect()
}

pub fn tags(conn: &Connection) -> rusqlite::Result<Vec<Named>> {
    named(
        conn,
        "SELECT t.id, t.name, COUNT(p.id) FROM tags t
         LEFT JOIN picture_tags pt ON pt.tag = t.id
         LEFT JOIN pictures p ON p.id = pt.picture AND p.missing_since IS NULL
         GROUP BY t.id ORDER BY t.name COLLATE NOCASE",
    )
}

pub fn albums(conn: &Connection) -> rusqlite::Result<Vec<Named>> {
    named(
        conn,
        "SELECT a.id, a.name, COUNT(p.id) FROM albums a
         LEFT JOIN album_pictures ap ON ap.album = a.id
         LEFT JOIN pictures p ON p.id = ap.picture AND p.missing_since IS NULL
         GROUP BY a.id ORDER BY a.name COLLATE NOCASE",
    )
}

/// Tags on any of `paths`, each with how many of them carry it.
pub fn tags_of(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<Vec<(String, usize)>> {
    let ids = ids_of(conn, paths)?;
    let mut counts: Vec<(String, usize)> = vec![];
    let mut st = conn.prepare_cached(
        "SELECT t.name FROM tags t JOIN picture_tags pt ON pt.tag = t.id WHERE pt.picture = ?1",
    )?;
    for id in ids {
        for name in st.query_map([id], |r| r.get::<_, String>(0))? {
            let name = name?;
            match counts.iter_mut().find(|(n, _)| *n == name) {
                Some(c) => c.1 += 1,
                None => counts.push((name, 1)),
            }
        }
    }
    counts.sort_by_key(|c| c.0.to_lowercase());
    Ok(counts)
}

pub fn create_album(conn: &Connection, name: &str) -> rusqlite::Result<Option<i64>> {
    let Some(name) = clean_name(name) else { return Ok(None) };
    let n =
        conn.execute("INSERT OR IGNORE INTO albums (name, created) VALUES (?1, ?2)", params![name, now()])?;
    if n == 0 {
        return Ok(None); // the name is taken
    }
    Ok(Some(conn.last_insert_rowid()))
}

/// False if the name is empty or another album has it.
pub fn rename_album(conn: &Connection, id: i64, name: &str) -> rusqlite::Result<bool> {
    let Some(name) = clean_name(name) else { return Ok(false) };
    let taken: Option<i64> =
        conn.query_row("SELECT id FROM albums WHERE name = ?1", [&name], |r| r.get(0)).optional()?;
    if taken.is_some_and(|t| t != id) {
        return Ok(false);
    }
    conn.execute("UPDATE albums SET name = ?2 WHERE id = ?1", params![id, name])?;
    Ok(true)
}

/// Whether the library has this picture (not missing): one with the same `fingerprint` (which is
/// only a part of the file), and then every byte of it.
pub fn has_same_picture(conn: &Connection, file: &Path, fingerprint: &str) -> rusqlite::Result<bool> {
    let mut st =
        conn.prepare_cached("SELECT path FROM pictures WHERE fingerprint = ?1 AND missing_since IS NULL")?;
    let alike: Vec<String> = st.query_map([fingerprint], |r| r.get(0))?.collect::<Result<_, _>>()?;
    Ok(alike.iter().any(|p| crate::fsx::same_contents(file, Path::new(p)).unwrap_or(false)))
}

/// The album with this name (case doesn't matter).
pub fn album_named(conn: &Connection, name: &str) -> rusqlite::Result<Option<Named>> {
    conn.query_row(
        "SELECT a.id, a.name, (SELECT COUNT(*) FROM album_pictures ap JOIN pictures p ON p.id = ap.picture
                               WHERE ap.album = a.id AND p.missing_since IS NULL)
         FROM albums a WHERE a.name = ?1",
        [name.trim()],
        |r| Ok(Named { id: r.get(0)?, name: r.get(1)?, count: r.get::<_, i64>(2)? as usize }),
    )
    .optional()
}

/// The folder pictures from outside the library are copied or moved into, for this album.
pub fn album_folder(conn: &Connection, id: i64) -> rusqlite::Result<Option<PathBuf>> {
    let f: Option<String> =
        conn.query_row("SELECT folder FROM albums WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten();
    Ok(f.map(PathBuf::from))
}

pub fn set_album_folder(conn: &Connection, id: i64, folder: &Path) -> rusqlite::Result<()> {
    conn.execute("UPDATE albums SET folder = ?2 WHERE id = ?1", params![id, text(folder)])?;
    Ok(())
}

/// Whether a path is inside one of the library's folders.
pub fn in_library(conn: &Connection, path: &Path) -> rusqlite::Result<bool> {
    Ok(super::roots(conn)?.iter().any(|r| path.starts_with(r)))
}

/// Whether the library has a record of this picture (found by a scan, not missing).
pub fn known(conn: &Connection, path: &Path) -> rusqlite::Result<bool> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM pictures WHERE path = ?1 AND missing_since IS NULL",
        [path.to_string_lossy()],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

/// The album goes; its pictures stay where they are.
pub fn delete_album(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM albums WHERE id = ?1", [id])?;
    Ok(())
}

/// Puts pictures at the end of an album (those already in it stay where they are).
#[cfg(test)]
pub fn add_to_album(conn: &Connection, album: i64, paths: &[PathBuf]) -> rusqlite::Result<usize> {
    Ok(add_to_album_listed(conn, album, paths)?.len())
}

/// Puts pictures at the end of an album, saying which went in (those already in it stay where
/// they are, and aren't listed).
pub fn add_to_album_listed(
    conn: &Connection,
    album: i64,
    paths: &[PathBuf],
) -> rusqlite::Result<Vec<PathBuf>> {
    let tx = begin(conn)?;
    let mut added = vec![];
    {
        let mut st = tx.prepare_cached(APPEND_TO_ALBUM)?;
        for p in paths {
            let Some(id) = id_of(&tx, p)? else { continue };
            if st.execute(params![album, id])? > 0 {
                added.push(p.clone());
            }
        }
    }
    tx.commit()?;
    Ok(added)
}

/// Where these pictures are in an album (for putting them back after taking them out).
pub fn album_places(
    conn: &Connection,
    album: i64,
    paths: &[PathBuf],
) -> rusqlite::Result<Vec<(PathBuf, i64)>> {
    let mut st = conn.prepare_cached(
        "SELECT ap.position FROM album_pictures ap JOIN pictures p ON p.id = ap.picture
         WHERE ap.album = ?1 AND p.path = ?2",
    )?;
    let mut out = vec![];
    for p in paths {
        if let Some(pos) = st.query_row(params![album, p.to_string_lossy()], |r| r.get(0)).optional()? {
            out.push((p.clone(), pos));
        }
    }
    Ok(out)
}

/// Puts pictures back into an album where they were.
pub fn put_back_in_album(conn: &Connection, album: i64, places: &[(PathBuf, i64)]) -> rusqlite::Result<()> {
    let tx = begin(conn)?;
    {
        let mut st = tx.prepare_cached(
            "INSERT OR IGNORE INTO album_pictures (album, picture, position) VALUES (?1, ?2, ?3)",
        )?;
        for (p, pos) in places {
            if let Some(id) = id_of(&tx, p)? {
                st.execute(params![album, id, pos])?;
            }
        }
    }
    tx.commit()
}

/// Pictures back from the trash: not missing any more (their marks still there).
pub fn came_back(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<()> {
    each_picture(conn, paths, "UPDATE pictures SET missing_since = NULL WHERE id = ?1", &[]).map(|_| ())
}

/// Which of these pictures have this tag.
pub fn with_tag(conn: &Connection, paths: &[PathBuf], name: &str) -> rusqlite::Result<Vec<PathBuf>> {
    let mut st = conn.prepare_cached(
        "SELECT 1 FROM picture_tags pt JOIN pictures p ON p.id = pt.picture JOIN tags t ON t.id = pt.tag
         WHERE p.path = ?1 AND t.name = ?2",
    )?;
    let mut out = vec![];
    for p in paths {
        if st.exists(params![p.to_string_lossy(), name.trim()])? {
            out.push(p.clone());
        }
    }
    Ok(out)
}

pub fn remove_from_album(conn: &Connection, album: i64, paths: &[PathBuf]) -> rusqlite::Result<usize> {
    let sql = "DELETE FROM album_pictures WHERE picture = ?1 AND album = ?2";
    Ok(each_picture(conn, paths, sql, params![album])?.1)
}

/// What only the library knows about one picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    pub rating: u8,
    pub favourite: bool,
    pub tags: Vec<String>,
    pub albums: Vec<String>,
}

/// Where the picture with this id is, as far as the library knows, and its marks.
pub fn place_and_marks(conn: &Connection, id: i64) -> rusqlite::Result<Option<(PathBuf, Marks)>> {
    let place: Option<String> = conn
        .prepare_cached("SELECT path FROM pictures WHERE id = ?1")?
        .query_row([id], |r| r.get(0))
        .optional()?;
    let Some(place) = place.map(PathBuf::from) else { return Ok(None) };
    Ok(marks(conn, &place)?.map(|marks| (place, marks)))
}

pub fn marks(conn: &Connection, path: &Path) -> rusqlite::Result<Option<Marks>> {
    let Some((id, rating, favourite)) = conn
        .query_row(
            "SELECT id, rating, favourite FROM pictures WHERE path = ?1",
            [path.to_string_lossy()],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, bool>(2)?)),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let list = |sql: &str| -> rusqlite::Result<Vec<String>> {
        let mut st = conn.prepare_cached(sql)?;
        let rows = st.query_map([id], |r| r.get(0))?;
        rows.collect()
    };
    Ok(Some(Marks {
        rating: rating as u8,
        favourite,
        tags: list(
            "SELECT t.name FROM tags t JOIN picture_tags pt ON pt.tag = t.id WHERE pt.picture = ?1 ORDER BY t.name COLLATE NOCASE",
        )?,
        albums: list(
            "SELECT a.name FROM albums a JOIN album_pictures ap ON ap.album = a.id WHERE ap.picture = ?1 ORDER BY a.name COLLATE NOCASE",
        )?,
    }))
}

/// A picture's quick edits, as the library keeps them.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedEdits {
    /// The drawing `edits::Edits` reads.
    pub svg: String,
    /// The `whole_fingerprint_now` of the file they were made on; of older ones only the
    /// `fingerprint`, without what is in the middle of the file.
    pub fingerprint: String,
}

impl SavedEdits {
    /// Whether they were made on the file with this `whole_fingerprint_now`. If not, its picture may
    /// have changed, and what was hidden may be somewhere else in it. The file's date says nothing
    /// of that: copying or touching a file changes it, and a program can keep it as it was.
    pub fn are_made_on(&self, file: &str) -> bool {
        let ends = file.split(WHOLE).next().unwrap_or_default();
        !file.is_empty() && (self.fingerprint == file || self.fingerprint == ends)
    }
}

/// None if the picture has no quick edits.
pub fn edits(conn: &Connection, path: &Path) -> rusqlite::Result<Option<SavedEdits>> {
    conn.query_row(
        "SELECT e.svg, e.fingerprint FROM edits e JOIN pictures p ON p.id = e.picture WHERE p.path = ?1",
        [path.to_string_lossy()],
        |r| Ok(SavedEdits { svg: r.get(0)?, fingerprint: r.get(1)? }),
    )
    .optional()
}

/// The pictures that have quick edits.
pub fn edited_pictures(conn: &Connection) -> rusqlite::Result<HashSet<PathBuf>> {
    let mut query = conn.prepare("SELECT p.path FROM edits e JOIN pictures p ON p.id = e.picture")?;
    let paths = query.query_map([], |r| r.get::<_, String>(0).map(PathBuf::from))?;
    paths.collect()
}

/// Keeps the picture's quick edits, or with None takes them away. False if the library doesn't
/// have the picture: nothing was kept.
pub fn set_edits(conn: &Connection, path: &Path, edits: Option<&SavedEdits>) -> rusqlite::Result<bool> {
    let Some(id) = id_of(conn, path)? else { return Ok(false) };
    match edits {
        Some(e) => conn.execute(
            "INSERT OR REPLACE INTO edits (picture, svg, fingerprint) VALUES (?1, ?2, ?3)",
            params![id, e.svg, e.fingerprint],
        )?,
        None => conn.execute("DELETE FROM edits WHERE picture = ?1", [id])?,
    };
    Ok(true)
}

/// A picture that is gone keeps its record and marks, but not its path: another one has that now.
/// If it comes back, a scan finds it by its fingerprint. (What it gets instead starts with no
/// `/`, so it is no file's path.)
pub(super) fn give_up_path(conn: &Connection, path: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE pictures SET path = 'missing:' || id || ':' || path, folder = '',
         missing_since = COALESCE(missing_since, ?2) WHERE path = ?1",
        params![path, now()],
    )?;
    Ok(())
}

/// Snaps moved or renamed a picture: the record follows it (with its marks). A trashed picture
/// that had the new name before keeps its own.
pub fn moved(conn: &Connection, from: &Path, to: &Path) -> rusqlite::Result<()> {
    let folder = to.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let tx = begin(conn)?;
    // (If a scan came first, the record has moved already.)
    if from != to && id_of(&tx, from)?.is_some() {
        give_up_path(&tx, &to.to_string_lossy())?;
    }
    tx.execute(
        "UPDATE pictures SET path = ?2, folder = ?3 WHERE path = ?1",
        params![from.to_string_lossy(), to.to_string_lossy(), folder],
    )?;
    tx.commit()
}

/// Snaps put pictures in the trash, or moved them out of the library: missing (their marks kept, in
/// case they come back). They count as gone for longer than [`REWRITE_SECS`]: no program is about to
/// save them again, so what gets one's name next is another picture.
pub fn mark_missing(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<()> {
    let sql = "UPDATE pictures SET missing_since = ?2 WHERE id = ?1";
    each_picture(conn, paths, sql, params![now() - REWRITE_SECS - 1]).map(|_| ())
}
