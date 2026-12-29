//! What the grid and the sidebar show: the pictures of a view, the folder tree, the dates and
//! how many pictures each fixed view holds.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::albums::album_and_sub_albums_sql;
use super::marks::{is_shown_in_album_sql, is_shown_sql};
use super::{now, roots};
use crate::folder;

/// One picture as the grid shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub path: PathBuf,
    /// Date taken, else file date (Unix seconds).
    pub date: i64,
    pub rating: u8,
    pub is_favourite: bool,
    /// It lies outside the library's folders.
    pub is_outside: bool,
    /// Its file isn't there now. Only an album shows such a picture.
    pub is_missing: bool,
    /// It has quick edits.
    pub has_edits: bool,
}

/// What the grid shows.
#[derive(Clone, Debug, PartialEq)]
pub enum View {
    AllPictures,
    /// The pictures directly in this library folder.
    Folder(PathBuf),
    Album(i64),
    Tag(i64),
    Favourites,
    /// Rated at least this.
    Rated(u8),
    /// Came to the computer in the last 30 days.
    Recent,
    Year(i32),
    Month(i32, u32),
}

pub const RECENT_SECS: i64 = 30 * 24 * 3600;

const PICTURE_DATE_SQL: &str = "COALESCE(p.taken, p.mtime)";

/// What the grid's pictures are sorted by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    /// Date taken, else file date: newest first.
    Taken,
    /// File name, A to Z (natural: 2 before 10).
    Name,
    /// Highest rating first, newest first within a rating.
    Rating,
    /// When the file came to the computer: newest first.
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
        SortBy::ALL.into_iter().find(|sort_by| sort_by.key() == key)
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

/// How the grid is sorted: by what, and whether the whole order is reversed (oldest first, Z to A, lowest
/// rating first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub by: SortBy,
    pub is_reversed: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Sort { by: SortBy::Taken, is_reversed: false }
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
        View::AllPictures => ("", "1".into(), V::Null),
        View::Folder(folder) => {
            ("", "p.folder = ?1 AND NOT p.outside".into(), V::Text(folder.to_string_lossy().into_owned()))
        }
        View::Album(id) => {
            // Those of the albums in it too, each once.
            let filter = format!(
                "p.id IN (SELECT ap.picture FROM album_pictures ap JOIN pictures inner_p ON inner_p.id = ap.picture
                          WHERE ap.album IN {} AND {})",
                album_and_sub_albums_sql(1),
                is_shown_in_album_sql("ap.album", "inner_p")
            );
            ("", filter, V::Integer(*id))
        }
        View::Tag(id) => ("JOIN picture_tags pt ON pt.picture = p.id", "pt.tag = ?1".into(), V::Integer(*id)),
        View::Favourites => ("", "p.favourite = 1".into(), V::Null),
        View::Rated(lowest_rating) => ("", "p.rating >= ?1".into(), V::Integer(*lowest_rating as i64)),
        View::Recent => ("", "p.added >= ?1".into(), V::Integer(now() - RECENT_SECS)),
        View::Year(year) => (
            "",
            format!("strftime('%Y', {PICTURE_DATE_SQL}, 'unixepoch', 'localtime') = ?1"),
            V::Text(format!("{year:04}")),
        ),
        View::Month(year, month) => (
            "",
            format!("strftime('%Y-%m', {PICTURE_DATE_SQL}, 'unixepoch', 'localtime') = ?1"),
            V::Text(format!("{year:04}-{month:02}")),
        ),
    };
    let uses_arg = filter.contains("?1");
    // Names are sorted here, not in SQLite, so that 2 comes before 10; the limit is applied afterwards.
    // Everything else SQLite sorts, also in reverse, and it stops at the limit.
    let is_by_name = sort.by == SortBy::Name;
    let order_terms: &[(&str, bool)] = match sort.by {
        SortBy::Taken => &[("d", true), ("p.path", false)],
        SortBy::Name => &[("p.path", false)],
        SortBy::Rating => &[("p.rating", true), ("d", true), ("p.path", false)],
        SortBy::Added => &[("COALESCE(p.added, p.mtime)", true), ("d", true), ("p.path", false)],
    };
    let is_sql_reversed = sort.is_reversed && !is_by_name;
    let order: Vec<String> = order_terms
        .iter()
        .map(|(term, is_descending)| {
            format!("{term} {}", if *is_descending != is_sql_reversed { "DESC" } else { "ASC" })
        })
        .collect();
    let order = order.join(", ");
    let limit_sql = match limit {
        Some(limit) if !is_by_name => format!("LIMIT {limit}"),
        _ => String::new(),
    };
    let shown_sql = match view {
        View::Album(_) => "1".into(), // `filter` says already which ones show
        _ => is_shown_sql("p"),
    };
    let sql = format!(
        "SELECT p.path, {PICTURE_DATE_SQL} AS d, p.rating, p.favourite, p.outside, p.missing_since IS NOT NULL,
                EXISTS (SELECT 1 FROM edits WHERE picture = p.id)
         FROM pictures p {join} WHERE {shown_sql} AND {filter} ORDER BY {order} {limit_sql}"
    );
    let mut statement = conn.prepare(&sql)?;
    let read_picture = |row: &rusqlite::Row| {
        Ok(Picture {
            path: PathBuf::from(row.get::<_, String>(0)?),
            date: row.get(1)?,
            rating: row.get::<_, i64>(2)? as u8,
            is_favourite: row.get(3)?,
            is_outside: row.get(4)?,
            is_missing: row.get(5)?,
            has_edits: row.get(6)?,
        })
    };
    let rows = if uses_arg {
        statement.query_map([arg], read_picture)?
    } else {
        statement.query_map([], read_picture)?
    };
    let mut pictures: Vec<Picture> = rows.collect::<rusqlite::Result<_>>()?;
    if is_by_name {
        folder::sort_naturally(&mut pictures, |picture| crate::fsx::name_of(&picture.path).to_lowercase());
        // Reversed: the whole list, so that pictures with the same name are reversed too.
        if sort.is_reversed {
            pictures.reverse();
        }
        if let Some(limit) = limit {
            pictures.truncate(limit);
        }
    }
    Ok(pictures)
}

