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
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.execute_batch(SCHEMA)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < 2 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V2} PRAGMA user_version = 2; COMMIT;"))?;
    }
    if version < 3 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V3} PRAGMA user_version = 3; COMMIT;"))?;
    }
    Ok(conn)
}

/// Where the library lives: `~/.local/share/snaps/library.db`.
pub fn default_path() -> PathBuf {
    gtk::glib::user_data_dir().join("snaps").join("library.db")
}

fn text(p: &Path) -> Option<&str> {
    p.to_str()
}

/// Version 3: the folder an album copies pictures from outside the library into.
const SCHEMA_V3: &str = "ALTER TABLE albums ADD COLUMN folder TEXT;";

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
                    "INSERT INTO pictures (path, folder, size, mtime, taken, fingerprint, added)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![nf.path, nf.folder, nf.size as i64, nf.mtime, taken, fp, now()],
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
    pub rating: u8,
    pub favourite: bool,
}

/// What the grid shows.
#[derive(Clone, Debug, PartialEq)]
pub enum View {
    All,
    /// The pictures directly in this folder.
    Folder(PathBuf),
    Album(i64),
    Tag(i64),
    Favourites,
    /// Rated at least this.
    Rated(u8),
    /// First seen in the last 30 days.
    Recent,
    Year(i32),
    Month(i32, u32),
}

pub const RECENT_SECS: i64 = 30 * 24 * 3600;

const DATE: &str = "COALESCE(p.taken, p.mtime)";

/// The pictures of a view: newest first, an album in its own order.
pub fn pictures_in(conn: &Connection, view: &View) -> rusqlite::Result<Vec<Picture>> {
    use rusqlite::types::Value as V;
    let (join, filter, arg, order): (&str, String, V, &str) = match view {
        View::All => ("", "1".into(), V::Null, ""),
        View::Folder(f) => ("", "p.folder = ?1".into(), V::Text(f.to_string_lossy().into_owned()), ""),
        View::Album(id) => (
            "JOIN album_pictures ap ON ap.picture = p.id",
            "ap.album = ?1".into(),
            V::Integer(*id),
            "ap.position,",
        ),
        View::Tag(id) => {
            ("JOIN picture_tags pt ON pt.picture = p.id", "pt.tag = ?1".into(), V::Integer(*id), "")
        }
        View::Favourites => ("", "p.favourite = 1".into(), V::Null, ""),
        View::Rated(min) => ("", "p.rating >= ?1".into(), V::Integer(*min as i64), "p.rating DESC,"),
        View::Recent => ("", "p.added >= ?1".into(), V::Integer(now() - RECENT_SECS), ""),
        View::Year(y) => (
            "",
            format!("strftime('%Y', {DATE}, 'unixepoch', 'localtime') = ?1"),
            V::Text(format!("{y:04}")),
            "",
        ),
        View::Month(y, m) => (
            "",
            format!("strftime('%Y-%m', {DATE}, 'unixepoch', 'localtime') = ?1"),
            V::Text(format!("{y:04}-{m:02}")),
            "",
        ),
    };
    let uses_arg = filter.contains("?1");
    let sql = format!(
        "SELECT p.path, {DATE} AS d, p.rating, p.favourite FROM pictures p {join}
         WHERE p.missing_since IS NULL AND {filter} ORDER BY {order} d DESC, p.path"
    );
    let mut st = conn.prepare(&sql)?;
    let map = |r: &rusqlite::Row| {
        Ok(Picture {
            path: PathBuf::from(r.get::<_, String>(0)?),
            date: r.get(1)?,
            rating: r.get::<_, i64>(2)? as u8,
            favourite: r.get(3)?,
        })
    };
    let rows = if uses_arg { st.query_map([arg], map)? } else { st.query_map([], map)? };
    rows.collect()
}

