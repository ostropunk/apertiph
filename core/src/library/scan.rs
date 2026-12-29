//! The library's folders ("roots"), and scanning them: new pictures, changed ones, moved ones
//! (found again by their fingerprint) and missing ones (kept a while, in case they come back).

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use md5::{Digest, Md5};
use rusqlite::{Connection, OptionalExtension, params};

use super::{KEEP_MISSING_SECS, MAX_REWRITE_GAP_SECS, begin_transaction, marks, mtime_of, now, path_as_text};
use crate::folder;

pub fn roots(conn: &Connection) -> rusqlite::Result<Vec<PathBuf>> {
    let mut statement = conn.prepare("SELECT path FROM roots ORDER BY path")?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
    rows.map(|root| root.map(PathBuf::from)).collect()
}

/// `path` as the library has it, if it is in one of `roots`. The two can differ: a library folder may be a
/// link, or be reached through one (it was moved to a bigger disk, and a link left in its place). None: the
/// file is outside the library, or doesn't exist.
pub fn path_in_library(roots: &[PathBuf], path: &Path) -> Option<PathBuf> {
    // A link to a picture counts as a picture in the link's own folder. If that isn't in the library, the
    // file that the link leads to counts.
    let path_in_real_folder = (!path.is_dir())
        .then(|| Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?)))
        .flatten()
        .filter(|candidate| candidate.exists());
    let real_path = path.canonicalize().ok();
    let roots_with_path = roots.iter().filter(|root| path.starts_with(root));
    let real_roots: Vec<(&PathBuf, PathBuf)> = roots_with_path
        .chain(roots.iter().filter(|root| !path.starts_with(root)))
        .filter_map(|root| Some((root, root.canonicalize().ok()?)))
        .collect();
    [path_in_real_folder, real_path].into_iter().flatten().find_map(|candidate| {
        real_roots.iter().find_map(|(root, real_root)| {
            let path_in_root = candidate.strip_prefix(real_root).ok()?;
            Some(if path_in_root.as_os_str().is_empty() {
                root.to_path_buf()
            } else {
                root.join(path_in_root)
            })
        })
    })
}

pub fn add_root(conn: &Connection, path: &Path) -> rusqlite::Result<()> {
    if let Some(path_text) = path_as_text(path) {
        conn.execute("INSERT OR IGNORE INTO roots (path) VALUES (?1)", [path_text])?;
    }
    Ok(())
}

/// Stops keeping track of a folder. Its pictures count as missing, so their marks are kept. The exceptions:
/// pictures that are also in another of the library's folders stay as they are, and those in an album stay as
/// pictures outside the library's folders.
pub fn remove_root(conn: &Connection, path: &Path) -> rusqlite::Result<()> {
    let Some(path_text) = path_as_text(path) else { return Ok(()) };
    let tx = begin_transaction(conn)?;
    let conn = &tx;
    conn.execute("DELETE FROM roots WHERE path = ?1", [path_text])?;
    let other_roots = roots(conn)?;
    let is_in_other_root = |folder: &Path| other_roots.iter().any(|root| folder.starts_with(root));
    // Those in albums stay, as pictures outside the library's folders.
    let paths_in_albums: Vec<String> = conn
        .prepare("SELECT path FROM pictures WHERE id IN (SELECT picture FROM album_pictures)")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for picture_path in paths_in_albums.iter().filter(|path| Path::new(path).is_absolute()) {
        if !super::is_in_scanned_folder(&other_roots, Path::new(picture_path)) {
            conn.execute("UPDATE pictures SET outside = 1 WHERE path = ?1", [picture_path])?;
        }
    }
    let mut statement = conn.prepare("SELECT path FROM folders")?;
    let folders: Vec<String> = statement.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?;
    for folder in folders {
        let folder_path = Path::new(&folder);
        if folder_path.starts_with(path) && !is_in_other_root(folder_path) {
            forget_folder(conn, &folder)?;
        }
    }
    drop(statement);
    tx.commit()
}

