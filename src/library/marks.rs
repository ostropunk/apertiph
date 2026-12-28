//! What only the library knows about pictures: ratings, favourites, tags and albums;
//! and keeping it when Apertiph moves a file or it goes missing.
//!
//! All of these take paths; pictures the library doesn't hold (outside its folders) are skipped.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use rusqlite::{Connection, OptionalExtension, ToSql, params};

use super::scan::WHOLE;
use super::{REWRITE_SECS, begin, now, text};

/// The library's record of a picture, if it holds one.
pub(super) fn id_of(conn: &Connection, path: &Path) -> rusqlite::Result<Option<i64>> {
    let Some(path) = text(path) else { return Ok(None) };
    conn.prepare_cached("SELECT id FROM pictures WHERE path = ?1")?.query_row([path], |r| r.get(0)).optional()
}

/// The ids of those pictures that the library holds: they stay when a picture is renamed.
pub fn ids_of(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<Vec<i64>> {
    paths.iter().filter_map(|p| id_of(conn, p).transpose()).collect()
}

/// Whether the row `p` of `pictures` has something that only the library knows, in SQL.
pub(super) fn has_marks(p: &str) -> String {
    format!(
        "({p}.rating > 0 OR {p}.favourite
          OR EXISTS (SELECT 1 FROM picture_tags WHERE picture = {p}.id)
          OR EXISTS (SELECT 1 FROM album_pictures WHERE picture = {p}.id)
          OR EXISTS (SELECT 1 FROM album_pictures WHERE stands_in_for = {p}.id)
          OR EXISTS (SELECT 1 FROM edits WHERE picture = {p}.id))"
    )
}

/// Whether the picture `p` shows in the library: it is there, and if it lies outside the library's
/// folders, something is known of it. (Its last mark or album taken away, it goes; Undo gives them back.)
pub(super) fn is_shown(p: &str) -> String {
    format!("({p}.missing_since IS NULL AND (NOT {p}.outside OR {}))", has_marks(p))
}

/// Whether the picture `p` shows in the album `album`, which has it: also when it is missing, but for
/// one that Apertiph put in the trash, and one whose copy (which got its marks) is in the album. (`CROSS
/// JOIN`: SQLite is to begin with the few pictures with that fingerprint. Left to itself it goes through
/// the whole album for each missing one, which takes seconds when a disk is unplugged.)
pub(super) fn is_shown_in(album: &str, p: &str) -> String {
    format!(
        "({p}.missing_since IS NULL OR NOT {p}.trashed AND NOT EXISTS (
            SELECT 1 FROM pictures twin CROSS JOIN album_pictures twin_place ON twin_place.picture = twin.id
            WHERE twin_place.album = {album} AND twin.missing_since IS NULL
              AND twin.fingerprint = {p}.fingerprint AND twin.fingerprint != ''))"
    )
}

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
        &format!(
            "SELECT a.id, a.name, COUNT(p.id) FROM albums a
             LEFT JOIN album_pictures ap ON ap.album = a.id
             LEFT JOIN pictures p ON p.id = ap.picture AND {}
             GROUP BY a.id ORDER BY a.name COLLATE NOCASE",
            is_shown_in("a.id", "p")
        ),
    )
}

pub fn has_albums(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM albums)", [], |r| r.get(0))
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

/// Whether the library's folders have this picture: one with the same `fingerprint` (which is only a
/// part of the file), and then every byte of it.
pub fn has_same_picture(conn: &Connection, file: &Path, fingerprint: &str) -> rusqlite::Result<bool> {
    let mut st = conn.prepare_cached(
        "SELECT path FROM pictures WHERE fingerprint = ?1 AND missing_since IS NULL AND NOT outside",
    )?;
    let alike: Vec<String> = st.query_map([fingerprint], |r| r.get(0))?.collect::<Result<_, _>>()?;
    Ok(alike.iter().any(|p| crate::fsx::same_contents(file, Path::new(p)).unwrap_or(false)))
}

/// The album with this name (case doesn't matter).
pub fn album_named(conn: &Connection, name: &str) -> rusqlite::Result<Option<Named>> {
    conn.query_row(
        &format!(
            "SELECT a.id, a.name, (SELECT COUNT(*) FROM album_pictures ap
                                   JOIN pictures p ON p.id = ap.picture
                                   WHERE ap.album = a.id AND {})
             FROM albums a WHERE a.name = ?1",
            is_shown_in("a.id", "p")
        ),
        [name.trim()],
        |r| Ok(Named { id: r.get(0)?, name: r.get(1)?, count: r.get::<_, i64>(2)? as usize }),
    )
    .optional()
}

/// Whether the library can keep marks and quick edits of the picture at `path`: it has an entry, or is
/// where the next scan finds it.
pub fn can_have_marks(conn: &Connection, path: &Path) -> rusqlite::Result<bool> {
    Ok(known(conn, path)? || super::is_scanned(&super::roots(conn)?, path))
}

