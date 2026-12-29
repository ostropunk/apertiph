//! The library's folders ("roots"), and scanning them: new pictures, changed ones, moved ones
//! (found again by their fingerprint) and missing ones (kept a while, in case they come back).

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use md5::{Digest, Md5};
use rusqlite::{Connection, OptionalExtension, params};

use super::{KEEP_MISSING_SECS, REWRITE_SECS, begin, marks, mtime_of, now, text};
use crate::folder;

pub fn roots(conn: &Connection) -> rusqlite::Result<Vec<PathBuf>> {
    let mut st = conn.prepare("SELECT path FROM roots ORDER BY path")?;
    let rows = st.query_map([], |r| r.get::<_, String>(0))?;
    rows.map(|r| r.map(PathBuf::from)).collect()
}

/// `path` as the library spells it, if it is in one of `roots`: a library folder may be a link, or
/// be reached through one (moved to a bigger disk, a link left in its place), and the file named
/// by another way. None: outside, or gone.
pub fn path_in(roots: &[PathBuf], path: &Path) -> Option<PathBuf> {
    // A link to a picture is a picture of the folder it is in; else the file it leads to counts.
    let itself = (!path.is_dir())
        .then(|| Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?)))
        .flatten()
        .filter(|p| p.exists());
    let leads_to = path.canonicalize().ok();
    let spelled_so = roots.iter().filter(|r| path.starts_with(r));
    let roots: Vec<(&PathBuf, PathBuf)> = spelled_so
        .chain(roots.iter().filter(|r| !path.starts_with(r)))
        .filter_map(|r| Some((r, r.canonicalize().ok()?)))
        .collect();
    [itself, leads_to].into_iter().flatten().find_map(|p| {
        roots.iter().find_map(|(root, real)| {
            let rest = p.strip_prefix(real).ok()?;
            Some(if rest.as_os_str().is_empty() { root.to_path_buf() } else { root.join(rest) })
        })
    })
}

pub fn add_root(conn: &Connection, path: &Path) -> rusqlite::Result<()> {
    if let Some(p) = text(path) {
        conn.execute("INSERT OR IGNORE INTO roots (path) VALUES (?1)", [p])?;
    }
    Ok(())
}

/// Whether a folder isn't there now: it can't be read, or is empty (the place where a disk that is
/// unplugged was).
pub fn is_away(folder: &Path) -> bool {
    std::fs::read_dir(folder).map_or(true, |mut entries| entries.next().is_none())
}

/// Stops keeping track of a folder. Its pictures count as missing (so what only the library knows
/// about them survives a while), unless another folder in the library still holds them, or an album has
/// them.
pub fn remove_root(conn: &Connection, path: &Path) -> rusqlite::Result<()> {
    let Some(p) = text(path) else { return Ok(()) };
    let tx = begin(conn)?;
    let conn = &tx;
    conn.execute("DELETE FROM roots WHERE path = ?1", [p])?;
    let others = roots(conn)?;
    let still_held = |f: &Path| others.iter().any(|r| f.starts_with(r));
    // Those in albums stay, as pictures outside the library's folders.
    let in_albums: Vec<String> = conn
        .prepare("SELECT path FROM pictures WHERE id IN (SELECT picture FROM album_pictures)")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for picture in in_albums.iter().filter(|p| Path::new(p).is_absolute()) {
        if !super::is_scanned(&others, Path::new(picture)) {
            conn.execute("UPDATE pictures SET outside = 1 WHERE path = ?1", [picture])?;
        }
    }
    let mut st = conn.prepare("SELECT path FROM folders")?;
    let folders: Vec<String> = st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    for f in folders {
        let fp = Path::new(&f);
        if fp.starts_with(path) && !still_held(fp) {
            forget_folder(conn, &f)?;
        }
    }
    drop(st);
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
    /// New pictures whose names lack the ending their contents call for (`folder::repaired_name`).
    pub misnamed: Vec<PathBuf>,
}

impl ScanReport {
    pub fn changed(&self) -> bool {
        self.added + self.updated + self.moved + self.missing > 0
    }

