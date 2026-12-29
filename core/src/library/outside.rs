//! Pictures outside the library's folders. The library keeps an entry for the one file, not for its folder,
//! so that it can be in an album and have a rating, tags and quick edits like any other. Here is also what
//! finds such a file again when it was moved, and what lets the user point out a file that Apertiph can't
//! find.
//!
//! A scan of the library's folders doesn't reach these files, so every scan also checks each of them (see
//! `scan::scan_into_report`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, Transaction, params};

use super::marks::{copy_marks, has_marks_sql, last_known_path, picture_id};
use super::scan::{FoundFile, ReadPicture, scan_with, write_outside_pictures};
use super::{begin_transaction, is_in_library, path_as_text, roots};
use crate::folder;

/// Whether scans reach a file at `path`: it is in one of the library's folders (`roots`), and not in a hidden
/// folder there.
pub fn is_in_scanned_folder(roots: &[PathBuf], path: &Path) -> bool {
    roots.iter().any(|root| tiph::watch::is_shown_in(root, path))
}

/// Folders where files don't last: a restart or a clean-up program removes them.
pub fn temporary_folders() -> Vec<PathBuf> {
    let mut folders = vec![glib::user_runtime_dir(), glib::user_cache_dir()];
    // (The tests' own pictures lie in the system's folder for temporary files.)
    if !crate::IS_TEST {
        folders.push(std::env::temp_dir());
        folders.extend(["/tmp", "/var/tmp", "/dev/shm", "/run/user", "/proc"].map(PathBuf::from));
    }
    folders.extend(folders.clone().iter().filter_map(|folder| folder.canonicalize().ok()));
    folders
}

/// Whether the file at `path` lies in one of `folders`, or in the cache of a Flatpak program.
pub fn is_in_temporary_folder(folders: &[PathBuf], path: &Path) -> bool {
    let components: Vec<_> = path.components().map(|component| component.as_os_str()).collect();
    let is_in_flatpak_cache =
        components.windows(4).any(|names| names[0] == ".var" && names[1] == "app" && names[3] == "cache");
    is_in_flatpak_cache || folders.iter().any(|folder| path.starts_with(folder))
}

/// The path that the library has for the file at `path`, if it has the file by another path: its disk or
/// folder is mounted in two places. (A file with several names in one file system, hard links, counts as
/// that many pictures.)
pub fn other_library_path(conn: &Connection, path: &Path) -> rusqlite::Result<Option<PathBuf>> {
    use std::os::unix::fs::MetadataExt;
    let Ok(metadata) = std::fs::metadata(path) else { return Ok(None) };
    if metadata.nlink() > 1 || is_in_library(conn, path)? {
        return Ok(None);
    }
    let Ok(fingerprint) = super::fingerprint(path, metadata.len()) else { return Ok(None) };
    let is_same_file = |path: &PathBuf| {
        std::fs::metadata(path).is_ok_and(|other_metadata| {
            (other_metadata.dev(), other_metadata.ino()) == (metadata.dev(), metadata.ino())
        })
    };
    let mut statement =
        conn.prepare_cached("SELECT path FROM pictures WHERE fingerprint = ?1 AND missing_since IS NULL")?;
    let paths_with_same_fingerprint =
        statement.query_map([fingerprint], |row| row.get::<_, String>(0).map(PathBuf::from))?;
    Ok(paths_with_same_fingerprint.collect::<Result<Vec<_>, _>>()?.into_iter().find(is_same_file))
}

/// Makes entries for those of `paths` that the library doesn't have. A picture in the library's folders gets
/// its entry through a scan of its folder; any other gets one of its own. Two kinds of files get none:
/// those that aren't pictures, and those whose path isn't valid text (the library couldn't tell them apart).
///
/// The caller does the rest in the transaction that is returned, and commits it. That matters: when an
/// Apertiph starts, it deletes all entries outside the library's folders that have no marks yet
/// (`forget_unmarked_outside`).
pub fn make_entries<'c>(conn: &'c Connection, paths: &[PathBuf]) -> rusqlite::Result<Transaction<'c>> {
    /// How many times to try, if an entry that was there is deleted just before the transaction begins.
    const MAX_TRIES: usize = 5;
    let mut tries = 0;
    loop {
        tries += 1;
        let mut known_paths = vec![];
        for path in paths {
            if is_in_library(conn, path)? {
                known_paths.push(path);
            }
        }
        let tx = make_entries_once(conn, paths)?;
        let mut is_forgotten = false;
        for path in known_paths {
            is_forgotten |= !is_in_library(&tx, path)?;
        }
        if !is_forgotten || tries == MAX_TRIES {
            return Ok(tx);
        }
    }
}