/// Those of `paths` whose files the library knows to be gone.
pub fn missing_of(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<HashSet<PathBuf>> {
    let mut st =
        conn.prepare_cached("SELECT 1 FROM pictures WHERE path = ?1 AND missing_since IS NOT NULL")?;
    let mut missing = HashSet::new();
    for p in paths {
        if st.exists([p.to_string_lossy()])? {
            missing.insert(p.clone());
        }
    }
    Ok(missing)
}

/// Whether the library has a record of this picture (not missing).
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

/// The same as `append_to_album`, in a transaction of its own.
pub fn add_to_album_listed(
    conn: &Connection,
    album: i64,
    paths: &[PathBuf],
) -> rusqlite::Result<Vec<PathBuf>> {
    let tx = begin(conn)?;
    let added = append_to_album(&tx, album, paths)?;
    tx.commit()?;
    Ok(added)
}

/// Puts pictures at the end of an album, saying which went in (those already in it stay where
/// they are, and aren't listed). In a transaction of the caller's.
pub fn append_to_album(tx: &Connection, album: i64, paths: &[PathBuf]) -> rusqlite::Result<Vec<PathBuf>> {
    let mut added = vec![];
    let mut st = tx.prepare_cached(APPEND_TO_ALBUM)?;
    for p in paths {
        let Some(id) = id_of(tx, p)? else { continue };
        if st.execute(params![album, id])? > 0 {
            added.push(p.clone());
        } else {
            keep_beside_original(tx, album, id)?;
        }
    }
    Ok(added)
}

/// The user puts a picture into an album where it only stands in for a missing one: it is to stay when that
/// is back. Each has a place of its own from now on, and the missing one's doesn't show.
fn keep_beside_original(tx: &Connection, album: i64, copy: i64) -> rusqlite::Result<()> {
    for sql in [
        "INSERT OR IGNORE INTO album_pictures (album, picture, position)
         SELECT album, stands_in_for, position FROM album_pictures
         WHERE album = ?1 AND picture = ?2 AND stands_in_for IS NOT NULL",
        "UPDATE album_pictures SET stands_in_for = NULL
         WHERE album = ?1 AND picture = ?2 AND stands_in_for IS NOT NULL",
    ] {
        tx.prepare_cached(sql)?.execute([album, copy])?;
    }
    Ok(())
}

/// A picture's place in an album.
#[derive(Clone, Debug, PartialEq)]
pub struct AlbumPlace {
    pub path: PathBuf,
    pub position: i64,
    /// The missing picture (its id) whose place it is, until that is back.
    pub stands_in_for: Option<i64>,
}

/// Where these pictures are in an album (for putting them back after taking them out).
pub fn album_places(conn: &Connection, album: i64, paths: &[PathBuf]) -> rusqlite::Result<Vec<AlbumPlace>> {
    let mut st = conn.prepare_cached(
        "SELECT ap.position, ap.stands_in_for FROM album_pictures ap JOIN pictures p ON p.id = ap.picture
         WHERE ap.album = ?1 AND p.path = ?2",
    )?;
    let mut out = vec![];
    for path in paths {
        let place = |r: &rusqlite::Row| {
            Ok(AlbumPlace { path: path.clone(), position: r.get(0)?, stands_in_for: r.get(1)? })
        };
        out.extend(st.query_row(params![album, path.to_string_lossy()], place).optional()?);
    }
    Ok(out)
}

/// Puts pictures back into an album where they were.
pub fn put_back_in_album(conn: &Connection, album: i64, places: &[AlbumPlace]) -> rusqlite::Result<()> {
    let tx = begin(conn)?;
    {
        // (A missing picture that was forgotten since is not coming back.)
        let mut st = tx.prepare_cached(
            "INSERT OR IGNORE INTO album_pictures (album, picture, position, stands_in_for)
             VALUES (?1, ?2, ?3, (SELECT id FROM pictures WHERE id = ?4))",
        )?;
        for place in places {
            if let Some(id) = id_of(&tx, &place.path)? {
                st.execute(params![album, id, place.position, place.stands_in_for])?;
            }
        }
    }
    tx.commit()
}

/// Pictures back from the trash: not missing any more (their marks still there).
pub fn came_back(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<()> {
    let sql = "UPDATE pictures SET missing_since = NULL, trashed = 0 WHERE id = ?1";
    each_picture(conn, paths, sql, &[]).map(|_| ())
}

/// How many albums have any of these pictures.
pub fn albums_with(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<usize> {
    let mut st = conn.prepare_cached(
        "SELECT ap.album FROM album_pictures ap JOIN pictures p ON p.id = ap.picture WHERE p.path = ?1",
    )?;
    let mut albums = HashSet::new();
    for p in paths {
        for album in st.query_map([p.to_string_lossy()], |r| r.get::<_, i64>(0))? {
            albums.insert(album?);
        }
    }
    Ok(albums.len())
}

/// Whether nothing is in the album, missing pictures and ones in the trash counted.
pub fn is_album_empty(conn: &Connection, album: i64) -> rusqlite::Result<bool> {
    Ok(!conn.prepare("SELECT 1 FROM album_pictures WHERE album = ?1")?.exists([album])?)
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
    /// It lies outside the library's folders.
    pub outside: bool,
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
    let Some((id, rating, favourite, outside)) = conn
        .query_row(
            "SELECT id, rating, favourite, outside FROM pictures WHERE path = ?1",
            [path.to_string_lossy()],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, bool>(2)?, r.get::<_, bool>(3)?)),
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
        outside,
        tags: list(
            "SELECT t.name FROM tags t JOIN picture_tags pt ON pt.tag = t.id WHERE pt.picture = ?1 ORDER BY t.name COLLATE NOCASE",
        )?,
        albums: list(
            "SELECT a.name FROM albums a JOIN album_pictures ap ON ap.album = a.id WHERE ap.picture = ?1 ORDER BY a.name COLLATE NOCASE",
        )?,
    }))
}