    fn add(&mut self, more: ScanReport) {
        self.added += more.added;
        self.updated += more.updated;
        self.moved += more.moved;
        self.missing += more.missing;
        self.misnamed.extend(more.misnamed);
    }
}

/// A fingerprint that finds a picture again after a move or rename: its size and a hash of its
/// first and last 64 KiB.
pub fn fingerprint(path: &Path, size: u64) -> std::io::Result<String> {
    const PART: u64 = 64 * 1024;
    let mut f = File::open(path)?;
    let mut h = Md5::new();
    h.update(size.to_le_bytes());
    let mut buf = vec![0; PART.min(size) as usize];
    f.read_exact(&mut buf)?;
    h.update(&buf);
    if size > PART {
        let start = size.saturating_sub(PART).max(PART);
        f.seek(SeekFrom::Start(start))?;
        let mut tail = vec![0; (size - start) as usize];
        f.read_exact(&mut tail)?;
        h.update(&tail);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The fingerprint of the file as it is now ("" if it can't be read).
#[cfg(any(test, feature = "testing"))]
pub fn fingerprint_now(path: &Path) -> String {
    std::fs::metadata(path).and_then(|m| fingerprint(path, m.len())).unwrap_or_default()
}

/// The fingerprint of the file as it is now with a hash of all its contents after it ("" if it can't be
/// read), for what may not be put on another picture (see
/// `SavedEdits::are_made_on`). Reads the whole file.
pub fn whole_fingerprint_now(path: &Path) -> String {
    let whole = || -> std::io::Result<String> {
        let mut file = File::open(path)?;
        let ends = fingerprint(path, file.metadata()?.len())?;
        let mut h = Md5::new();
        let mut buf = vec![0; 1024 * 1024];
        loop {
            match file.read(&mut buf)? {
                0 => break,
                n => h.update(&buf[..n]),
            }
        }
        let all: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        Ok(format!("{ends}{WHOLE}{all}"))
    };
    whole().unwrap_or_default()
}

/// Between a file's `fingerprint` and the hash of all of it.
pub(super) const WHOLE: char = '+';

/// When the picture was taken, by its EXIF, as Unix seconds (camera time read as local time).
pub fn taken(path: &Path) -> Option<i64> {
    crate::info::shot(path).taken
}

/// A picture's file that is new to the library, or not as it knows it.
pub(super) struct Found {
    pub path: PathBuf,
    folder: String,
    pub size: u64,
    pub mtime: i64,
    arrived: i64,
    /// Outside the library's folders (see `outside`).
    outside: bool,
}

impl Found {
    /// None: no file is there.
    pub fn at(path: PathBuf, outside: bool) -> Option<Found> {
        let meta = std::fs::metadata(&path).ok().filter(|m| m.is_file())?;
        Some(Found {
            folder: text(path.parent()?)?.to_string(),
            size: meta.len(),
            mtime: mtime_of(&meta),
            arrived: super::arrived_of(&meta),
            path,
            outside,
        })
    }
}

/// What its contents say: read without the library's lock, as it can take a while.
pub(super) struct Contents {
    file: Found,
    fingerprint: String,
    taken: Option<i64>,
    misnamed: bool,
}

impl Contents {
    /// None: it can't be read now.
    pub fn read(file: Found) -> Option<Contents> {
        let fingerprint = fingerprint(&file.path, file.size).ok()?;
        let taken = taken(&file.path);
        let misnamed = folder::repaired_name(&file.path).is_some();
        Some(Contents { file, fingerprint, taken, misnamed })
    }
}

/// A folder that was looked into.
struct Looked {
    path: String,
    mtime: i64,
    /// Pictures the library has here that aren't.
    gone: Vec<String>,
    /// Back where they were, the same file.
    back: Vec<String>,
    /// New or changed.
    found: Vec<Found>,
}

/// Brings the library up to date with the folders. Only folders whose own date changed are
/// looked into (a file added, removed or renamed changes it), unless `full`.
#[cfg(any(test, feature = "testing"))]
pub fn scan(conn: &mut Connection, full: bool) -> rusqlite::Result<ScanReport> {
    scan_with(conn, full, &HashSet::new())
}

/// Files read before they are written to the library together, and the longest they wait.
const BATCH_FILES: usize = 200;
const BATCH_TIME: Duration = Duration::from_secs(1);

/// Like [`scan`], also looking into the folders in `force` (where a file may have changed
/// without the folder's date changing).
///
/// The library is locked only while something is written, a moment at a time; what was seen before
/// is looked at again just before (see `lock_after`), as Apertiph itself may have moved a file
/// meanwhile. A folder counts as seen when all of it is written: a scan that is stopped goes on from
/// there the next time.
pub fn scan_with(conn: &Connection, full: bool, force: &HashSet<PathBuf>) -> rusqlite::Result<ScanReport> {
    let mut report = ScanReport::default();
    scan_telling(conn, full, force, &mut report)?;
    Ok(report)
}

/// The same; `report` has what is in the library now, also after an error: the next scan finds that
/// known already, and says nothing of it.
pub fn scan_telling(
    conn: &Connection,
    full: bool,
    force: &HashSet<PathBuf>,
    report: &mut ScanReport,
) -> rusqlite::Result<()> {
    let known_folders: HashMap<String, i64> = {
        let mut st = conn.prepare("SELECT path, mtime FROM folders")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    let mut seen: HashSet<String> = HashSet::new();
    let mut looked = vec![];
    for root in roots(conn)? {
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            let Some(dir_s) = text(&dir).map(str::to_string) else { continue };
            // One that can't be read now (its disk unplugged) is gone for now, like its pictures.
            let Ok(meta) = std::fs::metadata(&dir) else { continue };
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            if !seen.insert(dir_s.clone()) {
                continue;
            }
            let mtime = mtime_of(&meta);
            let changed = full || force.contains(&dir) || known_folders.get(&dir_s) != Some(&mtime);
            let mut files = vec![];
            for e in entries.flatten() {
                if e.file_name().to_string_lossy().starts_with('.') {
                    crate::fsx::remove_if_left_over(&e.path());
                    continue;
                }
                let Ok(ft) = e.file_type() else { continue };
                let p = e.path();
                if ft.is_dir() {
                    stack.push(p);
                } else if changed && (ft.is_file() || p.is_file()) && folder::is_picture(&p) {
                    files.push(p);
                }
            }
            if changed {
                looked.push(look(conn, dir_s, mtime, files)?);
            }
        }
    }
    let outside = super::outside::look_outside(conn)?;
    // What is gone first, so that a picture moved from any folder to any other is found as moved.
    let gone: Vec<&String> = known_folders.keys().filter(|f| !seen.contains(*f)).collect();
    let any_outside = !outside.gone.is_empty() || !outside.back.is_empty();
    if any_outside || !gone.is_empty() || looked.iter().any(|l| !l.gone.is_empty() || !l.back.is_empty()) {
        let mut new = ScanReport::default();
        let (tx, (still_gone, still_back)) = lock_after(conn, || {
            let is_there = |p: &&String| Path::new(p).exists();
            let gone = looked.iter().flat_map(|l| &l.gone).chain(&outside.gone);
            let back = looked.iter().flat_map(|l| &l.back).chain(&outside.back);
            Ok((gone.filter(|p| !is_there(p)).collect::<Vec<_>>(), back.filter(is_there).collect::<Vec<_>>()))
        })?;
        for f in gone {
            new.missing += tx.execute(
                "UPDATE pictures SET missing_since = ?2
                 WHERE folder = ?1 AND missing_since IS NULL AND NOT outside",
                params![f, now()],
            )?;
            tx.execute("DELETE FROM folders WHERE path = ?1", [f])?;
        }
        for p in still_gone {
            new.missing += tx.execute(
                "UPDATE pictures SET missing_since = ?2 WHERE path = ?1 AND missing_since IS NULL",
                params![p, now()],
            )?;
        }
        for p in still_back {
            new.added += tx.execute(
                "UPDATE pictures SET missing_since = NULL, trashed = 0
                 WHERE path = ?1 AND missing_since IS NOT NULL",
                [p],
            )?;
        }
        tx.commit()?;
        report.add(new);
    }
    // Then the new and changed ones, some at a time, and each folder after its last.
    let mut batch = Batch::default();
    let mut since = Instant::now();
    let folders = looked.into_iter().map(|l| (l.found, Some((l.path, l.mtime))));
    for (found, folder) in folders.chain([(outside.found, None)]) {
        for file in found {
            debug_assert!(conn.is_autocommit(), "no lock on the library while a file is read");
            let folder = file.folder.clone();
            match Contents::read(file) {
                Some(read) => batch.read.push(read),
                // It can't be read now: every scan tries again.
                None => {
                    batch.unsettled.insert(folder);
                }
            }
            if batch.read.len() >= BATCH_FILES || since.elapsed() > BATCH_TIME {
                batch.write(conn, report)?;
                since = Instant::now();
            }
        }
        batch.whole.extend(folder);
    }
    batch.write(conn, report)?;
    report.moved += super::outside::take_places_back(conn)?;
    report.moved += super::outside::follow_copies(conn)?;
    forget_long_gone(conn)
}

/// Pictures that were read outside the library's folders, into the library.
/// They are in it once the caller ends the transaction.
pub(super) fn write_new(
    conn: &Connection,
    read: Vec<Contents>,
) -> rusqlite::Result<rusqlite::Transaction<'_>> {
    Ok(Batch { read, ..Batch::default() }.begin_write(conn)?.0)
}

/// Looks at the disk with `look`, then locks the library to write what that saw. Not the other way
/// round: a slow disk (a network folder) would keep everything else from writing. If something else
/// wrote in between, or the lock was long in coming, it is looked at again: Apertiph may have moved a
/// file, or another program saved one.
fn lock_after<T>(
    conn: &Connection,
    mut look: impl FnMut() -> rusqlite::Result<T>,
) -> rusqlite::Result<(rusqlite::Transaction<'_>, T)> {
    /// After so many it is written all the same: what is wrong then, the next scan finds.
    const MOST_LOOKS: usize = 5;
    const LONG: Duration = Duration::from_millis(50);
    // It changes when another connection writes.
    let version = || conn.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0));
    let mut looks = 0;
    loop {
        let before = version()?;
        let seen = look()?;
        looks += 1;
        let asked = Instant::now();
        let tx = begin(conn)?;
        let is_fresh = asked.elapsed() < LONG && version()? == before;
        if is_fresh || looks == MOST_LOOKS {
            return Ok((tx, seen));
        }
    }
}

