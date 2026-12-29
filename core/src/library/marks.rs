//! What only the library knows about pictures: ratings, favourites, tags and albums;
//! and keeping it when Apertiph moves a file or it goes missing.
//!
//! Most of these take paths. A path that the library has no entry for is skipped.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use rusqlite::{Connection, OptionalExtension, ToSql, params};

use super::albums::{ALBUM_NAME_SEPARATOR, album_and_sub_albums_sql};
use super::scan::WHOLE_HASH_SEPARATOR;
use super::{MAX_REWRITE_GAP_SECS, begin_transaction, now, path_as_text};

/// The id of the library's entry for a picture, if it has one.
pub(super) fn picture_id(conn: &Connection, path: &Path) -> rusqlite::Result<Option<i64>> {
    let Some(path) = path_as_text(path) else { return Ok(None) };
    conn.prepare_cached("SELECT id FROM pictures WHERE path = ?1")?
        .query_row([path], |row| row.get(0))
        .optional()
}

/// The ids of those pictures that the library has. An id stays the same when the picture is renamed.
pub fn picture_ids(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<Vec<i64>> {
    paths.iter().filter_map(|path| picture_id(conn, path).transpose()).collect()
}

/// SQL that is true if `row` (a row of `pictures`) has something that only the library knows.
pub(super) fn has_marks_sql(row: &str) -> String {
    format!(
        "({row}.rating > 0 OR {row}.favourite
          OR EXISTS (SELECT 1 FROM picture_tags WHERE picture = {row}.id)
          OR EXISTS (SELECT 1 FROM album_pictures WHERE picture = {row}.id)
          OR EXISTS (SELECT 1 FROM album_pictures WHERE stands_in_for = {row}.id)
          OR EXISTS (SELECT 1 FROM edits WHERE picture = {row}.id))"
    )
}

/// SQL that is true if the picture `row` shows in the library: its file is there, and if it lies outside the
/// library's folders, it has marks. (An outside picture that loses its last mark or album stops showing.
/// Undo can give the mark back.)
pub(super) fn is_shown_sql(row: &str) -> String {
    format!("({row}.missing_since IS NULL AND (NOT {row}.outside OR {}))", has_marks_sql(row))
}

/// SQL that is true if the picture `row`, which is in the album `album`, shows there. A missing picture shows
/// too, with two exceptions: Apertiph put it in the trash, or a copy of it (which got its marks) is in the
/// album. (`CROSS JOIN` makes SQLite begin with the few pictures that have the same fingerprint. Otherwise
/// it reads the whole album for each missing picture, which takes seconds when a disk is unplugged.)
pub(super) fn is_shown_in_album_sql(album: &str, row: &str) -> String {
    format!(
        "({row}.missing_since IS NULL OR NOT {row}.trashed AND NOT EXISTS (
            SELECT 1 FROM pictures twin CROSS JOIN album_pictures twin_place ON twin_place.picture = twin.id
            WHERE twin_place.album = {album} AND twin.missing_since IS NULL
              AND twin.fingerprint = {row}.fingerprint AND twin.fingerprint != ''))"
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

/// Runs `sql` once for each picture of `paths` that the library has. In `sql`, `?1` is the picture's id and
/// `args` follow. All of it is one transaction, so the disk is written once. Returns how many of the
/// pictures the library has.
fn run_for_each_picture(
    conn: &Connection,
    paths: &[PathBuf],
    sql: &str,
    args: &[&dyn ToSql],
) -> rusqlite::Result<usize> {
    let tx = begin_transaction(conn)?;
    let ids = picture_ids(&tx, paths)?;
    {
        let mut statement = tx.prepare_cached(sql)?;
        for id in &ids {
            let all_args: Vec<&dyn ToSql> =
                std::iter::once(id as &dyn ToSql).chain(args.iter().copied()).collect();
            statement.execute(all_args.as_slice())?;
        }
    }
    tx.commit()?;
    Ok(ids.len())
}

/// Puts a picture (`?2`) at the end of an album (`?1`); nothing if it's in it already.
pub(super) const APPEND_TO_ALBUM_SQL: &str = "INSERT OR IGNORE INTO album_pictures (album, picture, position)
     VALUES (?1, ?2, (SELECT COALESCE(MAX(position), 0) + 1 FROM album_pictures WHERE album = ?1))";

