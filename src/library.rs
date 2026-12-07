//! The library: which folders Snaps keeps track of, and what it knows about the pictures in them.
//!
//! One SQLite file. Everything in it except what only the library knows (from milestone 3: tags,
//! ratings, gathered albums) can be rebuilt from the folders, so a scan is always safe to run.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use md5::{Digest, Md5};
use rusqlite::{Connection, OptionalExtension, params};

use crate::folder;

/// How long a picture that disappeared is remembered, in case it comes back from a move.
pub const KEEP_MISSING_SECS: i64 = 30 * 24 * 3600;

const SCHEMA: &str = "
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
    PRAGMA user_version = 1;
";

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn mtime_of(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Opens (and if needed creates) the library file.
pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
    conn.execute_batch(SCHEMA)?;
    Ok(conn)
}

/// Where the library lives: `~/.local/share/snaps/library.db`.
pub fn default_path() -> PathBuf {
    gtk::glib::user_data_dir().join("snaps").join("library.db")
}

fn text(p: &Path) -> Option<&str> {
    p.to_str()
}

// --- roots ---------------------------------------------------------------------------------

pub fn roots(conn: &Connection) -> rusqlite::Result<Vec<PathBuf>> {
    let mut st = conn.prepare("SELECT path FROM roots ORDER BY path")?;
    let rows = st.query_map([], |r| r.get::<_, String>(0))?;
    rows.map(|r| r.map(PathBuf::from)).collect()
}

pub fn add_root(conn: &Connection, path: &Path) -> rusqlite::Result<()> {
    if let Some(p) = text(path) {
        conn.execute("INSERT OR IGNORE INTO roots (path) VALUES (?1)", [p])?;
    }
    Ok(())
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
    let file = File::open(path).ok()?;
    let ex = exif::Reader::new().read_from_container(&mut std::io::BufReader::new(file)).ok()?;
    let f = ex
        .get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)
        .or_else(|| ex.get_field(exif::Tag::DateTime, exif::In::PRIMARY))?;
    let exif::Value::Ascii(parts) = &f.value else { return None };
    let d = exif::DateTime::from_ascii(parts.first()?).ok()?;
    let t = gtk::glib::DateTime::from_local(
        d.year as i32,
        d.month as i32,
        d.day as i32,
        d.hour as i32,
        d.minute as i32,
        d.second as f64,
    )
    .ok()?;
    Some(t.to_unix())
}

struct NewFile {
    path: String,
    folder: String,
    size: u64,
    mtime: i64,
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
            if !seen.insert(dir_s.clone()) {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&dir) else { continue };
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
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
                } else if changed && folder::is_picture(&p) && (ft.is_file() || p.is_file()) {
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
                    "INSERT INTO pictures (path, folder, size, mtime, taken, fingerprint)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![nf.path, nf.folder, nf.size as i64, nf.mtime, taken, fp],
                )?;
                report.added += 1;
            }
        }
    }
    tx.execute("DELETE FROM pictures WHERE missing_since < ?1", [now() - KEEP_MISSING_SECS])?;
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
    let known: HashMap<String, (i64, i64, bool)> = {
        let mut st = tx
            .prepare("SELECT path, size, mtime, missing_since IS NOT NULL FROM pictures WHERE folder = ?1")?;
        st.query_map([dir], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?
            .collect::<Result<_, _>>()?
    };
    let mut here = HashSet::new();
    for p in files {
        let Some(ps) = text(p) else { continue };
        let Ok(meta) = std::fs::metadata(p) else { continue };
        let (size, mtime) = (meta.len(), mtime_of(&meta));
        here.insert(ps.to_string());
        match known.get(ps) {
            Some(&(s, m, missing)) if s == size as i64 && m == mtime => {
                if missing {
                    // Back where it was: the same record, shown again.
                    tx.execute("UPDATE pictures SET missing_since = NULL WHERE path = ?1", [ps])?;
                    report.added += 1;
                }
            }
            Some(_) => {
                // Changed in place: same picture, new content.
                let fp = fingerprint(p, size).unwrap_or_default();
                tx.execute(
                    "UPDATE pictures SET size = ?2, mtime = ?3, taken = ?4, fingerprint = ?5, missing_since = NULL
                     WHERE path = ?1",
                    params![ps, size as i64, mtime, taken(p), fp],
                )?;
                report.updated += 1;
            }
            None => new_files.push(NewFile { path: ps.to_string(), folder: dir.to_string(), size, mtime }),
        }
    }
    for (path, &(_, _, missing)) in &known {
        if !missing && !here.contains(path) {
            tx.execute("UPDATE pictures SET missing_since = ?2 WHERE path = ?1", params![path, now()])?;
            report.missing += 1;
        }
    }
    Ok(())
}