/// Compares a folder's pictures with what the library has there.
fn look(conn: &Connection, path: String, mtime: i64, files: Vec<PathBuf>) -> rusqlite::Result<Looked> {
    /// Its size, date, whether it is missing, and whether it was outside the library's folders.
    type Known = (i64, i64, bool, bool);
    let mut st = conn.prepare_cached(
        "SELECT path, size, mtime, missing_since IS NOT NULL, outside FROM pictures WHERE folder = ?1",
    )?;
    let mut known: HashMap<String, Known> = st
        .query_map([&path], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))))?
        .collect::<Result<_, _>>()?;
    let mut l = Looked { path, mtime, gone: vec![], back: vec![], found: vec![] };
    for p in files {
        let Some(ps) = text(&p) else { continue };
        let Some(file) = Found::at(p.clone(), false) else { continue };
        match known.remove(ps) {
            Some((size, mtime, missing, false)) if (size, mtime) == (file.size as i64, file.mtime) => {
                if missing {
                    l.back.push(ps.to_string());
                }
            }
            _ => l.found.push(file),
        }
    }
    l.gone = known.into_iter().filter(|(_, (_, _, missing, _))| !missing).map(|(p, _)| p).collect();
    Ok(l)
}

/// What is to be written to the library at once.
#[derive(Default)]
struct Batch {
    read: Vec<Contents>,
    /// Folders with all their pictures written, and their dates.
    whole: Vec<(String, i64)>,
    /// Folders with a file that changed since it was looked at, or couldn't be read: not seen yet,
    /// whatever their date.
    unsettled: HashSet<String>,
}