/// Pictures in one folder (not its sub-folders), or in the whole library with None; newest first.
#[cfg(any(test, feature = "testing"))]
pub fn pictures_in_folder(conn: &Connection, folder: Option<&Path>) -> rusqlite::Result<Vec<Picture>> {
    pictures_in(
        conn,
        &folder.map_or(View::AllPictures, |folder| View::Folder(folder.to_path_buf())),
        Sort::default(),
    )
}

/// A folder in the sidebar's tree.
#[derive(Clone, Debug, PartialEq)]
pub struct FolderNode {
    pub path: PathBuf,
    /// Pictures directly in it.
    pub own_count: usize,
    pub children: Vec<FolderNode>,
}

impl FolderNode {
    pub fn total_count(&self) -> usize {
        self.own_count + self.children.iter().map(FolderNode::total_count).sum::<usize>()
    }

    /// The folder at `path`, here or further down.
    pub fn find(&self, path: &Path) -> Option<&FolderNode> {
        if self.path == path {
            return Some(self);
        }
        let child = self.children.iter().find(|child| path.starts_with(&child.path))?;
        child.find(path)
    }

    /// This folder and every one below it, the folder before its sub-folders (as the sidebar
    /// lists them).
    fn collect_folders<'a>(&'a self, folders: &mut Vec<&'a FolderNode>) {
        folders.push(self);
        for child in &self.children {
            child.collect_folders(folders);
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
    node.collect_folders(&mut folders);
    let mut pictures = vec![];
    for folder in folders.into_iter().filter(|folder| folder.own_count > 0) {
        pictures.extend(pictures_in(conn, &View::Folder(folder.path.clone()), sort)?);
    }
    Ok(pictures)
}

/// Up to `limit` pictures that show what is in a folder: its own first, then those of its sub-folders,
/// folder by folder.
pub fn preview_pictures(
    conn: &Connection,
    node: &FolderNode,
    limit: usize,
    sort: Sort,
) -> rusqlite::Result<Vec<PathBuf>> {
    let mut folders = vec![];
    node.collect_folders(&mut folders);
    let mut paths = vec![];
    for folder in folders.into_iter().filter(|folder| folder.own_count > 0) {
        let still_needed = limit - paths.len();
        paths.extend(
            first_pictures_in(conn, &View::Folder(folder.path.clone()), sort, Some(still_needed))?
                .into_iter()
                .map(|picture| picture.path),
        );
        if paths.len() == limit {
            break;
        }
    }
    Ok(paths)
}

/// Each root with the folders under it that hold pictures (directly or further down).
pub fn folder_tree(conn: &Connection) -> rusqlite::Result<Vec<FolderNode>> {
    let counts: HashMap<PathBuf, usize> = {
        let mut statement = conn
            .prepare("SELECT folder, COUNT(*) FROM pictures WHERE missing_since IS NULL AND NOT outside GROUP BY folder")?;
        statement
            .query_map([], |row| {
                Ok((PathBuf::from(row.get::<_, String>(0)?), row.get::<_, i64>(1)? as usize))
            })?
            .collect::<Result<_, _>>()?
    };
    Ok(roots(conn)?.into_iter().map(|root| build_folder_node(&root, &counts)).collect())
}

fn build_folder_node(folder: &Path, counts: &HashMap<PathBuf, usize>) -> FolderNode {
    // Direct sub-folders that lead to pictures.
    let mut sub_folders: Vec<PathBuf> = counts
        .keys()
        .filter(|path| path.starts_with(folder) && *path != folder)
        .filter_map(|path| {
            path.strip_prefix(folder).ok()?.components().next().map(|component| folder.join(component))
        })
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    folder::sort_naturally(&mut sub_folders, |path| crate::fsx::name_of(path));
    FolderNode {
        path: folder.to_path_buf(),
        own_count: counts.get(folder).copied().unwrap_or(0),
        children: sub_folders.iter().map(|sub_folder| build_folder_node(sub_folder, counts)).collect(),
    }
}

/// A year and its months (1–12, newest first), each with how many pictures it holds.
pub type YearWithMonths = (i32, Vec<(u32, usize)>);

pub fn years_and_months(conn: &Connection) -> rusqlite::Result<Vec<YearWithMonths>> {
    let mut statement = conn.prepare(&format!(
        "SELECT CAST(strftime('%Y', d, 'unixepoch', 'localtime') AS INTEGER) AS y,
                CAST(strftime('%m', d, 'unixepoch', 'localtime') AS INTEGER) AS m, COUNT(*)
         FROM (SELECT {PICTURE_DATE_SQL} AS d FROM pictures p WHERE {})
         GROUP BY y, m ORDER BY y DESC, m DESC",
        is_shown_sql("p")
    ))?;
    let mut years: Vec<YearWithMonths> = vec![];
    for row in statement.query_map([], |row| {
        Ok((row.get::<_, i32>(0)?, row.get::<_, u32>(1)?, row.get::<_, i64>(2)? as usize))
    })? {
        let (year, month, count) = row?;
        match years.last_mut() {
            Some((last_year, months)) if *last_year == year => months.push((month, count)),
            _ => years.push((year, vec![(month, count)])),
        }
    }
    Ok(years)
}

/// How many pictures each of the fixed views holds.
#[derive(Debug, Default, PartialEq)]
pub struct ViewCounts {
    /// All pictures.
    pub all_pictures: usize,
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
            is_shown_sql("p")
        ),
        [now() - RECENT_SECS],
        |row| {
            let count_at = |i| row.get::<_, i64>(i).map(|count| count as usize);
            Ok(ViewCounts {
                favourites: count_at(0)?,
                recent: count_at(1)?,
                rated: [count_at(2)?, count_at(3)?, count_at(4)?, count_at(5)?, count_at(6)?],
                all_pictures: count_at(7)?,
            })
        },
    )
}
