//! What the grid and the sidebar show: the pictures of a view, the folder tree, the dates and
//! how many pictures each fixed view holds.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::{now, roots};
use crate::folder;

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