impl Batch {
    fn write(&mut self, conn: &Connection, report: &mut ScanReport) -> rusqlite::Result<()> {
        if self.read.is_empty() && self.whole.is_empty() {
            return Ok(());
        }
        let (tx, new) = self.begin_write(conn)?;
        tx.commit()?;
        report.add(new);
        Ok(())
    }

    /// The same, for the caller to end; and what is new with it.
    fn begin_write<'c>(
        &mut self,
        conn: &'c Connection,
    ) -> rusqlite::Result<(rusqlite::Transaction<'c>, ScanReport)> {
        let mut new = ScanReport::default();
        let (tx, (as_they_were, back)) = lock_after(conn, || {
            let is_as_it_was = |r: &Contents| {
                std::fs::metadata(&r.file.path)
                    .is_ok_and(|m| m.len() == r.file.size && mtime_of(&m) == r.file.mtime)
            };
            let as_they_were: Vec<bool> = self.read.iter().map(is_as_it_was).collect();
            Ok((as_they_were, may_be_back(conn, &self.read)?))
        })?;
        for (r, as_it_was) in self.read.drain(..).zip(as_they_were) {
            // Moved, or changed again, since it was read: the next scan has it.
            if as_it_was {
                write_picture(&tx, r, &back, &mut new)?;
            } else {
                self.unsettled.insert(r.file.folder);
            }
        }
        for (path, mtime) in self.whole.drain(..) {
            let mtime = if self.unsettled.contains(&path) { 0 } else { mtime };
            tx.execute(
                "INSERT INTO folders (path, mtime) VALUES (?1, ?2)
                 ON CONFLICT(path) DO UPDATE SET mtime = excluded.mtime",
                params![path, mtime],
            )?;
        }
        Ok((tx, new))
    }
}