fn make_entries_once<'c>(conn: &'c Connection, paths: &[PathBuf]) -> rusqlite::Result<Transaction<'c>> {
    let mut new_paths = vec![];
    for path in paths {
        if path_as_text(path).is_some() && !is_in_library(conn, path)? && path.is_file() {
            new_paths.push(path.clone());
        }
    }
    if new_paths.is_empty() {
        return begin_transaction(conn);
    }
    let roots = roots(conn)?;
    let folders: HashSet<PathBuf> = new_paths
        .iter()
        .filter(|path| is_in_scanned_folder(&roots, path))
        .filter_map(|path| path.parent().map(Path::to_path_buf))
        .collect();
    if !folders.is_empty() {
        scan_with(conn, false, &folders)?;
    }
    let mut pictures = vec![];
    for path in new_paths {
        if !is_in_library(conn, &path)? && folder::is_picture(&path) {
            pictures.extend(FoundFile::at(path, true).and_then(ReadPicture::read));
        }
    }
    write_outside_pictures(conn, pictures)
}

/// The paths, present or last known, of the pictures outside the library's folders, for the scanner to watch.
pub fn outside_pictures(conn: &Connection) -> rusqlite::Result<HashSet<PathBuf>> {
    let mut statement = conn.prepare(&format!(
        "SELECT path FROM pictures WHERE outside AND NOT trashed AND {}",
        has_marks_sql("pictures")
    ))?;
    statement.query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))?.collect()
}

/// What happened to the pictures outside the library's folders since the last scan.
#[derive(Default)]
pub(super) struct OutsideChanges {
    pub gone_paths: Vec<String>,
    /// Back where they were, the same file.
    pub returned_paths: Vec<String>,
    /// Changed, or found in the same folder under another name.
    pub found: Vec<FoundFile>,
}

/// How many files of a folder are checked, at most, when looking for one that was renamed.
const MAX_FILES_IN_FOLDER: usize = 10_000;

pub(super) fn find_outside_changes(conn: &Connection) -> rusqlite::Result<OutsideChanges> {
    let mut statement = conn.prepare(&format!(
        "SELECT path, size, mtime, missing_since IS NOT NULL, trashed, fingerprint
         FROM pictures WHERE outside AND {}",
        has_marks_sql("pictures")
    ))?;
    let mut changes = OutsideChanges::default();
    // The missing ones: for each folder, by size, their fingerprints.
    let mut missing_by_folder: HashMap<String, HashMap<u64, HashSet<String>>> = HashMap::new();
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let (path, size, mtime): (String, i64, i64) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let (is_missing, is_trashed): (bool, bool) = (row.get(3)?, row.get(4)?);
        // (The folder it was in, also when another file has its path now.)
        let folder =
            last_known_path(Path::new(&path)).parent().and_then(path_as_text).unwrap_or_default().to_string();
        match FoundFile::at(PathBuf::from(&path), true) {
            Some(file) if (file.size as i64, file.mtime) == (size, mtime) => {
                if is_missing {
                    changes.returned_paths.push(path);
                }
            }
            Some(file) => changes.found.push(file),
            None => {
                if !is_missing {
                    changes.gone_paths.push(path);
                }
                if !is_trashed {
                    let fingerprints_by_size = missing_by_folder.entry(folder).or_default();
                    fingerprints_by_size.entry(size as u64).or_default().insert(row.get(5)?);
                }
            }
        }
    }
    for (folder, fingerprints_by_size) in
        missing_by_folder.iter().filter(|(folder, _)| Path::new(folder).is_absolute())
    {
        let Ok(entries) = std::fs::read_dir(folder) else { continue };
        for entry in entries.take(MAX_FILES_IN_FOLDER).flatten() {
            let Some(file) = FoundFile::at(entry.path(), true) else { continue };
            let Some(fingerprints) = fingerprints_by_size.get(&file.size) else { continue };
            let is_missing_picture = super::fingerprint(&file.path, file.size)
                .is_ok_and(|fingerprint| fingerprints.contains(&fingerprint));
            if is_missing_picture && picture_id(conn, &file.path)?.is_none() {
                changes.found.push(file);
            }
        }
    }
    Ok(changes)
}