fn forget_folder(conn: &Connection, folder: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE pictures SET missing_since = ?2 WHERE folder = ?1 AND missing_since IS NULL AND NOT outside",
        params![folder, now()],
    )?;
    conn.execute("DELETE FROM folders WHERE path = ?1", [folder])?;
    Ok(())
}

// --- scanning ------------------------------------------------------------------------------

/// What a scan changed.
#[derive(Debug, Default, PartialEq)]
pub struct ScanReport {
    pub added: usize,
    pub updated: usize,
    pub moved: usize,
    pub missing: usize,
    /// New pictures whose names lack the ending that fits their contents (`folder::repaired_path`).
    pub misnamed: Vec<PathBuf>,
}

impl ScanReport {
    pub fn has_changes(&self) -> bool {
        self.added + self.updated + self.moved + self.missing > 0
    }

    fn add(&mut self, other: ScanReport) {
        self.added += other.added;
        self.updated += other.updated;
        self.moved += other.moved;
        self.missing += other.missing;
        self.misnamed.extend(other.misnamed);
    }
}

/// A fingerprint that finds a picture again after a move or rename: its size and a hash of its
/// first and last 64 KiB.
pub fn fingerprint(path: &Path, size: u64) -> std::io::Result<String> {
    const PART_BYTES: u64 = 64 * 1024;
    let mut file = File::open(path)?;
    let mut hasher = Md5::new();
    hasher.update(size.to_le_bytes());
    let mut first_part = vec![0; PART_BYTES.min(size) as usize];
    file.read_exact(&mut first_part)?;
    hasher.update(&first_part);
    if size > PART_BYTES {
        let last_part_start = size.saturating_sub(PART_BYTES).max(PART_BYTES);
        file.seek(SeekFrom::Start(last_part_start))?;
        let mut last_part = vec![0; (size - last_part_start) as usize];
        file.read_exact(&mut last_part)?;
        hasher.update(&last_part);
    }
    Ok(hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The fingerprint of the file as it is now ("" if it can't be read).
#[cfg(any(test, feature = "testing"))]
pub fn fingerprint_now(path: &Path) -> String {
    std::fs::metadata(path).and_then(|metadata| fingerprint(path, metadata.len())).unwrap_or_default()
}

/// The fingerprint of the file, then `+` and a hash of the whole file ("" if it can't be read). For what
/// must never be put on another picture (see `SavedEdits::were_made_on`). Reads the whole file.
pub fn whole_file_fingerprint(path: &Path) -> String {
    let read_and_hash = || -> std::io::Result<String> {
        let mut file = File::open(path)?;
        let short_fingerprint = fingerprint(path, file.metadata()?.len())?;
        let mut hasher = Md5::new();
        let mut buffer = vec![0; 1024 * 1024];
        loop {
            match file.read(&mut buffer)? {
                0 => break,
                byte_count => hasher.update(&buffer[..byte_count]),
            }
        }
        let whole_hash: String = hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(format!("{short_fingerprint}{WHOLE_HASH_SEPARATOR}{whole_hash}"))
    };
    read_and_hash().unwrap_or_default()
}

/// Stands between a file's `fingerprint` and the hash of the whole file.
pub(super) const WHOLE_HASH_SEPARATOR: char = '+';

/// When the picture was taken, by its EXIF, as Unix seconds (camera time read as local time).
pub fn date_taken(path: &Path) -> Option<i64> {
    crate::info::camera_facts(path).taken_at
}

/// A picture file that is new to the library, or that differs from its entry there.
pub(super) struct FoundFile {
    pub path: PathBuf,
    folder: String,
    pub size: u64,
    pub mtime: i64,
    arrived_at: i64,
    /// Outside the library's folders (see `outside`).
    is_outside: bool,
}

impl FoundFile {
    /// None: no file is there.
    pub fn at(path: PathBuf, is_outside: bool) -> Option<FoundFile> {
        let metadata = std::fs::metadata(&path).ok().filter(|metadata| metadata.is_file())?;
        Some(FoundFile {
            folder: path_as_text(path.parent()?)?.to_string(),
            size: metadata.len(),
            mtime: mtime_of(&metadata),
            arrived_at: super::arrival_secs(&metadata),
            path,
            is_outside,
        })
    }
}

/// A file, with what was read from its contents. Reading can take a while, so it is done before the library
/// is locked.
pub(super) struct ReadPicture {
    file: FoundFile,
    fingerprint: String,
    date_taken: Option<i64>,
    is_misnamed: bool,
}

impl ReadPicture {
    /// None: it can't be read now.
    pub fn read(file: FoundFile) -> Option<ReadPicture> {
        let fingerprint = fingerprint(&file.path, file.size).ok()?;
        let date_taken = date_taken(&file.path);
        let is_misnamed = folder::repaired_path(&file.path).is_some();
        Some(ReadPicture { file, fingerprint, date_taken, is_misnamed })
    }
}

/// A folder that a scan looked into, and what differs there from the library.
struct FolderChanges {
    folder: String,
    mtime: i64,
    /// Pictures that the library has here, but whose files aren't there.
    gone_paths: Vec<String>,
    /// Back where they were, the same file.
    returned_paths: Vec<String>,
    /// New or changed.
    found: Vec<FoundFile>,
}

/// Brings the library up to date with the folders. Only folders whose own date changed are
/// looked into (a file added, removed or renamed changes it), unless `is_full`.
#[cfg(any(test, feature = "testing"))]
pub fn scan(conn: &mut Connection, is_full: bool) -> rusqlite::Result<ScanReport> {
    scan_with(conn, is_full, &HashSet::new())
}

/// Files that were read are written to the library together: this many, or as many as were read in this time.
const BATCH_FILES: usize = 200;
const BATCH_TIME: Duration = Duration::from_secs(1);

/// Like [`scan`], and also looks into the folders in `forced_folders` (where a file may have changed without
/// the folder's date changing).
///
/// The library is locked only for short moments, while something is written. Just before each write, the
/// files are checked again (see `look_then_lock`), as Apertiph itself may have moved one meanwhile. A
/// folder's date is saved only when all its pictures are written, so after a scan that was stopped, the next
/// one goes on from there.
pub fn scan_with(
    conn: &Connection,
    is_full: bool,
    forced_folders: &HashSet<PathBuf>,
) -> rusqlite::Result<ScanReport> {
    let mut report = ScanReport::default();
    scan_into_report(conn, is_full, forced_folders, &mut report)?;
    Ok(report)
}

/// The same, but puts what it changed into `report` step by step. So `report` is right also after an error,
/// and that matters: the next scan finds those changes already in the library and doesn't report them.
pub fn scan_into_report(
    conn: &Connection,
    is_full: bool,
    forced_folders: &HashSet<PathBuf>,
    report: &mut ScanReport,
) -> rusqlite::Result<()> {
    let known_folders: HashMap<String, i64> = {
        let mut statement = conn.prepare("SELECT path, mtime FROM folders")?;
        statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<Result<_, _>>()?
    };
    let mut seen_folders: HashSet<String> = HashSet::new();
    let mut folder_changes = vec![];
    for root in roots(conn)? {
        let mut folders_to_visit = vec![root];
        while let Some(folder) = folders_to_visit.pop() {
            let Some(folder_text) = path_as_text(&folder).map(str::to_string) else { continue };
            // A folder that can't be read now (its disk is unplugged) counts as gone, and so do its pictures.
            let Ok(metadata) = std::fs::metadata(&folder) else { continue };
            let Ok(entries) = std::fs::read_dir(&folder) else { continue };
            if !seen_folders.insert(folder_text.clone()) {
                continue;
            }
            let mtime = mtime_of(&metadata);
            let must_look_into = is_full
                || forced_folders.contains(&folder)
                || known_folders.get(&folder_text) != Some(&mtime);
            let mut files = vec![];
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with('.') {
                    crate::fsx::remove_if_left_over(&entry.path());
                    continue;
                }
                let Ok(file_type) = entry.file_type() else { continue };
                let path = entry.path();
                if file_type.is_dir() {
                    folders_to_visit.push(path);
                } else if must_look_into
                    && (file_type.is_file() || path.is_file())
                    && folder::is_picture(&path)
                {
                    files.push(path);
                }
            }
            if must_look_into {
                folder_changes.push(compare_folder(conn, folder_text, mtime, files)?);
            }
        }
    }
    let outside_changes = super::outside::find_outside_changes(conn)?;
    // First what is gone, so that a picture that was moved between any two folders is recognised as moved.
    let gone_folders: Vec<&String> =
        known_folders.keys().filter(|folder| !seen_folders.contains(*folder)).collect();
    let has_outside_changes =
        !outside_changes.gone_paths.is_empty() || !outside_changes.returned_paths.is_empty();
    if has_outside_changes
        || !gone_folders.is_empty()
        || folder_changes
            .iter()
            .any(|changes| !changes.gone_paths.is_empty() || !changes.returned_paths.is_empty())
    {
        let mut new_report = ScanReport::default();
        let (tx, (still_gone, still_back)) = look_then_lock(conn, || {
            let is_there = |path: &&String| Path::new(path).exists();
            let gone_pictures = folder_changes
                .iter()
                .flat_map(|changes| &changes.gone_paths)
                .chain(&outside_changes.gone_paths);
            let back_pictures = folder_changes
                .iter()
                .flat_map(|changes| &changes.returned_paths)
                .chain(&outside_changes.returned_paths);
            Ok((
                gone_pictures.filter(|path| !is_there(path)).collect::<Vec<_>>(),
                back_pictures.filter(is_there).collect::<Vec<_>>(),
            ))
        })?;
        for folder in gone_folders {
            new_report.missing += tx.execute(
                "UPDATE pictures SET missing_since = ?2
                 WHERE folder = ?1 AND missing_since IS NULL AND NOT outside",
                params![folder, now()],
            )?;
            tx.execute("DELETE FROM folders WHERE path = ?1", [folder])?;
        }
        for path in still_gone {
            new_report.missing += tx.execute(
                "UPDATE pictures SET missing_since = ?2 WHERE path = ?1 AND missing_since IS NULL",
                params![path, now()],
            )?;
        }
        for path in still_back {
            new_report.added += tx.execute(
                "UPDATE pictures SET missing_since = NULL, trashed = 0
                 WHERE path = ?1 AND missing_since IS NOT NULL",
                [path],
            )?;
        }
        tx.commit()?;
        report.add(new_report);
    }
    // Then the new and changed files, some at a time. Each folder is finished after its last file.
    let mut batch = Batch::default();
    let mut batch_start = Instant::now();
    let found_by_folder =
        folder_changes.into_iter().map(|changes| (changes.found, Some((changes.folder, changes.mtime))));
    for (found_files, finished_folder) in found_by_folder.chain([(outside_changes.found, None)]) {
        for file in found_files {
            debug_assert!(conn.is_autocommit(), "no lock on the library while a file is read");
            let folder = file.folder.clone();
            match ReadPicture::read(file) {
                Some(picture) => batch.pictures.push(picture),
                // It can't be read now: every scan tries again.
                None => {
                    batch.unsettled_folders.insert(folder);
                }
            }
            if batch.pictures.len() >= BATCH_FILES || batch_start.elapsed() > BATCH_TIME {
                batch.write(conn, report)?;
                batch_start = Instant::now();
            }
        }
        batch.finished_folders.extend(finished_folder);
    }
    batch.write(conn, report)?;
    report.moved += super::outside::put_originals_back_in_albums(conn)?;
    report.moved += super::outside::let_copies_stand_in(conn)?;
    forget_long_gone(conn)
}

/// Writes pictures outside the library's folders, which have been read, to the library. The caller commits the
/// transaction.
pub(super) fn write_outside_pictures(
    conn: &Connection,
    pictures: Vec<ReadPicture>,
) -> rusqlite::Result<rusqlite::Transaction<'_>> {
    Ok(Batch { pictures, ..Batch::default() }.begin_write(conn)?.0)
}

/// Checks files on the disk with `look`, then locks the library, so that what was seen can be written. It isn't
/// done the other way round, because a slow disk (a network folder) would then keep everything else from
/// writing. If something else wrote to the library meanwhile, or the lock took long to get, `look` runs
/// again: Apertiph may have moved a file, or another program may have saved one.
fn look_then_lock<T>(
    conn: &Connection,
    mut look: impl FnMut() -> rusqlite::Result<T>,
) -> rusqlite::Result<(rusqlite::Transaction<'_>, T)> {
    /// After this many tries it is written all the same. If something is wrong then, the next scan corrects it.
    const MAX_LOOKS: usize = 5;
    const MAX_LOCK_WAIT: Duration = Duration::from_millis(50);
    // This number changes when another connection has written.
    let data_version = || conn.query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0));
    let mut look_count = 0;
    loop {
        let version_before = data_version()?;
        let look_result = look()?;
        look_count += 1;
        let lock_asked_at = Instant::now();
        let tx = begin_transaction(conn)?;
        let is_fresh = lock_asked_at.elapsed() < MAX_LOCK_WAIT && data_version()? == version_before;
        if is_fresh || look_count == MAX_LOOKS {
            return Ok((tx, look_result));
        }
    }
}