// --- reading -------------------------------------------------------------------------------

/// One picture as the grid shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub path: PathBuf,
    /// Date taken, else file date (Unix seconds).
    pub date: i64,
}

/// Pictures in one folder (not its sub-folders), or in the whole library with None; newest first.
pub fn pictures(conn: &Connection, folder: Option<&Path>) -> rusqlite::Result<Vec<Picture>> {
    let sql = "SELECT path, COALESCE(taken, mtime) AS d FROM pictures
               WHERE missing_since IS NULL AND (?1 IS NULL OR folder = ?1)
               ORDER BY d DESC, path";
    let mut st = conn.prepare(sql)?;
    let f = folder.and_then(text);
    let rows =
        st.query_map([f], |r| Ok(Picture { path: PathBuf::from(r.get::<_, String>(0)?), date: r.get(1)? }))?;
    rows.collect()
}

/// A folder in the sidebar's tree.
#[derive(Clone, Debug, PartialEq)]
pub struct FolderNode {
    pub path: PathBuf,
    /// Pictures directly in it.
    pub count: usize,
    pub children: Vec<FolderNode>,
}

impl FolderNode {
    pub fn total(&self) -> usize {
        self.count + self.children.iter().map(FolderNode::total).sum::<usize>()
    }
}

/// Each root with the folders under it that hold pictures (directly or further down).
pub fn folder_tree(conn: &Connection) -> rusqlite::Result<Vec<FolderNode>> {
    let counts: HashMap<PathBuf, usize> = {
        let mut st = conn
            .prepare("SELECT folder, COUNT(*) FROM pictures WHERE missing_since IS NULL GROUP BY folder")?;
        st.query_map([], |r| Ok((PathBuf::from(r.get::<_, String>(0)?), r.get::<_, i64>(1)? as usize)))?
            .collect::<Result<_, _>>()?
    };
    Ok(roots(conn)?.into_iter().map(|root| build(&root, &counts)).collect())
}