/// The record of a picture that is missing.
struct Gone {
    id: i64,
    has_marks: bool,
    /// Its file may be where it was, though it isn't seen now.
    may_be_back: bool,
}

/// The missing picture that the file at `path`, with this fingerprint, most likely is or is a copy of
/// (rules 2 and 4).
fn gone_picture(
    conn: &Connection,
    path: &Path,
    fingerprint: &str,
    back: &HashSet<String>,
) -> rusqlite::Result<Option<Gone>> {
    let mut st = conn.prepare_cached(&format!(
        "SELECT id, path, {} FROM pictures WHERE fingerprint = ?1 AND missing_since IS NOT NULL
         ORDER BY missing_since DESC, id DESC",
        marks::has_marks("pictures")
    ))?;
    let latest_first: Vec<(i64, String, bool)> =
        st.query_map([fingerprint], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
    let candidates = latest_first.into_iter().map(|(id, old_path, has_marks)| {
        let may_be_back = back.contains(&old_path);
        // A whole folder renamed: each picture is found by its name in it.
        let is_namesake = may_be_back && Path::new(&old_path).file_name() == path.file_name();
        ((may_be_back, !is_namesake, !is_namesake && !has_marks), Gone { id, has_marks, may_be_back })
    });
    Ok(candidates.min_by_key(|(rank, _)| *rank).map(|(_, gone)| gone))
}

/// Of the missing pictures with the contents of these files, the paths where the file may be: it is there
/// (its folder was taken out of the library), or its folder isn't, or is empty: its disk may be away.
fn may_be_back(conn: &Connection, read: &[Contents]) -> rusqlite::Result<HashSet<String>> {
    let mut st = conn
        .prepare_cached("SELECT path FROM pictures WHERE fingerprint = ?1 AND missing_since IS NOT NULL")?;
    let mut back = HashSet::new();
    for r in read {
        for path in st.query_map([&r.fingerprint], |r| r.get::<_, String>(0))? {
            let path = path?;
            let p = Path::new(&path);
            // (A relative path is no place: another picture has that now, see `give_up_path`.)
            if p.is_absolute() && (p.exists() || p.parent().is_some_and(is_away)) {
                back.insert(path);
            }
        }
    }
    Ok(back)
}

fn write_picture(
    tx: &Connection,
    r: Contents,
    back: &HashSet<String>,
    report: &mut ScanReport,
) -> rusqlite::Result<()> {
    let Contents { file, fingerprint, taken, misnamed } = r;
    let Some(path) = text(&file.path) else { return Ok(()) };
    // Whose marks it gets: the rules are in docs/design.md ("Whose marks a file gets").
    let here: Option<(i64, String, Option<i64>)> = tx
        .prepare_cached("SELECT id, fingerprint, missing_since FROM pictures WHERE path = ?1")?
        .query_row([path], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    let is_same_file = here.as_ref().is_some_and(|(_, known, _)| *known == fingerprint);
    // Saved again under its name, with new contents.
    let rewritten = here
        .as_ref()
        .filter(|(_, _, missing_since)| missing_since.is_none_or(|t| t >= now() - REWRITE_SECS))
        .map(|(id, ..)| *id);
    let gone = if is_same_file { None } else { gone_picture(tx, &file.path, &fingerprint, back)? };
    let has_moved = gone.as_ref().is_some_and(|g| !g.may_be_back && (g.has_marks || rewritten.is_none()));
    let (record, marks_from) = match (&here, gone) {
        (Some((id, ..)), _) if is_same_file => (Some(*id), None),
        (_, Some(gone)) if has_moved => (Some(gone.id), None),
        _ if rewritten.is_some() => (rewritten, None),
        (_, gone) => (None, gone.map(|g| g.id)),
    };
    if let Some((id, ..)) = here {
        if record == Some(id) {
            report.updated += 1;
        } else {
            marks::give_up_path(tx, path)?;
        }
    }
    report.moved += has_moved as usize;
    let (size, mtime) = (file.size as i64, file.mtime);
    match record {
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
                taken,
                fingerprint,
                file.outside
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
                taken,
                fingerprint,
                file.arrived,
                file.outside
            ])?;
            if let Some(original) = marks_from {
                marks::copy_marks(tx, original, tx.last_insert_rowid())?;
            }
            report.added += 1;
            if misnamed && !file.outside {
                report.misnamed.push(file.path);
            }
        }
    }
    Ok(())
}

