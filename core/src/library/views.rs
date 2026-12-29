//! What the grid and the sidebar show: the pictures of a view, the folder tree, the dates and
//! how many pictures each fixed view holds.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::albums::with_those_in_it;
use super::marks::{is_shown, is_shown_in};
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
    /// It lies outside the library's folders.
    pub outside: bool,
    /// Its file isn't where it was (only an album shows it then).
    pub missing: bool,
    /// It has quick edits.
    pub edited: bool,
}

/// What the grid shows.
#[derive(Clone, Debug, PartialEq)]
pub enum View {
    All,
    /// The pictures directly in this library folder.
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

/// What the grid's pictures are sorted by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    /// Date taken, else file date: newest first.
    Taken,
    /// File name, A to Z (natural: 2 before 10).
    Name,
    /// Highest rating first, newest first within a rating.
    Rating,
    /// When the library first saw it: newest first.
    Added,
}

impl SortBy {
    pub const ALL: [SortBy; 4] = [SortBy::Taken, SortBy::Name, SortBy::Rating, SortBy::Added];

    /// Its name in the settings file and in the menu's action.
    pub fn key(self) -> &'static str {
        match self {
            SortBy::Taken => "taken",
            SortBy::Name => "name",
            SortBy::Rating => "rating",
            SortBy::Added => "added",
        }
    }

    pub fn from_key(key: &str) -> Option<SortBy> {
        SortBy::ALL.into_iter().find(|s| s.key() == key)
    }

    /// Its name in the menu.
    pub fn label(self) -> String {
        match self {
            SortBy::Taken => t!("sort.taken"),
            SortBy::Name => t!("sort.name"),
            SortBy::Rating => t!("sort.rating"),
            SortBy::Added => t!("sort.added"),
        }
    }
}

/// How the grid is sorted: by what, and whether the whole order is turned round (oldest first,
/// Z to A, lowest rating first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub by: SortBy,
    pub reverse: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Sort { by: SortBy::Taken, reverse: false }
    }
}

/// The pictures of a view, sorted.
pub fn pictures_in(conn: &Connection, view: &View, sort: Sort) -> rusqlite::Result<Vec<Picture>> {
    first_pictures_in(conn, view, sort, None)
}

/// The first `limit` pictures of a view, sorted (all of them with None).
pub fn first_pictures_in(
    conn: &Connection,
    view: &View,
    sort: Sort,
    limit: Option<usize>,
) -> rusqlite::Result<Vec<Picture>> {
    use rusqlite::types::Value as V;
    let (join, filter, arg): (&str, String, V) = match view {
        View::All => ("", "1".into(), V::Null),
        View::Folder(f) => {
            ("", "p.folder = ?1 AND NOT p.outside".into(), V::Text(f.to_string_lossy().into_owned()))
        }
        View::Album(id) => {
            // Those of the albums in it too, each once.
            let filter = format!(
                "p.id IN (SELECT ap.picture FROM album_pictures ap JOIN pictures inner_p ON inner_p.id = ap.picture
                          WHERE ap.album IN {} AND {})",
                with_those_in_it(1),
                is_shown_in("ap.album", "inner_p")
            );
            ("", filter, V::Integer(*id))
        }
        View::Tag(id) => ("JOIN picture_tags pt ON pt.picture = p.id", "pt.tag = ?1".into(), V::Integer(*id)),
        View::Favourites => ("", "p.favourite = 1".into(), V::Null),
        View::Rated(min) => ("", "p.rating >= ?1".into(), V::Integer(*min as i64)),
        View::Recent => ("", "p.added >= ?1".into(), V::Integer(now() - RECENT_SECS)),
        View::Year(y) => {
            ("", format!("strftime('%Y', {DATE}, 'unixepoch', 'localtime') = ?1"), V::Text(format!("{y:04}")))
        }
        View::Month(y, m) => (
            "",
            format!("strftime('%Y-%m', {DATE}, 'unixepoch', 'localtime') = ?1"),
            V::Text(format!("{y:04}-{m:02}")),
        ),
    };
    let uses_arg = filter.contains("?1");
    // By name, the sorting is done here (the way people count), and the limit after it; else
    // SQLite sorts, turned round there too, and stops at the limit.
    let by_name = sort.by == SortBy::Name;
    let terms: &[(&str, bool)] = match sort.by {
        SortBy::Taken => &[("d", true), ("p.path", false)],
        SortBy::Name => &[("p.path", false)],
        SortBy::Rating => &[("p.rating", true), ("d", true), ("p.path", false)],
        SortBy::Added => &[("COALESCE(p.added, p.mtime)", true), ("d", true), ("p.path", false)],
    };
    let flip = sort.reverse && !by_name;
    let order: Vec<String> = terms
        .iter()
        .map(|(term, desc)| format!("{term} {}", if *desc != flip { "DESC" } else { "ASC" }))
        .collect();
    let order = order.join(", ");
    let limit_sql = match limit {
        Some(n) if !by_name => format!("LIMIT {n}"),
        _ => String::new(),
    };
    let shown = match view {
        View::Album(_) => "1".into(), // (it says so itself)
        _ => is_shown("p"),
    };
    let sql = format!(
        "SELECT p.path, {DATE} AS d, p.rating, p.favourite, p.outside, p.missing_since IS NOT NULL,
                EXISTS (SELECT 1 FROM edits WHERE picture = p.id)
         FROM pictures p {join} WHERE {shown} AND {filter} ORDER BY {order} {limit_sql}"
    );
    let mut st = conn.prepare(&sql)?;
    let map = |r: &rusqlite::Row| {
        Ok(Picture {
            path: PathBuf::from(r.get::<_, String>(0)?),
            date: r.get(1)?,
            rating: r.get::<_, i64>(2)? as u8,
            favourite: r.get(3)?,
            outside: r.get(4)?,
            missing: r.get(5)?,
            edited: r.get(6)?,
        })
    };
    let rows = if uses_arg { st.query_map([arg], map)? } else { st.query_map([], map)? };
    let mut list: Vec<Picture> = rows.collect::<rusqlite::Result<_>>()?;
    if by_name {
        folder::sort_naturally(&mut list, |p| crate::fsx::name_of(&p.path).to_lowercase());
        // Turned round: the whole list, so pictures that sort the same turn round too.
        if sort.reverse {
            list.reverse();
        }
        if let Some(n) = limit {
            list.truncate(n);
        }
    }
    Ok(list)
}