pub fn set_rating(conn: &Connection, paths: &[PathBuf], rating: u8) -> rusqlite::Result<usize> {
    let sql = "UPDATE pictures SET rating = ?2 WHERE id = ?1";
    run_for_each_picture(conn, paths, sql, params![rating.min(5)])
}

pub fn set_favourite(conn: &Connection, paths: &[PathBuf], is_favourite: bool) -> rusqlite::Result<usize> {
    run_for_each_picture(
        conn,
        paths,
        "UPDATE pictures SET favourite = ?2 WHERE id = ?1",
        params![is_favourite],
    )
}

/// The name without spaces at its ends, and with single spaces inside. None if nothing is left.
pub fn clean_name(name: &str) -> Option<String> {
    let cleaned = name.split_whitespace().collect::<Vec<_>>().join(" ");
    (!cleaned.is_empty()).then_some(cleaned)
}

pub fn add_tag(conn: &Connection, paths: &[PathBuf], name: &str) -> rusqlite::Result<usize> {
    let Some(name) = clean_name(name) else { return Ok(0) };
    let tx = begin_transaction(conn)?;
    let ids = picture_ids(&tx, paths)?;
    if ids.is_empty() {
        return Ok(0); // A tag that no picture has isn't made.
    }
    tx.execute("INSERT OR IGNORE INTO tags (name) VALUES (?1)", [&name])?;
    {
        let mut statement = tx.prepare_cached(
            "INSERT OR IGNORE INTO picture_tags (picture, tag)
             VALUES (?1, (SELECT id FROM tags WHERE name = ?2))",
        )?;
        for id in &ids {
            statement.execute(params![id, name])?;
        }
    }
    tx.commit()?;
    Ok(ids.len())
}

pub fn remove_tag(conn: &Connection, paths: &[PathBuf], name: &str) -> rusqlite::Result<usize> {
    let sql = "DELETE FROM picture_tags WHERE picture = ?1 AND tag = (SELECT id FROM tags WHERE name = ?2)";
    let picture_count = run_for_each_picture(conn, paths, sql, params![name])?;
    // A tag no picture carries any more is gone.
    conn.execute("DELETE FROM tags WHERE id NOT IN (SELECT tag FROM picture_tags)", [])?;
    Ok(picture_count)
}

/// A tag or an album, with how many pictures it shows.
#[derive(Clone, Debug, PartialEq)]
pub struct TagOrAlbum {
    pub id: i64,
    pub name: String,
    pub count: usize,
}

fn read_tags_or_albums(conn: &Connection, sql: &str) -> rusqlite::Result<Vec<TagOrAlbum>> {
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map([], |row| {
        Ok(TagOrAlbum { id: row.get(0)?, name: row.get(1)?, count: row.get::<_, i64>(2)? as usize })
    })?;
    rows.collect()
}

pub fn all_tags(conn: &Connection) -> rusqlite::Result<Vec<TagOrAlbum>> {
    read_tags_or_albums(
        conn,
        "SELECT t.id, t.name, COUNT(p.id) FROM tags t
         LEFT JOIN picture_tags pt ON pt.tag = t.id
         LEFT JOIN pictures p ON p.id = pt.picture AND p.missing_since IS NULL
         GROUP BY t.id ORDER BY t.name COLLATE NOCASE",
    )
}

pub fn has_albums(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM albums)", [], |row| row.get(0))
}