/// A picture's quick edits, as the library keeps them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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

/// All quick edits, by the pictures' places.
pub fn all_edits(conn: &Connection) -> rusqlite::Result<HashMap<PathBuf, Arc<SavedEdits>>> {
    let mut query =
        conn.prepare("SELECT p.path, e.svg, e.fingerprint FROM edits e JOIN pictures p ON p.id = e.picture")?;
    let edits = query.query_map([], |r| {
        let saved = SavedEdits { svg: r.get(1)?, fingerprint: r.get(2)? };
        Ok((PathBuf::from(r.get::<_, String>(0)?), Arc::new(saved)))
    })?;
    edits.collect()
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
    // (`path_before` reads it.)
    conn.execute(
        "UPDATE pictures SET path = 'missing:' || id || ':' || path, folder = '',
         missing_since = COALESCE(missing_since, ?2) WHERE path = ?1",
        params![path, now()],
    )?;
    Ok(())
}

/// Where a missing picture was, by its record's path: also one that gave that up.
pub fn path_before(path: &Path) -> &Path {
    let given_up =
        || path.to_str()?.strip_prefix("missing:")?.split_once(':').map(|(_, path)| Path::new(path));
    given_up().unwrap_or(path)
}

/// Apertiph moved or renamed a picture: the record follows it (with its marks), out of the library's
/// folders too if it is in an album. (If it isn't, it left the library: missing, its marks kept in case
/// it comes back.) A trashed picture that had the new name before keeps its own.
pub fn moved(conn: &Connection, from: &Path, to: &Path) -> rusqlite::Result<()> {
    let folder = to.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let is_outside = !super::is_scanned(&super::roots(conn)?, to);
    let tx = begin(conn)?;
    // (If a scan came first, the record has moved already.)
    let Some(id) = id_of(&tx, from)?.filter(|_| from != to) else { return Ok(()) };
    let stays: bool = tx.query_row(
        "SELECT outside OR EXISTS (SELECT 1 FROM album_pictures WHERE picture = ?1) FROM pictures WHERE id = ?1",
        [id],
        |r| r.get(0),
    )?;
    if is_outside && !stays {
        tx.execute(GONE_BY_APERTIPH, params![id, gone_for_good()])?;
        return tx.commit();
    }
    give_up_path(&tx, &to.to_string_lossy())?;
    tx.execute(
        "UPDATE pictures SET path = ?2, folder = ?3, outside = ?4 WHERE id = ?1",
        params![id, to.to_string_lossy(), folder, is_outside],
    )?;
    tx.commit()
}

const GONE_BY_APERTIPH: &str = "UPDATE pictures SET missing_since = ?2 WHERE id = ?1";

/// Since when a picture that Apertiph itself took away is missing: longer than [`REWRITE_SECS`]. No program
/// is about to save it again, so what gets its name next is another picture.
fn gone_for_good() -> i64 {
    now() - REWRITE_SECS - 1
}

/// Apertiph put pictures in the trash: they show nowhere, not in their albums either, but keep their marks
/// and their places there, in case they come back.
pub fn mark_trashed(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<()> {
    let sql = "UPDATE pictures SET missing_since = ?2, trashed = 1 WHERE id = ?1";
    each_picture(conn, paths, sql, params![gone_for_good()]).map(|_| ())
}

/// Another program took pictures away, for the tests.
#[cfg(test)]
pub fn mark_missing(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<()> {
    each_picture(conn, paths, GONE_BY_APERTIPH, params![gone_for_good()]).map(|_| ())
}