/// Pictures in one folder (not its sub-folders), or in the whole library with None; newest first.
#[cfg(any(test, feature = "testing"))]
pub fn pictures(conn: &Connection, folder: Option<&Path>) -> rusqlite::Result<Vec<Picture>> {
    pictures_in(conn, &folder.map_or(View::All, |f| View::Folder(f.to_path_buf())), Sort::default())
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

    /// The folder at `path`, here or further down.
    pub fn find(&self, path: &Path) -> Option<&FolderNode> {
        if self.path == path {
            return Some(self);
        }
        let child = self.children.iter().find(|c| path.starts_with(&c.path))?;
        child.find(path)
    }

    /// This folder and every one below it, the folder before its sub-folders (as the sidebar
    /// lists them).
    fn walk<'a>(&'a self, out: &mut Vec<&'a FolderNode>) {
        out.push(self);
        for c in &self.children {
            c.walk(out);
        }
    }
}

/// The library folder at `path` and the folders below it, if the library holds it.
pub fn folder_node(conn: &Connection, path: &Path) -> rusqlite::Result<Option<FolderNode>> {
    let tree = folder_tree(conn)?;
    Ok(tree.iter().find_map(|root| root.find(path)).cloned())
}

/// The pictures of a folder and all its sub-folders: each folder's sorted, the folder's own
/// first, then each sub-folder's in turn.
pub fn pictures_below(conn: &Connection, node: &FolderNode, sort: Sort) -> rusqlite::Result<Vec<Picture>> {
    let mut folders = vec![];
    node.walk(&mut folders);
    let mut out = vec![];
    for f in folders.into_iter().filter(|f| f.count > 0) {
        out.extend(pictures_in(conn, &View::Folder(f.path.clone()), sort)?);
    }
    Ok(out)
}

/// Up to `n` pictures to show a folder by: its own first, else (or then) those found further
/// down, folder by folder.
pub fn preview(conn: &Connection, node: &FolderNode, n: usize, sort: Sort) -> rusqlite::Result<Vec<PathBuf>> {
    let mut folders = vec![];
    node.walk(&mut folders);
    let mut out = vec![];
    for f in folders.into_iter().filter(|f| f.count > 0) {
        let need = n - out.len();
        out.extend(
            first_pictures_in(conn, &View::Folder(f.path.clone()), sort, Some(need))?
                .into_iter()
                .map(|p| p.path),
        );
        if out.len() == n {
            break;
        }
    }
    Ok(out)
}

/// Each root with the folders under it that hold pictures (directly or further down).
pub fn folder_tree(conn: &Connection) -> rusqlite::Result<Vec<FolderNode>> {
    let counts: HashMap<PathBuf, usize> = {
        let mut st = conn
            .prepare("SELECT folder, COUNT(*) FROM pictures WHERE missing_since IS NULL AND NOT outside GROUP BY folder")?;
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
    folder::sort_naturally(&mut subs, |p| crate::fsx::name_of(p));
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
         FROM (SELECT {DATE} AS d FROM pictures p WHERE {})
         GROUP BY y, m ORDER BY y DESC, m DESC",
        is_shown("p")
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

/// How many pictures each of the fixed views holds.
#[derive(Debug, Default, PartialEq)]
pub struct ViewCounts {
    /// All pictures.
    pub all: usize,
    pub favourites: usize,
    pub recent: usize,
    /// Rated at least 1–5 (index 0 = at least 1).
    pub rated: [usize; 5],
}

pub fn view_counts(conn: &Connection) -> rusqlite::Result<ViewCounts> {
    // One pass over the pictures, every count at once.
    conn.query_row(
        &format!(
            "SELECT COUNT(*) FILTER (WHERE favourite = 1), COUNT(*) FILTER (WHERE added >= ?1),
                    COUNT(*) FILTER (WHERE rating >= 1), COUNT(*) FILTER (WHERE rating >= 2),
                    COUNT(*) FILTER (WHERE rating >= 3), COUNT(*) FILTER (WHERE rating >= 4),
                    COUNT(*) FILTER (WHERE rating >= 5), COUNT(*)
             FROM pictures p WHERE {}",
            is_shown("p")
        ),
        [now() - RECENT_SECS],
        |r| {
            let n = |i| r.get::<_, i64>(i).map(|n| n as usize);
            Ok(ViewCounts {
                favourites: n(0)?,
                recent: n(1)?,
                rated: [n(2)?, n(3)?, n(4)?, n(5)?, n(6)?],
                all: n(7)?,
            })
        },
    )
}