/// Compares a folder's pictures with what the library has there.
fn compare_folder(
    conn: &Connection,
    folder: String,
    mtime: i64,
    files: Vec<PathBuf>,
) -> rusqlite::Result<FolderChanges> {
    /// Its size, its date, whether it is missing, and whether it is outside the library's folders.
    type KnownFile = (i64, i64, bool, bool);
    let mut statement = conn.prepare_cached(
        "SELECT path, size, mtime, missing_since IS NOT NULL, outside FROM pictures WHERE folder = ?1",
    )?;
    let mut known_files: HashMap<String, KnownFile> = statement
        .query_map([&folder], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))))?
        .collect::<Result<_, _>>()?;
    let mut changes =
        FolderChanges { folder, mtime, gone_paths: vec![], returned_paths: vec![], found: vec![] };
    for path in files {
        let Some(path_text) = path_as_text(&path) else { continue };
        let Some(file) = FoundFile::at(path.clone(), false) else { continue };
        match known_files.remove(path_text) {
            Some((size, mtime, is_missing, false)) if (size, mtime) == (file.size as i64, file.mtime) => {
                if is_missing {
                    changes.returned_paths.push(path_text.to_string());
                }
            }
            _ => changes.found.push(file),
        }
    }
    changes.gone_paths = known_files
        .into_iter()
        .filter(|(_, (_, _, is_missing, _))| !is_missing)
        .map(|(path, _)| path)
        .collect();
    Ok(changes)
}