/// Tags on any of `paths`, each with how many of them carry it.
pub fn tags_of(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<Vec<(String, usize)>> {
    let ids = picture_ids(conn, paths)?;
    let mut counts: Vec<(String, usize)> = vec![];
    let mut statement = conn.prepare_cached(
        "SELECT t.name FROM tags t JOIN picture_tags pt ON pt.tag = t.id WHERE pt.picture = ?1",
    )?;
    for id in ids {
        for name in statement.query_map([id], |row| row.get::<_, String>(0))? {
            let name = name?;
            match counts.iter_mut().find(|(counted_name, _)| *counted_name == name) {
                Some(counted) => counted.1 += 1,
                None => counts.push((name, 1)),
            }
        }
    }
    counts.sort_by_key(|counted| counted.0.to_lowercase());
    Ok(counts)
}

/// Whether the library's folders have this same picture: a file with the same `fingerprint`, and then the
/// same in every byte (a fingerprint covers only a part of the file).
pub fn has_same_picture(conn: &Connection, file: &Path, fingerprint: &str) -> rusqlite::Result<bool> {
    let mut statement = conn.prepare_cached(
        "SELECT path FROM pictures WHERE fingerprint = ?1 AND missing_since IS NULL AND NOT outside",
    )?;
    let candidates: Vec<String> =
        statement.query_map([fingerprint], |row| row.get(0))?.collect::<Result<_, _>>()?;
    Ok(candidates.iter().any(|path| crate::fsx::same_contents(file, Path::new(path)).unwrap_or(false)))
}

/// Whether the library can keep marks and quick edits of the picture at `path`: it has an entry, or is
/// where the next scan finds it.
pub fn can_have_marks(conn: &Connection, path: &Path) -> rusqlite::Result<bool> {
    Ok(is_in_library(conn, path)? || super::is_in_scanned_folder(&super::roots(conn)?, path))
}

/// Those of `paths` whose files the library knows to be gone.
pub fn missing_among(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<HashSet<PathBuf>> {
    let mut statement =
        conn.prepare_cached("SELECT 1 FROM pictures WHERE path = ?1 AND missing_since IS NOT NULL")?;
    let mut missing_paths = HashSet::new();
    for path in paths {
        if statement.exists([path.to_string_lossy()])? {
            missing_paths.insert(path.clone());
        }
    }
    Ok(missing_paths)
}

/// Whether the library has an entry for this picture and its file isn't missing.
pub fn is_in_library(conn: &Connection, path: &Path) -> rusqlite::Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM pictures WHERE path = ?1 AND missing_since IS NULL",
        [path.to_string_lossy()],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

/// Puts pictures at the end of an album (those already in it stay where they are).
#[cfg(any(test, feature = "testing"))]
pub fn add_to_album(conn: &Connection, album: i64, paths: &[PathBuf]) -> rusqlite::Result<usize> {
    Ok(add_to_album_and_list_added(conn, album, paths)?.len())
}

/// The same as `append_to_album`, in a transaction of its own.
pub fn add_to_album_and_list_added(
    conn: &Connection,
    album: i64,
    paths: &[PathBuf],
) -> rusqlite::Result<Vec<PathBuf>> {
    let tx = begin_transaction(conn)?;
    let added_paths = append_to_album(&tx, album, paths)?;
    tx.commit()?;
    Ok(added_paths)
}

/// Puts pictures at the end of an album, saying which went in (those already in it stay where
/// they are, and aren't listed). In a transaction of the caller's.
pub fn append_to_album(tx: &Connection, album: i64, paths: &[PathBuf]) -> rusqlite::Result<Vec<PathBuf>> {
    let mut added_paths = vec![];
    let mut statement = tx.prepare_cached(APPEND_TO_ALBUM_SQL)?;
    for path in paths {
        let Some(id) = picture_id(tx, path)? else { continue };
        if statement.execute(params![album, id])? > 0 {
            added_paths.push(path.clone());
        } else {
            give_copy_its_own_place(tx, album, id)?;
        }
    }
    Ok(added_paths)
}

/// The user puts a picture into an album where it so far only stood in for a missing one. It is to stay there
/// when the missing one is back, so from now on each has a place of its own. (The missing one's place
/// doesn't show.)
pub(super) fn give_copy_its_own_place(tx: &Connection, album: i64, copy: i64) -> rusqlite::Result<()> {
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
pub struct AlbumMembership {
    pub album: i64,
    pub path: PathBuf,
    pub position: i64,
    /// The id of the missing picture whose place this one has until that is back.
    pub stands_in_for: Option<i64>,
}

/// The places that these pictures have in an album and its sub-albums, for putting them back later.
pub fn album_memberships(
    conn: &Connection,
    album: i64,
    paths: &[PathBuf],
) -> rusqlite::Result<Vec<AlbumMembership>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT ap.album, ap.position, ap.stands_in_for
         FROM album_pictures ap JOIN pictures p ON p.id = ap.picture
         WHERE p.path = ?2 AND ap.album IN {} ORDER BY ap.album",
        album_and_sub_albums_sql(1)
    ))?;
    let mut memberships = vec![];
    for path in paths {
        let read_membership = |row: &rusqlite::Row| {
            let (album, position, stands_in_for) = (row.get(0)?, row.get(1)?, row.get(2)?);
            Ok(AlbumMembership { album, path: path.clone(), position, stands_in_for })
        };
        for membership in statement.query_map(params![album, path.to_string_lossy()], read_membership)? {
            memberships.push(membership?);
        }
    }
    Ok(memberships)
}