/// Pictures in one folder (not its sub-folders), or in the whole library with None; newest first.
#[cfg(test)]
pub fn pictures(conn: &Connection, folder: Option<&Path>) -> rusqlite::Result<Vec<Picture>> {
    pictures_in(conn, &folder.map_or(View::All, |f| View::Folder(f.to_path_buf())))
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

// --- organising ----------------------------------------------------------------------------
//
// All of these take paths; pictures the library doesn't hold (outside its folders) are skipped.

fn ids(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<Vec<i64>> {
    let mut st = conn.prepare_cached("SELECT id FROM pictures WHERE path = ?1")?;
    let mut out = vec![];
    for p in paths {
        if let Some(id) = st.query_row([p.to_string_lossy()], |r| r.get(0)).optional()? {
            out.push(id);
        }
    }
    Ok(out)
}

pub fn set_rating(conn: &Connection, paths: &[PathBuf], rating: u8) -> rusqlite::Result<usize> {
    let ids = ids(conn, paths)?;
    for id in &ids {
        conn.execute("UPDATE pictures SET rating = ?2 WHERE id = ?1", params![id, rating.min(5)])?;
    }
    Ok(ids.len())
}

pub fn set_favourite(conn: &Connection, paths: &[PathBuf], on: bool) -> rusqlite::Result<usize> {
    let ids = ids(conn, paths)?;
    for id in &ids {
        conn.execute("UPDATE pictures SET favourite = ?2 WHERE id = ?1", params![id, on])?;
    }
    Ok(ids.len())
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
    let ids = ids(conn, paths)?;
    for id in &ids {
        conn.execute("INSERT OR IGNORE INTO picture_tags (picture, tag) VALUES (?1, ?2)", params![id, tag])?;
    }
    Ok(ids.len())
}

pub fn remove_tag(conn: &Connection, paths: &[PathBuf], name: &str) -> rusqlite::Result<usize> {
    let ids = ids(conn, paths)?;
    for id in &ids {
        conn.execute(
            "DELETE FROM picture_tags WHERE picture = ?1 AND tag = (SELECT id FROM tags WHERE name = ?2)",
            params![id, name],
        )?;
    }
    // A tag no picture carries any more is gone.
    conn.execute("DELETE FROM tags WHERE id NOT IN (SELECT tag FROM picture_tags)", [])?;
    Ok(ids.len())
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
    let ids = ids(conn, paths)?;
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
    Ok(roots(conn)?.iter().any(|r| path.starts_with(r)))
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
pub fn add_to_album(conn: &Connection, album: i64, paths: &[PathBuf]) -> rusqlite::Result<usize> {
    let ids = ids(conn, paths)?;
    let mut added = 0;
    for id in &ids {
        added += conn.execute(
            "INSERT OR IGNORE INTO album_pictures (album, picture, position)
             VALUES (?1, ?2, (SELECT COALESCE(MAX(position), 0) + 1 FROM album_pictures WHERE album = ?1))",
            params![album, id],
        )?;
    }
    Ok(added)
}

pub fn remove_from_album(conn: &Connection, album: i64, paths: &[PathBuf]) -> rusqlite::Result<usize> {
    let ids = ids(conn, paths)?;
    let mut n = 0;
    for id in &ids {
        n +=
            conn.execute("DELETE FROM album_pictures WHERE album = ?1 AND picture = ?2", params![album, id])?;
    }
    Ok(n)
}

/// What only the library knows about one picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    pub rating: u8,
    pub favourite: bool,
    pub tags: Vec<String>,
    pub albums: Vec<String>,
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

/// Snaps moved or renamed a picture: the record follows it (with its marks).
pub fn moved(conn: &Connection, from: &Path, to: &Path) -> rusqlite::Result<()> {
    let folder = to.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    conn.execute(
        "UPDATE pictures SET path = ?2, folder = ?3 WHERE path = ?1",
        params![from.to_string_lossy(), to.to_string_lossy(), folder],
    )?;
    Ok(())
}

/// Snaps put pictures in the trash: missing from now (their marks kept a while, in case they
/// come back from the trash).
pub fn mark_missing(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<()> {
    for id in ids(conn, paths)? {
        conn.execute("UPDATE pictures SET missing_since = ?2 WHERE id = ?1", params![id, now()])?;
    }
    Ok(())
}

/// Years, newest first, each with its months (1–12, newest first) and how many pictures each holds.
/// A year and its months (1–12), each with how many pictures it holds.
pub type Year = (i32, Vec<(u32, usize)>);

pub fn dates(conn: &Connection) -> rusqlite::Result<Vec<Year>> {
    let mut st = conn.prepare(&format!(
        "SELECT CAST(strftime('%Y', d, 'unixepoch', 'localtime') AS INTEGER) AS y,
                CAST(strftime('%m', d, 'unixepoch', 'localtime') AS INTEGER) AS m, COUNT(*)
         FROM (SELECT {DATE} AS d FROM pictures p WHERE p.missing_since IS NULL)
         GROUP BY y, m ORDER BY y DESC, m DESC"
    ))?;
    let mut out: Vec<Year> = vec![];
    for row in
        st.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, u32>(1)?, r.get::<_, i64>(2)? as usize)))?
    {
        let (y, m, n) = row?;
        match out.last_mut() {
            Some((year, months)) if *year == y => months.push((m, n)),
            _ => out.push((y, vec![(m, n)])),
        }
    }
    Ok(out)
}

/// How many pictures each of the fixed views holds: favourites, recently added, and rated at
/// least 1–5 (index 0 = at least 1).
pub fn view_counts(conn: &Connection) -> rusqlite::Result<(usize, usize, [usize; 5])> {
    let one = |sql: &str, arg: i64| -> rusqlite::Result<usize> {
        conn.query_row(sql, [arg], |r| r.get::<_, i64>(0)).map(|n| n as usize)
    };
    let fav = one("SELECT COUNT(*) FROM pictures WHERE missing_since IS NULL AND favourite = ?1", 1)?;
    let recent = one(
        "SELECT COUNT(*) FROM pictures WHERE missing_since IS NULL AND added >= ?1",
        now() - RECENT_SECS,
    )?;
    let mut rated = [0; 5];
    for (i, r) in rated.iter_mut().enumerate() {
        *r = one("SELECT COUNT(*) FROM pictures WHERE missing_since IS NULL AND rating >= ?1", i as i64 + 1)?;
    }
    Ok((fav, recent, rated))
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

    fn three(name: &str) -> (TempDir, Connection, Vec<PathBuf>) {
        let (d, mut conn, root) = setup(name);
        let paths: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| root.join(format!("{n}.png"))).collect();
        for (i, p) in paths.iter().enumerate() {
            picture(p, i as u8);
        }
        scan(&mut conn, false).unwrap();
        (d, conn, paths)
    }

    fn view_names(conn: &Connection, v: &View) -> Vec<String> {
        pictures_in(conn, v)
            .unwrap()
            .iter()
            .map(|p| p.path.file_stem().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn an_old_library_is_brought_up_to_date() {
        let d = TempDir::new("lib-migrate");
        let db = d.path().join("old.db");
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch(SCHEMA).unwrap();
            c.execute_batch("PRAGMA user_version = 1;").unwrap();
            c.execute("INSERT INTO pictures (path, folder, size, mtime, fingerprint) VALUES ('/x/a.png', '/x', 1, 42, 'f')", [])
                .unwrap();
        }
        let c = open(&db).unwrap();
        let (added, rating): (i64, i64) =
            c.query_row("SELECT added, rating FROM pictures", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((added, rating), (42, 0));
        let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, 3);
        let folder: Option<String> =
            c.query_row("SELECT folder FROM albums", [], |r| r.get(0)).optional().unwrap();
        assert_eq!(folder, None); // the column is there
        drop(c);
        open(&db).unwrap(); // opening again changes nothing
    }

    #[test]
    fn ratings_and_favourites() {
        let (_d, conn, p) = three("lib-rate");
        set_rating(&conn, &p[..2], 4).unwrap();
        set_rating(&conn, &p[1..2], 9).unwrap(); // at most 5
        set_favourite(&conn, &p[2..], true).unwrap();
        assert_eq!(view_names(&conn, &View::Rated(4)), ["b", "a"]); // best first
        assert_eq!(view_names(&conn, &View::Favourites), ["c"]);
        let (fav, recent, rated) = view_counts(&conn).unwrap();
        assert_eq!((fav, recent, rated), (1, 3, [2, 2, 2, 2, 1]));
        let pics = pictures_in(&conn, &View::All).unwrap();
        assert!(pics.iter().any(|x| x.rating == 5 && !x.favourite));
        // Not in the library: skipped.
        assert_eq!(set_rating(&conn, &[PathBuf::from("/nowhere.png")], 3).unwrap(), 0);
    }

    #[test]
    fn tags_come_and_go() {
        let (_d, conn, p) = three("lib-tags");
        add_tag(&conn, &p, "  Summer   holiday ").unwrap();
        add_tag(&conn, &p[..1], "summer HOLIDAY").unwrap(); // the same tag, case aside
        add_tag(&conn, &p[..1], "Cat").unwrap();
        let t = tags(&conn).unwrap();
        assert_eq!(
            t.iter().map(|t| (t.name.as_str(), t.count)).collect::<Vec<_>>(),
            [("Cat", 1), ("Summer holiday", 3)]
        );
        assert_eq!(view_names(&conn, &View::Tag(t[0].id)), ["a"]);
        assert_eq!(
            tags_of(&conn, &p[..2]).unwrap(),
            [("Cat".to_string(), 1), ("Summer holiday".to_string(), 2)]
        );
        remove_tag(&conn, &p[..1], "Cat").unwrap();
        assert_eq!(tags(&conn).unwrap().len(), 1); // nobody carries "Cat": gone
        assert!(add_tag(&conn, &p, "   ").unwrap() == 0);
    }

    #[test]
    fn albums_keep_their_order() {
        let (_d, conn, p) = three("lib-albums");
        let id = create_album(&conn, "Best of").unwrap().unwrap();
        assert_eq!(create_album(&conn, "best OF").unwrap(), None); // the name is taken
        add_to_album(&conn, id, &[p[2].clone(), p[0].clone()]).unwrap();
        assert_eq!(add_to_album(&conn, id, &[p[0].clone(), p[1].clone()]).unwrap(), 1);
        assert_eq!(view_names(&conn, &View::Album(id)), ["c", "a", "b"]);
        remove_from_album(&conn, id, &p[..1]).unwrap();
        assert_eq!(view_names(&conn, &View::Album(id)), ["c", "b"]);
        assert_eq!(albums(&conn).unwrap()[0].count, 2);
        let other = create_album(&conn, "Other").unwrap().unwrap();
        assert!(!rename_album(&conn, other, "best of").unwrap());
        assert!(rename_album(&conn, other, "Later").unwrap());
        assert_eq!(marks(&conn, &p[2]).unwrap().unwrap().albums, ["Best of"]);
        delete_album(&conn, id).unwrap();
        assert_eq!(albums(&conn).unwrap().len(), 1);
        assert_eq!(pictures_in(&conn, &View::All).unwrap().len(), 3); // the pictures stay
    }

    #[test]
    fn marks_follow_a_move_and_survive_the_trash() {
        let (_d, mut conn, p) = three("lib-marks");
        add_tag(&conn, &p[..1], "Cat").unwrap();
        set_rating(&conn, &p[..1], 3).unwrap();
        let to = p[0].with_file_name("renamed.png");
        std::fs::rename(&p[0], &to).unwrap();
        moved(&conn, &p[0], &to).unwrap();
        let m = marks(&conn, &to).unwrap().unwrap();
        assert_eq!((m.rating, m.tags), (3, vec!["Cat".to_string()]));
        assert!(!scan(&mut conn, true).unwrap().changed()); // the scan agrees

        // Into the trash and back.
        let held = std::fs::read(&to).unwrap();
        std::fs::remove_file(&to).unwrap();
        mark_missing(&conn, std::slice::from_ref(&to)).unwrap();
        assert_eq!(pictures_in(&conn, &View::All).unwrap().len(), 2);
        std::fs::write(&to, held).unwrap();
        scan(&mut conn, true).unwrap();
        assert_eq!(marks(&conn, &to).unwrap().unwrap().tags, ["Cat"]);
    }

    #[test]
    fn dates_by_year_and_month() {
        let (_d, conn, p) = three("lib-dates");
        let at = |y, m| gtk::glib::DateTime::from_local(y, m, 15, 12, 0, 0.0).unwrap().to_unix();
        conn.execute(
            "UPDATE pictures SET taken = ?2 WHERE path = ?1",
            params![p[0].to_string_lossy(), at(2023, 7)],
        )
        .unwrap();
        conn.execute(
            "UPDATE pictures SET taken = ?2 WHERE path = ?1",
            params![p[1].to_string_lossy(), at(2023, 2)],
        )
        .unwrap();
        conn.execute(
            "UPDATE pictures SET taken = ?2 WHERE path = ?1",
            params![p[2].to_string_lossy(), at(2021, 7)],
        )
        .unwrap();
        assert_eq!(dates(&conn).unwrap(), [(2023, vec![(7, 1), (2, 1)]), (2021, vec![(7, 1)])]);
        assert_eq!(view_names(&conn, &View::Year(2023)), ["a", "b"]);
        assert_eq!(view_names(&conn, &View::Month(2021, 7)), ["c"]);
    }
}