/// What is to be written to the library at once.
#[derive(Default)]
struct Batch {
    pictures: Vec<ReadPicture>,
    /// Folders whose pictures are all read, and the folders' dates.
    finished_folders: Vec<(String, i64)>,
    /// Folders with a file that changed after it was read, or couldn't be read. The next scan looks into
    /// them again, whatever their date.
    unsettled_folders: HashSet<String>,
}

impl Batch {
    fn write(&mut self, conn: &Connection, report: &mut ScanReport) -> rusqlite::Result<()> {
        if self.pictures.is_empty() && self.finished_folders.is_empty() {
            return Ok(());
        }
        let (tx, new_report) = self.begin_write(conn)?;
        tx.commit()?;
        report.add(new_report);
        Ok(())
    }

    /// The same, but the caller commits the transaction. Also returns what it changed.
    fn begin_write<'c>(
        &mut self,
        conn: &'c Connection,
    ) -> rusqlite::Result<(rusqlite::Transaction<'c>, ScanReport)> {
        let mut new_report = ScanReport::default();
        let (tx, (are_unchanged, maybe_existing_paths)) = look_then_lock(conn, || {
            let is_unchanged = |picture: &ReadPicture| {
                std::fs::metadata(&picture.file.path).is_ok_and(|metadata| {
                    metadata.len() == picture.file.size && mtime_of(&metadata) == picture.file.mtime
                })
            };
            let are_unchanged: Vec<bool> = self.pictures.iter().map(is_unchanged).collect();
            Ok((are_unchanged, find_maybe_existing_paths(conn, &self.pictures)?))
        })?;
        for (picture, is_unchanged) in self.pictures.drain(..).zip(are_unchanged) {
            // If the file was moved or changed after it was read, the next scan takes it.
            if is_unchanged {
                write_picture(&tx, picture, &maybe_existing_paths, &mut new_report)?;
            } else {
                self.unsettled_folders.insert(picture.file.folder);
            }
        }
        for (folder, mtime) in self.finished_folders.drain(..) {
            let mtime = if self.unsettled_folders.contains(&folder) { 0 } else { mtime };
            tx.execute(
                "INSERT INTO folders (path, mtime) VALUES (?1, ?2)
                 ON CONFLICT(path) DO UPDATE SET mtime = excluded.mtime",
                params![folder, mtime],
            )?;
        }
        Ok((tx, new_report))
    }
}