/// If a picture in an album is missing and the library's folders have a copy of it, the copy gets its place in
/// the album. (A picture that is moved to another disk is first copied there, so a scan may have found the
/// copy while the original was still here.) This isn't done if the original's disk may only be unplugged. If
/// the original does come back, it gets its place back (`put_originals_back_in_albums`).
pub(super) fn let_copies_stand_in(conn: &Connection) -> rusqlite::Result<usize> {
    let originals_and_copies: Vec<(i64, String, i64)> = conn
        .prepare(
            "SELECT p.id, p.path, copy.id FROM pictures p
             JOIN pictures copy ON copy.fingerprint = p.fingerprint AND copy.missing_since IS NULL
             WHERE p.missing_since IS NOT NULL AND NOT p.trashed AND p.fingerprint != '' AND NOT copy.outside
               AND EXISTS (SELECT 1 FROM album_pictures ap WHERE ap.picture = p.id AND NOT EXISTS (
                   SELECT 1 FROM album_pictures there WHERE there.album = ap.album AND there.picture = copy.id))
             ORDER BY p.id, copy.id",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let mut replaced_originals = HashSet::new();
    for (original, path, copy) in originals_and_copies {
        let may_still_exist = Path::new(&path).parent().is_some_and(super::is_away);
        if !replaced_originals.contains(&original) && !may_still_exist {
            let tx = begin_transaction(conn)?;
            let is_copy_marked = is_marked(&tx, copy)?;
            // (If the copy is already in the album, the missing one keeps its place, which doesn't show.)
            tx.execute(
                "UPDATE OR IGNORE album_pictures SET picture = ?2, stands_in_for = COALESCE(stands_in_for, ?1)
                 WHERE picture = ?1",
                [original, copy],
            )?;
            if !is_copy_marked {
                copy_marks(&tx, original, copy)?;
            }
            tx.commit()?;
            replaced_originals.insert(original);
        }
    }
    Ok(replaced_originals.len())
}

/// Pictures that are back get their places in albums back from the copies that stood in for them. A rating or
/// tags that the user gave the copy meanwhile stay with the copy, and the original keeps its own.
pub(super) fn put_originals_back_in_albums(conn: &Connection) -> rusqlite::Result<usize> {
    const ORIGINAL_IS_BACK_SQL: &str =
        "stands_in_for IN (SELECT id FROM pictures WHERE missing_since IS NULL)";
    // (There are seldom any, and this check needs no lock.)
    if !conn
        .prepare_cached(&format!("SELECT 1 FROM album_pictures WHERE {ORIGINAL_IS_BACK_SQL} LIMIT 1"))?
        .exists([])?
    {
        return Ok(0);
    }
    let tx = begin_transaction(conn)?;
    let restored_count = tx.execute(
        &format!(
            "UPDATE OR IGNORE album_pictures SET picture = stands_in_for, stands_in_for = NULL WHERE {ORIGINAL_IS_BACK_SQL}"
        ),
        [],
    )?;
    // The user has put the original into the album again meanwhile: the copy's row goes, so that it is there
    // once.
    let removed_count =
        tx.execute(&format!("DELETE FROM album_pictures WHERE {ORIGINAL_IS_BACK_SQL}"), [])?;
    tx.commit()?;
    Ok(restored_count + removed_count)
}

fn is_marked(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    let sql = format!("SELECT {} FROM pictures WHERE id = ?1", has_marks_sql("pictures"));
    conn.query_row(&sql, [id], |row| row.get(0))
}

/// The picture `to` gets the places in albums that `from` has. If it has no marks, it gets those of `from` too.
fn move_memberships(conn: &Connection, from: i64, to: i64) -> rusqlite::Result<()> {
    if !is_marked(conn, to)? {
        copy_marks(conn, from, to)?;
    }
    conn.execute(
        "INSERT OR IGNORE INTO album_pictures (album, picture, position)
         SELECT album, ?2, position FROM album_pictures WHERE picture = ?1",
        [from, to],
    )?;
    conn.execute("DELETE FROM album_pictures WHERE picture = ?1", [from])?;
    Ok(())
}

/// What `undo_replacement` needs. None: there is nothing to undo, as the file was the missing picture itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Replacement(Option<ReplacementChange>);

#[derive(Clone, Debug, PartialEq)]
struct ReplacementChange {
    /// The id of the missing picture, and the places in albums that it had.
    missing_id: i64,
    missing_memberships: Vec<MembershipRow>,
    /// The id of the picture that took its place, and the marks it had just before and just after.
    found_id: i64,
    marks_before: MarksWithIds,
    marks_after: MarksWithIds,
}

/// The album, the position, and the picture that it stands in for there: their ids.
type MembershipRow = (i64, i64, Option<i64>);

/// A picture's marks as they are in the tables: tags and albums by id.
#[derive(Clone, Debug, PartialEq)]
struct MarksWithIds {
    rating: u8,
    is_favourite: bool,
    tags: Vec<i64>,
    memberships: Vec<MembershipRow>,
    edits: Option<(String, String)>,
}

impl MarksWithIds {
    fn read(conn: &Connection, id: i64) -> rusqlite::Result<MarksWithIds> {
        let marks_sql = "SELECT rating, favourite FROM pictures WHERE id = ?1";
        let (rating, is_favourite) = conn.query_row(marks_sql, [id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let tags = conn
            .prepare("SELECT tag FROM picture_tags WHERE picture = ?1")?
            .query_map([id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let memberships = conn
            .prepare("SELECT album, position, stands_in_for FROM album_pictures WHERE picture = ?1")?
            .query_map([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let edits = conn
            .prepare("SELECT svg, fingerprint FROM edits WHERE picture = ?1")?
            .query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .next()
            .transpose()?;
        Ok(MarksWithIds { rating, is_favourite, tags, memberships, edits })
    }
}

impl ReplacementChange {
    /// Takes back what the replacement changed, and only that: what the user did since stays.
    fn undo(&self, conn: &Connection) -> rusqlite::Result<()> {
        let (id, marks_before, marks_after) = (self.found_id, &self.marks_before, &self.marks_after);
        conn.execute(
            "UPDATE pictures SET rating = ?2 WHERE id = ?1 AND rating = ?3",
            params![id, marks_before.rating, marks_after.rating],
        )?;
        conn.execute(
            "UPDATE pictures SET favourite = ?2 WHERE id = ?1 AND favourite = ?3",
            params![id, marks_before.is_favourite, marks_after.is_favourite],
        )?;
        for tag in marks_after.tags.iter().filter(|tag| !marks_before.tags.contains(tag)) {
            conn.execute("DELETE FROM picture_tags WHERE picture = ?1 AND tag = ?2", [id, *tag])?;
        }
        for (album, position, _) in
            marks_after.memberships.iter().filter(|membership| !marks_before.memberships.contains(membership))
        {
            conn.execute(
                "DELETE FROM album_pictures WHERE picture = ?1 AND album = ?2 AND position = ?3",
                [id, *album, *position],
            )?;
        }
        // (The replacement gives quick edits only to a picture that had none.)
        if let (None, Some((svg, fingerprint))) = (&marks_before.edits, &marks_after.edits) {
            conn.execute(
                "DELETE FROM edits WHERE picture = ?1 AND svg = ?2 AND fingerprint = ?3",
                params![id, svg, fingerprint],
            )?;
        }
        // (Albums that are gone since stay gone.)
        for (album, position, stands_in_for) in &self.missing_memberships {
            conn.execute(
                "INSERT OR IGNORE INTO album_pictures (album, picture, position, stands_in_for)
                 SELECT a.id, p.id, ?3, (SELECT id FROM pictures WHERE id = ?4)
                 FROM albums a, pictures p WHERE a.id = ?1 AND p.id = ?2",
                params![album, self.missing_id, position, stands_in_for],
            )?;
        }
        Ok(())
    }
}

/// The user has pointed out a file for a missing picture: in its albums, the picture at `found_path` takes the
/// place of the one at `missing_path`. No file is moved. None: the library doesn't have one of the two, or
/// they are the same.
pub fn relink_missing_picture(
    conn: &Connection,
    missing_path: &Path,
    found_path: &Path,
) -> rusqlite::Result<Option<Replacement>> {
    let Some(missing_id) = picture_id(conn, missing_path)? else { return Ok(None) };
    let tx = make_entries(conn, &[found_path.to_path_buf()])?;
    let Some(found_id) = picture_id(&tx, found_path)?.filter(|_| missing_path != found_path) else {
        return Ok(None);
    };
    if found_id == missing_id {
        // It is the missing picture's own file: it was recognised by its contents and has all its marks.
        tx.commit()?;
        return Ok(Some(Replacement::default()));
    }
    let (missing_memberships, marks_before) =
        (MarksWithIds::read(&tx, missing_id)?.memberships, MarksWithIds::read(&tx, found_id)?);
    move_memberships(&tx, missing_id, found_id)?;
    let marks_after = MarksWithIds::read(&tx, found_id)?;
    tx.commit()?;
    Ok(Some(Replacement(Some(ReplacementChange {
        missing_id,
        missing_memberships,
        found_id,
        marks_before,
        marks_after,
    }))))
}

pub fn undo_replacement(conn: &Connection, replacement: &Replacement) -> rusqlite::Result<()> {
    let Some(change) = &replacement.0 else { return Ok(()) };
    let tx = begin_transaction(conn)?;
    change.undo(&tx)?;
    tx.commit()
}

/// Deletes the entries of pictures outside the library's folders that have no marks any more. Done only when
/// Apertiph starts: while it runs, Undo may still give the marks back.
pub fn forget_unmarked_outside(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute(&format!("DELETE FROM pictures WHERE outside AND NOT {}", has_marks_sql("pictures")), [])
}
