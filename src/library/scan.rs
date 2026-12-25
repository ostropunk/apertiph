//! The library's folders ("roots"), and scanning them: new pictures, changed ones, moved ones
//! (found again by their fingerprint) and missing ones (kept a while, in case they come back).

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use md5::{Digest, Md5};
use rusqlite::{Connection, OptionalExtension, params};

use super::{KEEP_MISSING_SECS, REWRITE_SECS, marks, mtime_of, now, text};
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
    Ok(())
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

struct NewFile {
    path: String,
    folder: String,
    size: u64,
    mtime: i64,
    arrived: i64,
}

/// Brings the library up to date with the folders. Only folders whose own date changed are
/// looked into (a file added, removed or renamed changes it), unless `full`.
#[cfg(test)]
pub fn scan(conn: &mut Connection, full: bool) -> rusqlite::Result<ScanReport> {
    scan_with(conn, full, &HashSet::new())
}

/// Like [`scan`], also looking into the folders in `force` (where a file may have changed
/// without the folder's date changing).
pub fn scan_with(
    conn: &mut Connection,
    full: bool,
    force: &HashSet<PathBuf>,
) -> rusqlite::Result<ScanReport> {
    let mut report = ScanReport::default();
    let roots = roots(conn)?;
    let known_folders: HashMap<String, i64> = {
        let mut st = conn.prepare("SELECT path, mtime FROM folders")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    let tx = conn.transaction()?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut new_files = vec![];
    for root in &roots {
        let mut stack = vec![root.clone()];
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
                let name = e.file_name();
                if name.to_string_lossy().starts_with('.') {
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
            if !changed {
                continue;
            }
            scan_folder(&tx, &dir_s, &files, &mut new_files, &mut report)?;
            tx.execute(
                "INSERT INTO folders (path, mtime) VALUES (?1, ?2)
                 ON CONFLICT(path) DO UPDATE SET mtime = excluded.mtime",
                params![dir_s, mtime],
            )?;
        }
    }
    // Folders that are gone.
    for f in known_folders.keys() {
        if !seen.contains(f) {
            let n = tx.execute(
                "UPDATE pictures SET missing_since = ?2 WHERE folder = ?1 AND missing_since IS NULL",
                params![f, now()],
            )?;
            report.missing += n;
            tx.execute("DELETE FROM folders WHERE path = ?1", [f])?;
        }
    }
    // New files last, so a picture moved from a folder scanned later is found as moved.
    for nf in new_files {
        let Ok(fp) = fingerprint(Path::new(&nf.path), nf.size) else { continue };
        let taken = taken(Path::new(&nf.path));
        let moved: Option<i64> = tx
            .query_row(
                "SELECT id FROM pictures WHERE fingerprint = ?1 AND missing_since IS NOT NULL LIMIT 1",
                [&fp],
                |r| r.get(0),
            )
            .optional()?;
        match moved {
            Some(id) => {
                tx.execute(
                    "UPDATE pictures SET path = ?2, folder = ?3, size = ?4, mtime = ?5, taken = ?6,
                     missing_since = NULL WHERE id = ?1",
                    params![id, nf.path, nf.folder, nf.size as i64, nf.mtime, taken],
                )?;
                report.moved += 1;
            }
            None => {
                tx.execute(
                    "INSERT INTO pictures (path, folder, size, mtime, taken, fingerprint, added)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![nf.path, nf.folder, nf.size as i64, nf.mtime, taken, fp, nf.arrived],
                )?;
                report.added += 1;
                if crate::folder::repaired_name(Path::new(&nf.path)).is_some() {
                    report.misnamed.push(PathBuf::from(&nf.path));
                }
            }
        }
    }
    // Gone for long, and nothing only the library knows would go with it. (Whether a picture was
    // deleted, or its disk is in a drawer, can't be told: a marked one is kept for as long as it
    // takes.)
    tx.execute(
        "DELETE FROM pictures WHERE missing_since < ?1 AND rating = 0 AND NOT favourite
         AND NOT EXISTS (SELECT 1 FROM picture_tags WHERE picture = id)
         AND NOT EXISTS (SELECT 1 FROM album_pictures WHERE picture = id)",
        [now() - KEEP_MISSING_SECS],
    )?;
    tx.commit()?;
    Ok(report)
}

fn scan_folder(
    tx: &rusqlite::Transaction,
    dir: &str,
    files: &[PathBuf],
    new_files: &mut Vec<NewFile>,
    report: &mut ScanReport,
) -> rusqlite::Result<()> {
    struct Known {
        size: i64,
        mtime: i64,
        fingerprint: String,
        missing_since: Option<i64>,
    }
    let known: HashMap<String, Known> = {
        let mut st = tx.prepare(
            "SELECT path, size, mtime, fingerprint, missing_since FROM pictures WHERE folder = ?1",
        )?;
        st.query_map([dir], |r| {
            let k =
                Known { size: r.get(1)?, mtime: r.get(2)?, fingerprint: r.get(3)?, missing_since: r.get(4)? };
            Ok((r.get(0)?, k))
        })?
        .collect::<Result<_, _>>()?
    };
    let mut here = HashSet::new();
    for p in files {
        let Some(ps) = text(p) else { continue };
        let Ok(meta) = std::fs::metadata(p) else { continue };
        let (size, mtime) = (meta.len(), mtime_of(&meta));
        here.insert(ps.to_string());
        let new_file = || NewFile {
            path: ps.to_string(),
            folder: dir.to_string(),
            size,
            mtime,
            arrived: super::arrived_of(&meta),
        };
        match known.get(ps) {
            Some(k) if k.size == size as i64 && k.mtime == mtime => {
                if k.missing_since.is_some() {
                    // Back where it was: the same record, shown again.
                    tx.execute("UPDATE pictures SET missing_since = NULL WHERE path = ?1", [ps])?;
                    report.added += 1;
                }
            }
            Some(k) => {
                let fp = fingerprint(p, size).unwrap_or_default();
                let long_gone = k.missing_since.is_some_and(|t| t < now() - REWRITE_SECS);
                if long_gone && fp != k.fingerprint {
                    // Another picture with the name of one that is gone: not its marks.
                    marks::give_up_path(tx, ps)?;
                    new_files.push(new_file());
                    continue;
                }
                // Changed in place: same picture, new content.
                tx.execute(
                    "UPDATE pictures SET size = ?2, mtime = ?3, taken = ?4, fingerprint = ?5, missing_since = NULL
                     WHERE path = ?1",
                    params![ps, size as i64, mtime, taken(p), fp],
                )?;
                report.updated += 1;
            }
            None => new_files.push(new_file()),
        }
    }
    for (path, k) in &known {
        if k.missing_since.is_none() && !here.contains(path) {
            tx.execute("UPDATE pictures SET missing_since = ?2 WHERE path = ?1", params![path, now()])?;
            report.missing += 1;
        }
    }
    Ok(())
}