/// The library's entry for a missing picture.
struct MissingPicture {
    id: i64,
    has_marks: bool,
    /// Its file may still be at its path, though it can't be seen now (its disk may be unplugged).
    may_still_exist: bool,
}

/// The missing picture that the file at `path` most likely is, or is a copy of: one with this fingerprint
/// (rules 2 and 4 in docs/design.md, "Whose marks a file gets").
fn find_missing_picture(
    conn: &Connection,
    path: &Path,
    fingerprint: &str,
    maybe_existing_paths: &HashSet<String>,
) -> rusqlite::Result<Option<MissingPicture>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT id, path, {} FROM pictures WHERE fingerprint = ?1 AND missing_since IS NOT NULL
         ORDER BY missing_since DESC, id DESC",
        marks::has_marks_sql("pictures")
    ))?;
    let missing_entries: Vec<(i64, String, bool)> = statement
        .query_map([fingerprint], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let candidates = missing_entries.into_iter().map(|(id, old_path, has_marks)| {
        let may_still_exist = maybe_existing_paths.contains(&old_path);
        // A whole folder renamed: each picture is found by its name in it.
        let is_namesake = may_still_exist && Path::new(&old_path).file_name() == path.file_name();
        (
            (may_still_exist, !is_namesake, !is_namesake && !has_marks),
            MissingPicture { id, has_marks, may_still_exist },
        )
    });
    Ok(candidates.min_by_key(|(rank, _)| *rank).map(|(_, picture)| picture))
}