/// Forgets the pictures gone for long, if nothing only the library knows would go with them.
/// (Whether one was deleted, or its disk is in a drawer, can't be told: a marked one is kept for as
/// long as it takes.)
fn forget_long_gone(conn: &Connection) -> rusqlite::Result<()> {
    let them = format!("FROM pictures WHERE missing_since < ?1 AND NOT {}", marks::has_marks("pictures"));
    let before = now() - KEEP_MISSING_SECS;
    if conn.prepare(&format!("SELECT 1 {them} LIMIT 1"))?.exists([before])? {
        conn.execute(&format!("DELETE {them}"), [before])?;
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
        let d = TempDir::new("lock-after");
        let db = d.path().join("lib/library.db");
        let conn = super::super::open(&db).unwrap();
        let other = super::super::open(&db).unwrap();
        other.pragma_update(None, "busy_timeout", 0).unwrap();
        let write = || other.execute("INSERT INTO tags (name) VALUES (hex(randomblob(8)))", []);
        for (writes, looks_wanted) in [(0, 1), (2, 3), (99, 5)] {
            let mut looks = 0;
            let (tx, seen) = lock_after(&conn, || {
                looks += 1;
                if looks <= writes {
                    write().expect("not locked while the disk is looked at");
                }
                Ok(looks)
            })
            .unwrap();
            assert_eq!(seen, looks_wanted);
            assert!(write().is_err(), "locked now");
            tx.commit().unwrap();
            write().unwrap();
        }
    }
}