fn build(dir: &Path, counts: &HashMap<PathBuf, usize>) -> FolderNode {
    // Direct sub-folders that lead to pictures.
    let mut subs: Vec<PathBuf> = counts
        .keys()
        .filter(|f| f.starts_with(dir) && *f != dir)
        .filter_map(|f| f.strip_prefix(dir).ok()?.components().next().map(|c| dir.join(c)))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    subs.sort_by(|a, b| {
        let n = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        folder::natural_cmp(&n(a), &n(b))
    });
    FolderNode {
        path: dir.to_path_buf(),
        count: counts.get(dir).copied().unwrap_or(0),
        children: subs.iter().map(|s| build(s, counts)).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use image::{ImageFormat, Rgba, RgbaImage};

    fn picture(path: &Path, seed: u8) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        RgbaImage::from_fn(8, 8, |x, y| Rgba([seed, x as u8, y as u8, 255]))
            .save_with_format(path, ImageFormat::Png)
            .unwrap();
    }

    fn setup(name: &str) -> (TempDir, Connection, PathBuf) {
        let d = TempDir::new(name);
        let conn = open(&d.path().join("lib/library.db")).unwrap();
        let root = d.path().join("Pictures");
        std::fs::create_dir_all(&root).unwrap();
        add_root(&conn, &root).unwrap();
        (d, conn, root)
    }

    fn names(conn: &Connection, folder: Option<&Path>) -> Vec<String> {
        let mut v: Vec<String> = pictures(conn, folder)
            .unwrap()
            .iter()
            .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn scan_finds_pictures_in_sub_folders() {
        let (_d, mut conn, root) = setup("lib-scan");
        picture(&root.join("a.png"), 1);
        picture(&root.join("2024/b.png"), 2);
        picture(&root.join("2024/summer/c.png"), 3);
        picture(&root.join(".hidden/d.png"), 4);
        std::fs::write(root.join("notes.txt"), "x").unwrap();
        let r = scan(&mut conn, false).unwrap();
        assert_eq!(r.added, 3);
        assert_eq!(names(&conn, None), ["a.png", "b.png", "c.png"]);
        assert_eq!(names(&conn, Some(&root.join("2024"))), ["b.png"]);
        // Nothing changed: nothing to do.
        assert!(!scan(&mut conn, false).unwrap().changed());
    }

    #[test]
    fn tree_of_folders() {
        let (_d, mut conn, root) = setup("lib-tree");
        picture(&root.join("2024/summer/c.png"), 3);
        picture(&root.join("2024/b.png"), 2);
        picture(&root.join("2023/x/y/e.png"), 5);
        std::fs::create_dir_all(root.join("empty")).unwrap();
        scan(&mut conn, false).unwrap();
        let tree = folder_tree(&conn).unwrap();
        assert_eq!(tree.len(), 1);
        let t = &tree[0];
        assert_eq!(t.total(), 3);
        let kids: Vec<_> = t.children.iter().map(|c| c.path.file_name().unwrap().to_owned()).collect();
        assert_eq!(kids, ["2023", "2024"]);
        assert_eq!(t.children[1].count, 1);
        assert_eq!(t.children[1].children[0].count, 1);
        assert_eq!(t.children[0].children[0].children[0].count, 1); // 2023/x/y
    }

    #[test]
    fn removed_then_moved_keeps_the_record() {
        let (_d, mut conn, root) = setup("lib-move");
        picture(&root.join("a/one.png"), 1);
        picture(&root.join("a/two.png"), 2);
        scan(&mut conn, false).unwrap();
        let id: i64 =
            conn.query_row("SELECT id FROM pictures WHERE path LIKE '%one.png'", [], |r| r.get(0)).unwrap();

        // Moved to another folder and renamed.
        std::fs::create_dir_all(root.join("b")).unwrap();
        std::fs::rename(root.join("a/one.png"), root.join("b/first.png")).unwrap();
        let r = scan(&mut conn, true).unwrap();
        assert_eq!((r.moved, r.added), (1, 0));
        let (id2, missing): (i64, Option<i64>) = conn
            .query_row("SELECT id, missing_since FROM pictures WHERE path LIKE '%first.png'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(id2, id);
        assert_eq!(missing, None);

        // Deleted: remembered as missing, not shown.
        std::fs::remove_file(root.join("a/two.png")).unwrap();
        let r = scan(&mut conn, true).unwrap();
        assert_eq!(r.missing, 1);
        assert_eq!(names(&conn, None), ["first.png"]);
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM pictures", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2);

        // Back again: the same record.
        let id: i64 =
            conn.query_row("SELECT id FROM pictures WHERE path LIKE '%two.png'", [], |r| r.get(0)).unwrap();
        picture(&root.join("a/two.png"), 2);
        let r = scan(&mut conn, true).unwrap();
        assert_eq!(r.added, 1);
        let id2: i64 =
            conn.query_row("SELECT id FROM pictures WHERE path LIKE '%two.png'", [], |r| r.get(0)).unwrap();
        assert_eq!(id, id2);
        assert_eq!(names(&conn, None), ["first.png", "two.png"]);
    }

    #[test]
    fn missing_for_long_is_dropped() {
        let (_d, mut conn, root) = setup("lib-purge");
        picture(&root.join("a.png"), 1);
        scan(&mut conn, false).unwrap();
        conn.execute("UPDATE pictures SET missing_since = ?1", [now() - KEEP_MISSING_SECS - 10]).unwrap();
        scan(&mut conn, false).unwrap();
        let count = |c: &Connection| {
            c.query_row("SELECT COUNT(*) FROM pictures", [], |r| r.get::<_, i64>(0)).unwrap()
        };
        assert_eq!(count(&conn), 0);
        // A full scan finds the file again, as new.
        assert_eq!(scan(&mut conn, true).unwrap().added, 1);
        assert_eq!(count(&conn), 1);
    }

    #[test]
    fn changed_in_place_is_updated() {
        let (_d, mut conn, root) = setup("lib-update");
        picture(&root.join("a.png"), 1);
        scan(&mut conn, false).unwrap();
        // A bigger picture under the same name.
        RgbaImage::from_pixel(64, 64, Rgba([9, 9, 9, 255])).save(root.join("a.png")).unwrap();
        let r = scan(&mut conn, true).unwrap();
        assert_eq!(r.updated, 1);
    }

    #[test]
    fn remove_root_forgets_its_pictures() {
        let (d, mut conn, root) = setup("lib-remove");
        picture(&root.join("a.png"), 1);
        let other = d.path().join("Other");
        picture(&other.join("b.png"), 2);
        add_root(&conn, &other).unwrap();
        scan(&mut conn, false).unwrap();
        assert_eq!(names(&conn, None), ["a.png", "b.png"]);
        remove_root(&conn, &other).unwrap();
        assert_eq!(names(&conn, None), ["a.png"]);
        assert_eq!(roots(&conn).unwrap(), std::slice::from_ref(&root));
        // A nested root keeps pictures that its parent root still holds.
        add_root(&conn, &root.join("sub")).unwrap();
        picture(&root.join("sub/c.png"), 3);
        scan(&mut conn, false).unwrap();
        remove_root(&conn, &root.join("sub")).unwrap();
        assert_eq!(names(&conn, None), ["a.png", "c.png"]);
    }

    #[test]
    fn fingerprints() {
        let d = TempDir::new("lib-fp");
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        std::fs::write(&a, vec![7u8; 200_000]).unwrap();
        std::fs::write(&b, vec![7u8; 200_000]).unwrap();
        assert_eq!(fingerprint(&a, 200_000).unwrap(), fingerprint(&b, 200_000).unwrap());
        let mut v = vec![7u8; 200_000];
        v[199_999] = 8; // differs only at the end
        std::fs::write(&b, v).unwrap();
        assert_ne!(fingerprint(&a, 200_000).unwrap(), fingerprint(&b, 200_000).unwrap());
        std::fs::write(&b, b"tiny").unwrap();
        assert_eq!(fingerprint(&b, 4).unwrap().len(), 32);
    }

    /// Timing, not run by default: `cargo test --release rescan_speed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn rescan_speed() {
        let (_d, mut conn, root) = setup("lib-speed");
        picture(&root.join("seed.png"), 1);
        let seed = std::fs::read(root.join("seed.png")).unwrap();
        for f in 0..400 {
            let dir = root.join(format!("{}/{f}", f / 20));
            std::fs::create_dir_all(&dir).unwrap();
            for i in 0..50 {
                let mut bytes = seed.clone();
                bytes.extend_from_slice(format!("{f}-{i}").as_bytes()); // unique fingerprints
                std::fs::write(dir.join(format!("{i}.png")), bytes).unwrap();
            }
        }
        let t = std::time::Instant::now();
        let r = scan(&mut conn, false).unwrap();
        println!("first scan of {} pictures: {} ms", r.added, t.elapsed().as_millis());
        let t = std::time::Instant::now();
        assert!(!scan(&mut conn, false).unwrap().changed());
        println!("rescan, nothing changed: {} ms", t.elapsed().as_millis());
    }
}