/// Puts pictures back into the albums they were in, at the same positions. If an album was deleted since,
/// its pictures go into `fallback_album`: the album they were taken out of, which all the others were in.
pub fn put_back_in_albums(
    conn: &Connection,
    fallback_album: i64,
    memberships: &[AlbumMembership],
) -> rusqlite::Result<()> {
    let tx = begin_transaction(conn)?;
    {
        // (A missing picture may have been forgotten since. Then nothing is stood in for.)
        let mut statement = tx.prepare_cached(
            "INSERT OR IGNORE INTO album_pictures (album, picture, position, stands_in_for)
             SELECT id, ?2, ?3, (SELECT id FROM pictures WHERE id = ?4) FROM albums
             WHERE id = ?1 OR id = ?5 AND NOT EXISTS (SELECT 1 FROM albums WHERE id = ?1)",
        )?;
        for membership in memberships {
            if let Some(id) = picture_id(&tx, &membership.path)? {
                statement.execute(params![
                    membership.album,
                    id,
                    membership.position,
                    membership.stands_in_for,
                    fallback_album
                ])?;
            }
        }
    }
    tx.commit()
}

/// Pictures are back from the trash: they don't count as missing any more. They still have their marks.
pub fn mark_present(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<()> {
    let sql = "UPDATE pictures SET missing_since = NULL, trashed = 0 WHERE id = ?1";
    run_for_each_picture(conn, paths, sql, &[]).map(|_| ())
}

/// How many albums show any of these pictures: the albums they were put in, and those that contain them.
pub fn count_albums_showing(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<usize> {
    let mut statement = conn.prepare_cached(
        "WITH RECURSIVE has(id) AS (
            SELECT ap.album FROM album_pictures ap JOIN pictures p ON p.id = ap.picture WHERE p.path = ?1
            UNION SELECT a.parent FROM has JOIN albums a ON a.id = has.id WHERE a.parent IS NOT NULL)
         SELECT id FROM has",
    )?;
    let mut albums = HashSet::new();
    for path in paths {
        for album in statement.query_map([path.to_string_lossy()], |row| row.get::<_, i64>(0))? {
            albums.insert(album?);
        }
    }
    Ok(albums.len())
}

/// Whether nothing is in the album, missing pictures and ones in the trash counted.
pub fn is_album_empty(conn: &Connection, album: i64) -> rusqlite::Result<bool> {
    let sql =
        "SELECT 1 FROM album_pictures WHERE album = ?1 UNION ALL SELECT 1 FROM albums WHERE parent = ?1";
    Ok(!conn.prepare(sql)?.exists([album])?)
}

/// Which of these pictures have this tag.
pub fn pictures_with_tag(conn: &Connection, paths: &[PathBuf], tag: &str) -> rusqlite::Result<Vec<PathBuf>> {
    let mut statement = conn.prepare_cached(
        "SELECT 1 FROM picture_tags pt JOIN pictures p ON p.id = pt.picture JOIN tags t ON t.id = pt.tag
         WHERE p.path = ?1 AND t.name = ?2",
    )?;
    let mut tagged_paths = vec![];
    for path in paths {
        if statement.exists(params![path.to_string_lossy(), tag.trim()])? {
            tagged_paths.push(path.clone());
        }
    }
    Ok(tagged_paths)
}

/// Takes pictures out of the album and its sub-albums. (Left in a sub-album, they would still show in it.)
pub fn remove_from_album(conn: &Connection, album: i64, paths: &[PathBuf]) -> rusqlite::Result<()> {
    let sql =
        format!("DELETE FROM album_pictures WHERE picture = ?1 AND album IN {}", album_and_sub_albums_sql(2));
    run_for_each_picture(conn, paths, &sql, params![album]).map(drop)
}

/// Takes pictures out of the album but not out of its sub-albums: for undoing that they were put there.
pub fn undo_add_to_album(conn: &Connection, album: i64, paths: &[PathBuf]) -> rusqlite::Result<()> {
    let sql = "DELETE FROM album_pictures WHERE picture = ?1 AND album = ?2";
    run_for_each_picture(conn, paths, sql, params![album]).map(drop)
}

/// What only the library knows about one picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    pub rating: u8,
    pub is_favourite: bool,
    pub tags: Vec<String>,
    /// The full names of the albums it is in (“Comics › Hero”).
    pub albums: Vec<String>,
    /// It lies outside the library's folders.
    pub is_outside: bool,
}

