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

/// Whether a library folder isn't there now: it can't be read, or is empty (the place where a disk
/// that is unplugged was).
pub fn is_away(root: &Path) -> bool {
    std::fs::read_dir(root).map_or(true, |mut entries| entries.next().is_none())
}

/// Stops keeping track of a folder. Its pictures count as missing (so what only the library knows
/// about them survives a while), unless another folder in the library still holds them.
pub fn remove_root(conn: &Connection, path: &Path) -> rusqlite::Result<()> {
    let Some(p) = text(path) else { return Ok(()) };
    let tx = begin(conn)?;
    let conn = &tx;
    conn.execute("DELETE FROM roots WHERE path = ?1", [p])?;
    let others = roots(conn)?;
    let still_held = |f: &Path| others.iter().any(|r| f.starts_with(r));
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
        "UPDATE pictures SET missing_since = ?2 WHERE folder = ?1 AND missing_since IS NULL",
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

/// When the picture was taken, by its EXIF, as Unix seconds (camera time read as local time).
pub fn taken(path: &Path) -> Option<i64> {
    crate::info::shot(path).taken
}

/// A picture's file that is new to the library, or not as it knows it.
struct Found {
    path: PathBuf,
    folder: String,
    size: u64,
    mtime: i64,
    arrived: i64,
}

/// What its contents say: read without the library's lock, as it can take a while.
struct Contents {
    file: Found,
    fingerprint: String,
    taken: Option<i64>,
    misnamed: bool,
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
#[cfg(test)]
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
/// is looked at again then, as Snaps itself may have moved a file meanwhile. A folder counts as
/// seen when all of it is written: a scan that is stopped goes on from there the next time.
pub fn scan_with(conn: &Connection, full: bool, force: &HashSet<PathBuf>) -> rusqlite::Result<ScanReport> {
    let mut report = ScanReport::default();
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
    // What is gone first, so that a picture moved from any folder to any other is found as moved.
    let gone: Vec<&String> = known_folders.keys().filter(|f| !seen.contains(*f)).collect();
    if !gone.is_empty() || looked.iter().any(|l| !l.gone.is_empty() || !l.back.is_empty()) {
        let tx = begin(conn)?;
        for f in gone {
            report.missing += tx.execute(
                "UPDATE pictures SET missing_since = ?2 WHERE folder = ?1 AND missing_since IS NULL",
                params![f, now()],
            )?;
            tx.execute("DELETE FROM folders WHERE path = ?1", [f])?;
        }
        for l in &looked {
            for p in l.gone.iter().filter(|p| !Path::new(p).exists()) {
                report.missing += tx.execute(
                    "UPDATE pictures SET missing_since = ?2 WHERE path = ?1 AND missing_since IS NULL",
                    params![p, now()],
                )?;
            }
            for p in l.back.iter().filter(|p| Path::new(p).exists()) {
                report.added += tx.execute(
                    "UPDATE pictures SET missing_since = NULL WHERE path = ?1 AND missing_since IS NOT NULL",
                    [p],
                )?;
            }
        }
        tx.commit()?;
    }
    // Then the new and changed ones, some at a time, and each folder after its last.
    let mut batch = Batch::default();
    let mut since = Instant::now();
    for l in looked {
        for file in l.found {
            debug_assert!(conn.is_autocommit(), "no lock on the library while a file is read");
            match fingerprint(&file.path, file.size) {
                Ok(fingerprint) => {
                    let taken = taken(&file.path);
                    let misnamed = folder::repaired_name(&file.path).is_some();
                    batch.read.push(Contents { file, fingerprint, taken, misnamed });
                }
                // It can't be read now: every scan tries again.
                Err(_) => {
                    batch.unsettled.insert(file.folder);
                }
            }
            if batch.read.len() >= BATCH_FILES || since.elapsed() > BATCH_TIME {
                batch.write(conn, &mut report)?;
                since = Instant::now();
            }
        }
        batch.whole.push((l.path, l.mtime));
    }
    batch.write(conn, &mut report)?;
    forget_long_gone(conn)?;
    Ok(report)
}

/// Compares a folder's pictures with what the library has there.
fn look(conn: &Connection, path: String, mtime: i64, files: Vec<PathBuf>) -> rusqlite::Result<Looked> {
    /// Its size, date, and whether it is missing.
    type Known = (i64, i64, bool);
    let mut st = conn.prepare_cached(
        "SELECT path, size, mtime, missing_since IS NOT NULL FROM pictures WHERE folder = ?1",
    )?;
    let mut known: HashMap<String, Known> = st
        .query_map([&path], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?
        .collect::<Result<_, _>>()?;
    let mut l = Looked { path, mtime, gone: vec![], back: vec![], found: vec![] };
    for p in files {
        let Some(ps) = text(&p) else { continue };
        let Ok(meta) = std::fs::metadata(&p) else { continue };
        let (size, mtime) = (meta.len(), mtime_of(&meta));
        match known.remove(ps) {
            Some((s, m, missing)) if s == size as i64 && m == mtime => {
                if missing {
                    l.back.push(ps.to_string());
                }
            }
            _ => l.found.push(Found {
                folder: l.path.clone(),
                size,
                mtime,
                arrived: super::arrived_of(&meta),
                path: p,
            }),
        }
    }
    l.gone = known.into_iter().filter(|(_, (_, _, missing))| !missing).map(|(p, _)| p).collect();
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
        let tx = begin(conn)?;
        for r in self.read.drain(..) {
            // Moved, or changed again, since it was read: the next scan has it.
            let as_it_was = std::fs::metadata(&r.file.path)
                .is_ok_and(|m| m.len() == r.file.size && mtime_of(&m) == r.file.mtime);
            if as_it_was {
                write_picture(&tx, r, report)?;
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
        tx.commit()
    }
}

/// The record of a picture that is missing.
struct Gone {
    id: i64,
    has_marks: bool,
    /// Its file may be where it was, though it isn't seen now.
    may_be_back: bool,
}

/// The missing picture that a file with this fingerprint most likely is: one whose file is gone for
/// good before one that may be back, one with marks before one without, then the latest gone.
fn gone_picture(conn: &Connection, fingerprint: &str) -> rusqlite::Result<Option<Gone>> {
    let mut st = conn.prepare_cached(&format!(
        "SELECT id, path, {} FROM pictures WHERE fingerprint = ?1 AND missing_since IS NOT NULL
         ORDER BY missing_since DESC, id DESC",
        marks::HAS_MARKS
    ))?;
    let all: Vec<(i64, String, bool)> =
        st.query_map([fingerprint], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
    if all.is_empty() {
        return Ok(None);
    }
    let roots = roots(conn)?;
    Ok(all
        .into_iter()
        .map(|(id, path, has_marks)| Gone {
            id,
            has_marks,
            may_be_back: may_be_back(Path::new(&path), &roots),
        })
        .min_by_key(|gone| (gone.may_be_back, !gone.has_marks)))
}

/// Whether the file of a missing picture may be where it was: it is there (its folder was taken out
/// of the library), or a disk is away: its library folder, or the last folder left on the way to
/// it, is empty, can't be read, or is a link that leads nowhere.
fn may_be_back(path: &Path, roots: &[PathBuf]) -> bool {
    if path.is_relative() {
        return false; // its path is another picture's now (`give_up_path`)
    }
    path.exists()
        || roots.iter().any(|root| path.starts_with(root) && is_away(root))
        || path.ancestors().skip(1).find(|dir| crate::fsx::name_taken(dir)).is_some_and(is_away)
}

fn write_picture(tx: &Connection, r: Contents, report: &mut ScanReport) -> rusqlite::Result<()> {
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
    let gone = if is_same_file { None } else { gone_picture(tx, &fingerprint)? };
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
                 fingerprint = ?7, missing_since = NULL WHERE id = ?1",
            )?
            .execute(params![id, path, file.folder, size, mtime, taken, fingerprint])?;
        }
        None => {
            tx.prepare_cached(
                "INSERT INTO pictures (path, folder, size, mtime, taken, fingerprint, added)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?
            .execute(params![
                path,
                file.folder,
                size,
                mtime,
                taken,
                fingerprint,
                file.arrived
            ])?;
            if let Some(original) = marks_from {
                marks::copy_marks(tx, original, tx.last_insert_rowid())?;
            }
            report.added += 1;
            if misnamed {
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
    let them = format!("FROM pictures WHERE missing_since < ?1 AND NOT {}", marks::HAS_MARKS);
    let before = now() - KEEP_MISSING_SECS;
    if conn.prepare(&format!("SELECT 1 {them} LIMIT 1"))?.exists([before])? {
        conn.execute(&format!("DELETE {them}"), [before])?;
    }
    Ok(())
}