/// Of the missing pictures with the same contents as these files, the paths where the original file may still
/// be: the file is there (its folder was taken out of the library), or its folder is gone or empty (its disk
/// may be unplugged).
fn find_maybe_existing_paths(
    conn: &Connection,
    pictures: &[ReadPicture],
) -> rusqlite::Result<HashSet<String>> {
    let mut statement = conn
        .prepare_cached("SELECT path FROM pictures WHERE fingerprint = ?1 AND missing_since IS NOT NULL")?;
    let mut maybe_existing_paths = HashSet::new();
    for picture in pictures {
        for path in statement.query_map([&picture.fingerprint], |row| row.get::<_, String>(0))? {
            let path = path?;
            let file_path = Path::new(&path);
            // (A path that isn't absolute was given up, as another picture has it now: see `release_path`.)
            if file_path.is_absolute()
                && (file_path.exists() || file_path.parent().is_some_and(super::is_away))
            {
                maybe_existing_paths.insert(path);
            }
        }
    }
    Ok(maybe_existing_paths)
}

fn write_picture(
    tx: &Connection,
    picture: ReadPicture,
    maybe_existing_paths: &HashSet<String>,
    report: &mut ScanReport,
) -> rusqlite::Result<()> {
    let ReadPicture { file, fingerprint, date_taken, is_misnamed } = picture;
    let Some(path) = path_as_text(&file.path) else { return Ok(()) };
    // Whose marks it gets: the rules are in docs/design.md ("Whose marks a file gets").
    let entry_here: Option<(i64, String, Option<i64>)> = tx
        .prepare_cached("SELECT id, fingerprint, missing_since FROM pictures WHERE path = ?1")?
        .query_row([path], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .optional()?;
    let is_same_file =
        entry_here.as_ref().is_some_and(|(_, known_fingerprint, _)| *known_fingerprint == fingerprint);
    // The file was saved again with new contents, under the same name.
    let rewritten_id = entry_here
        .as_ref()
        .filter(|(_, _, missing_since)| {
            missing_since.is_none_or(|since| since >= now() - MAX_REWRITE_GAP_SECS)
        })
        .map(|(id, ..)| *id);
    let missing_picture = if is_same_file {
        None
    } else {
        find_missing_picture(tx, &file.path, &fingerprint, maybe_existing_paths)?
    };
    let has_moved = missing_picture
        .as_ref()
        .is_some_and(|picture| !picture.may_still_exist && (picture.has_marks || rewritten_id.is_none()));
    let (entry_id, marks_source_id) = match (&entry_here, missing_picture) {
        (Some((id, ..)), _) if is_same_file => (Some(*id), None),
        (_, Some(missing_picture)) if has_moved => (Some(missing_picture.id), None),
        _ if rewritten_id.is_some() => (rewritten_id, None),
        (_, missing_picture) => (None, missing_picture.map(|picture| picture.id)),
    };
    if let Some((id, ..)) = entry_here {
        if entry_id == Some(id) {
            report.updated += 1;
        } else {
            marks::release_path(tx, path)?;
        }
    }
    report.moved += has_moved as usize;
    let (size, mtime) = (file.size as i64, file.mtime);
    match entry_id {
        Some(id) => {
            tx.prepare_cached(
                "UPDATE pictures SET path = ?2, folder = ?3, size = ?4, mtime = ?5, taken = ?6,
                 fingerprint = ?7, outside = ?8, missing_since = NULL, trashed = 0 WHERE id = ?1",
            )?
            .execute(params![
                id,
                path,
                file.folder,
                size,
                mtime,
                date_taken,
                fingerprint,
                file.is_outside
            ])?;
        }
        None => {
            tx.prepare_cached(
                "INSERT INTO pictures (path, folder, size, mtime, taken, fingerprint, added, outside)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?
            .execute(params![
                path,
                file.folder,
                size,
                mtime,
                date_taken,
                fingerprint,
                file.arrived_at,
                file.is_outside
            ])?;
            if let Some(original_id) = marks_source_id {
                marks::copy_marks(tx, original_id, tx.last_insert_rowid())?;
            }
            report.added += 1;
            if is_misnamed && !file.is_outside {
                report.misnamed.push(file.path);
            }
        }
    }
    Ok(())
}

/// Forgets the pictures that have been missing for long, but not those that have marks: whether a picture was
/// deleted or its disk lies in a drawer can't be known, so those are kept without a time limit.
fn forget_long_gone(conn: &Connection) -> rusqlite::Result<()> {
    let long_gone_sql =
        format!("FROM pictures WHERE missing_since < ?1 AND NOT {}", marks::has_marks_sql("pictures"));
    let missing_before = now() - KEEP_MISSING_SECS;
    if conn.prepare(&format!("SELECT 1 {long_gone_sql} LIMIT 1"))?.exists([missing_before])? {
        conn.execute(&format!("DELETE {long_gone_sql}"), [missing_before])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// The disk is looked at without the lock, and again if something was written meanwhile.
    #[test]
    fn the_lock_comes_after_the_look() {
        let temp_dir = TempDir::new("lock-after");
        let library_file = temp_dir.path().join("lib/library.db");
        let conn = super::super::open(&library_file).unwrap();
        let other_conn = super::super::open(&library_file).unwrap();
        other_conn.pragma_update(None, "busy_timeout", 0).unwrap();
        let write = || other_conn.execute("INSERT INTO tags (name) VALUES (hex(randomblob(8)))", []);
        for (writes, expected_looks) in [(0, 1), (2, 3), (99, 5)] {
            let mut look_count = 0;
            let (tx, looks_seen) = look_then_lock(&conn, || {
                look_count += 1;
                if look_count <= writes {
                    write().expect("not locked while the disk is looked at");
                }
                Ok(look_count)
            })
            .unwrap();
            assert_eq!(looks_seen, expected_looks);
            assert!(write().is_err(), "locked now");
            tx.commit().unwrap();
            write().unwrap();
        }
    }
}