/// The path that the library has for the picture with this id, and its marks.
pub fn path_and_marks(conn: &Connection, id: i64) -> rusqlite::Result<Option<(PathBuf, Marks)>> {
    let path: Option<String> = conn
        .prepare_cached("SELECT path FROM pictures WHERE id = ?1")?
        .query_row([id], |row| row.get(0))
        .optional()?;
    let Some(path) = path.map(PathBuf::from) else { return Ok(None) };
    Ok(marks_of(conn, &path)?.map(|marks| (path, marks)))
}

pub fn marks_of(conn: &Connection, path: &Path) -> rusqlite::Result<Option<Marks>> {
    let Some((id, rating, is_favourite, is_outside)) = conn
        .query_row(
            "SELECT id, rating, favourite, outside FROM pictures WHERE path = ?1",
            [path.to_string_lossy()],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, bool>(3)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(None);
    };
    let read_names = |sql: &str| -> rusqlite::Result<Vec<String>> {
        let mut statement = conn.prepare_cached(sql)?;
        let rows = statement.query_map([id], |row| row.get(0))?;
        rows.collect()
    };
    Ok(Some(Marks {
        rating: rating as u8,
        is_favourite,
        is_outside,
        tags: read_names(
            "SELECT t.name FROM tags t JOIN picture_tags pt ON pt.tag = t.id WHERE pt.picture = ?1 ORDER BY t.name COLLATE NOCASE",
        )?,
        albums: read_names(
            &format!(
                "WITH RECURSIVE up(way, parent) AS (
                    SELECT a.name, a.parent FROM albums a JOIN album_pictures ap ON ap.album = a.id
                    WHERE ap.picture = ?1
                    UNION SELECT a.name || '{ALBUM_NAME_SEPARATOR}' || up.way, a.parent FROM up JOIN albums a ON a.id = up.parent)
                 SELECT way FROM up WHERE parent IS NULL ORDER BY way COLLATE NOCASE"
            ),
        )?,
    }))
}

/// A picture's quick edits, as the library keeps them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedEdits {
    /// The drawing, which `edits::Edits` reads.
    pub svg: String,
    /// The `whole_file_fingerprint` of the file they were made on. Older edits have only its `fingerprint`,
    /// which doesn't cover the middle of a large file.
    pub fingerprint: String,
}

impl SavedEdits {
    /// Whether they were made on the file with this `whole_file_fingerprint`. If not, the picture may have
    /// changed, and what the user hid may be somewhere else in it. The file's date can't tell: copying or
    /// touching a file changes the date, and a program can change the file and keep the date.
    pub fn were_made_on(&self, whole_fingerprint: &str) -> bool {
        let short_fingerprint = whole_fingerprint.split(WHOLE_HASH_SEPARATOR).next().unwrap_or_default();
        !whole_fingerprint.is_empty()
            && (self.fingerprint == whole_fingerprint || self.fingerprint == short_fingerprint)
    }
}

/// None if the picture has no quick edits.
pub fn edits_of(conn: &Connection, path: &Path) -> rusqlite::Result<Option<SavedEdits>> {
    conn.query_row(
        "SELECT e.svg, e.fingerprint FROM edits e JOIN pictures p ON p.id = e.picture WHERE p.path = ?1",
        [path.to_string_lossy()],
        |row| Ok(SavedEdits { svg: row.get(0)?, fingerprint: row.get(1)? }),
    )
    .optional()
}

/// The pictures that have quick edits.
pub fn edited_pictures(conn: &Connection) -> rusqlite::Result<HashSet<PathBuf>> {
    let mut statement = conn.prepare("SELECT p.path FROM edits e JOIN pictures p ON p.id = e.picture")?;
    let paths = statement.query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))?;
    paths.collect()
}

/// All quick edits, by the pictures' paths.
pub fn all_edits(conn: &Connection) -> rusqlite::Result<HashMap<PathBuf, Arc<SavedEdits>>> {
    let mut statement =
        conn.prepare("SELECT p.path, e.svg, e.fingerprint FROM edits e JOIN pictures p ON p.id = e.picture")?;
    let edits = statement.query_map([], |row| {
        let saved_edits = SavedEdits { svg: row.get(1)?, fingerprint: row.get(2)? };
        Ok((PathBuf::from(row.get::<_, String>(0)?), Arc::new(saved_edits)))
    })?;
    edits.collect()
}

/// Saves the picture's quick edits; with None, removes them. False if the library doesn't have the picture:
/// then nothing was saved.
pub fn set_edits(conn: &Connection, path: &Path, edits: Option<&SavedEdits>) -> rusqlite::Result<bool> {
    let Some(id) = picture_id(conn, path)? else { return Ok(false) };
    match edits {
        Some(saved_edits) => conn.execute(
            "INSERT OR REPLACE INTO edits (picture, svg, fingerprint) VALUES (?1, ?2, ?3)",
            params![id, saved_edits.svg, saved_edits.fingerprint],
        )?,
        None => conn.execute("DELETE FROM edits WHERE picture = ?1", [id])?,
    };
    Ok(true)
}

/// Another picture now has the path of one that is gone. The one that is gone keeps its entry and marks but
/// gives up the path. If its file comes back, a scan finds it by its fingerprint. (The path it gets instead
/// doesn't start with `/`, so it can't be the path of a file.)
pub(super) fn release_path(conn: &Connection, path: &str) -> rusqlite::Result<()> {
    // (`last_known_path` reads this form.)
    conn.execute(
        "UPDATE pictures SET path = 'missing:' || id || ':' || path, folder = '',
         missing_since = COALESCE(missing_since, ?2) WHERE path = ?1",
        params![path, now()],
    )?;
    Ok(())
}

/// The path that a missing picture had, from the path in its entry: also for one that gave its path up.
pub fn last_known_path(path: &Path) -> &Path {
    let old_path =
        || path.to_str()?.strip_prefix("missing:")?.split_once(':').map(|(_, path)| Path::new(path));
    old_path().unwrap_or(path)
}

/// Apertiph moved or renamed a picture: its entry gets the new path and keeps its marks. That is so also
/// outside the library's folders, if the picture is in an album. If it is in none, it has left the library:
/// it counts as missing, and its marks are kept in case it comes back. A trashed picture that had the new
/// path before keeps its own marks.
pub fn record_move(conn: &Connection, from: &Path, to: &Path) -> rusqlite::Result<()> {
    let folder = to.parent().map(|parent| parent.to_string_lossy().into_owned()).unwrap_or_default();
    let is_outside = !super::is_in_scanned_folder(&super::roots(conn)?, to);
    let tx = begin_transaction(conn)?;
    // (If a scan came first, the entry has the new path already.)
    let Some(id) = picture_id(&tx, from)?.filter(|_| from != to) else { return Ok(()) };
    let stays_in_library: bool = tx.query_row(
        "SELECT outside OR EXISTS (SELECT 1 FROM album_pictures WHERE picture = ?1) FROM pictures WHERE id = ?1",
        [id],
        |row| row.get(0),
    )?;
    if is_outside && !stays_in_library {
        tx.execute(SET_MISSING_SINCE_SQL, params![id, missing_since_when_removed()])?;
        return tx.commit();
    }
    release_path(&tx, &to.to_string_lossy())?;
    tx.execute(
        "UPDATE pictures SET path = ?2, folder = ?3, outside = ?4 WHERE id = ?1",
        params![id, to.to_string_lossy(), folder, is_outside],
    )?;
    tx.commit()
}

const SET_MISSING_SINCE_SQL: &str = "UPDATE pictures SET missing_since = ?2 WHERE id = ?1";

/// The `missing_since` for a picture that Apertiph itself took away: longer ago than
/// [`MAX_REWRITE_GAP_SECS`]. No program is about to save it again, so the next file with its path is
/// another picture.
pub(super) fn missing_since_when_removed() -> i64 {
    now() - MAX_REWRITE_GAP_SECS - 1
}

/// Apertiph put pictures in the trash: they show nowhere, not in their albums either, but keep their marks
/// and their places there, in case they come back.
pub fn mark_trashed(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<()> {
    let sql = "UPDATE pictures SET missing_since = ?2, trashed = 1 WHERE id = ?1";
    run_for_each_picture(conn, paths, sql, params![missing_since_when_removed()]).map(|_| ())
}

/// For the tests: marks pictures as missing, as if another program had taken them away.
#[cfg(any(test, feature = "testing"))]
pub fn mark_missing(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<()> {
    run_for_each_picture(conn, paths, SET_MISSING_SINCE_SQL, params![missing_since_when_removed()])
        .map(|_| ())
}
