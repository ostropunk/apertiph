//! The albums as a tree: each may be in one other (`albums.parent`), as deep as the user likes. The
//! pictures in an album are also in the albums that contain it: those show them, and count each once. Two
//! albums in the same place can't have the same name, but in different places they can. So an album is
//! identified by its id, or by its full name: “Comics › Hero” where it is shown, `Comics/Hero` where it is
//! typed.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

#[cfg(any(test, feature = "testing"))]
use super::TagOrAlbum;
use super::marks::{give_copy_its_own_place, is_shown_in_album_sql};
use super::{begin_transaction, clean_name, now};

/// An album in the sidebar's tree.
#[derive(Clone, Debug, PartialEq)]
pub struct AlbumNode {
    pub id: i64,
    pub name: String,
    /// Pictures in it or in its sub-albums, each counted once.
    pub count: usize,
    pub children: Vec<AlbumNode>,
}

impl AlbumNode {
    /// How many sub-albums it has, at every depth.
    pub fn sub_album_count(&self) -> usize {
        self.children.iter().map(|child| 1 + child.sub_album_count()).sum()
    }

    /// The album with this id, here or further down.
    pub fn find(&self, id: i64) -> Option<&AlbumNode> {
        if self.id == id { Some(self) } else { self.children.iter().find_map(|child| child.find(id)) }
    }
}

/// An album in a list. `names` are those of the albums it is in, from the outermost, and then its own.
#[derive(Clone, Debug, PartialEq)]
pub struct ListedAlbum {
    pub id: i64,
    pub names: Vec<String>,
    pub count: usize,
}

/// Separates the names in an album's full name, where it is shown.
pub(super) const ALBUM_NAME_SEPARATOR: &str = " › ";

impl ListedAlbum {
    /// “Comics › Hero”.
    pub fn full_name(&self) -> String {
        self.full_name_without_outermost(0)
    }

    /// The full name, without the names of the `outermost_count` outermost albums.
    pub fn full_name_without_outermost(&self, outermost_count: usize) -> String {
        self.names[outermost_count..].join(ALBUM_NAME_SEPARATOR)
    }
}

/// Begins a query with the table `inside`: a row for each album (`top`) with itself and with each of its
/// sub-albums (`id`).
const WITH_SUB_ALBUMS_SQL: &str = "WITH RECURSIVE inside(top, id) AS (
     SELECT id, id FROM albums UNION SELECT inside.top, a.id FROM inside JOIN albums a ON a.parent = inside.id)";

/// SQL for `IN`: the ids of the album `?n` (n is `parameter_number`) and all its sub-albums. (`UNION` removes
/// repeated rows, so this ends even if the file wrongly has an album inside itself.)
pub(super) fn album_and_sub_albums_sql(parameter_number: usize) -> String {
    format!(
        "(WITH RECURSIVE below(id) AS (
            SELECT ?{parameter_number} UNION SELECT a.id FROM albums a JOIN below ON a.parent = below.id) SELECT id FROM below)"
    )
}

/// The outermost albums, each with its sub-albums, sorted by name.
pub fn album_tree(conn: &Connection) -> rusqlite::Result<Vec<AlbumNode>> {
    let sql = format!(
        "{WITH_SUB_ALBUMS_SQL} SELECT inside.top, COUNT(DISTINCT p.id) FROM inside
         JOIN album_pictures ap ON ap.album = inside.id JOIN pictures p ON p.id = ap.picture
         WHERE {} GROUP BY inside.top",
        is_shown_in_album_sql("ap.album", "p")
    );
    let counts = conn
        .prepare(&sql)?
        .query_map([], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as usize)))?
        .collect::<Result<_, _>>()?;
    build_album_tree(conn, &counts)
}

/// The same tree without counting the pictures (counting takes longer): every `count` is 0.
pub fn album_tree_without_counts(conn: &Connection) -> rusqlite::Result<Vec<AlbumNode>> {
    build_album_tree(conn, &HashMap::new())
}

fn build_album_tree(conn: &Connection, counts: &HashMap<i64, usize>) -> rusqlite::Result<Vec<AlbumNode>> {
    type NodesByParent = HashMap<Option<i64>, Vec<AlbumNode>>;
    fn take_nodes(parent: Option<i64>, nodes_by_parent: &mut NodesByParent) -> Vec<AlbumNode> {
        let mut nodes = nodes_by_parent.remove(&parent).unwrap_or_default();
        for album in &mut nodes {
            album.children = take_nodes(Some(album.id), nodes_by_parent);
        }
        nodes
    }
    let mut nodes_by_parent = NodesByParent::new();
    let mut statement = conn.prepare("SELECT parent, id, name FROM albums ORDER BY name COLLATE NOCASE")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let id = row.get(1)?;
        let count = counts.get(&id).copied().unwrap_or(0);
        nodes_by_parent.entry(row.get(0)?).or_default().push(AlbumNode {
            id,
            name: row.get(2)?,
            count,
            children: vec![],
        });
    }
    Ok(take_nodes(None, &mut nodes_by_parent))
}

/// One album of the tree.
pub fn album_node(conn: &Connection, id: i64) -> rusqlite::Result<Option<AlbumNode>> {
    Ok(album_tree(conn)?.iter().find_map(|album| album.find(id)).cloned())
}

/// All albums in the order of the sidebar: each before its sub-albums. The album `except` and its sub-albums
/// are left out. (Moving an album, these are the ones it can go into.)
pub fn flat_album_list(tree: &[AlbumNode], except: Option<i64>) -> Vec<ListedAlbum> {
    fn add_nodes(
        nodes: &[AlbumNode],
        outer_names: &[String],
        except: Option<i64>,
        albums: &mut Vec<ListedAlbum>,
    ) {
        for album in nodes.iter().filter(|album| Some(album.id) != except) {
            let names = [outer_names, std::slice::from_ref(&album.name)].concat();
            albums.push(ListedAlbum { id: album.id, names: names.clone(), count: album.count });
            add_nodes(&album.children, &names, except, albums);
        }
    }
    let mut albums = vec![];
    add_nodes(tree, &[], except, &mut albums);
    albums
}

/// A typed name, with the spaces that don't matter removed, for comparing.
fn clean_full_name(full_name: &str) -> String {
    let parts: Vec<_> = full_name.split('/').map(|part| clean_name(part).unwrap_or_default()).collect();
    parts.join("/")
}

/// The albums with this full name, as it is typed: `Comics/Hero`. (There can be two, as a name can contain a
/// slash: `AC/DC` is one album, or DC in AC.)
fn albums_with_full_name(albums: &[ListedAlbum], full_name: &str) -> Vec<ListedAlbum> {
    let has_that_name = |album: &&ListedAlbum| {
        clean_full_name(&album.names.join("/")).eq_ignore_ascii_case(&clean_full_name(full_name))
    };
    albums.iter().filter(has_that_name).cloned().collect()
}

/// Which album a typed name means.
#[derive(Debug, PartialEq)]
pub enum AlbumMatch {
    Single {
        id: i64,
        name: String,
    },
    None,
    /// The full names of all that have that name.
    Several(Vec<String>),
}

/// The album with this full name (`Comics/Hero`; for an outermost album just its name). If there is none, the
/// album with that name wherever it is. Upper and lower case count as the same.
pub fn find_album_by_name(conn: &Connection, typed_name: &str) -> rusqlite::Result<AlbumMatch> {
    let albums = flat_album_list(&album_tree_without_counts(conn)?, None);
    let mut matching_albums = albums_with_full_name(&albums, typed_name);
    if matching_albums.is_empty() {
        let has_that_name = |album: &ListedAlbum| {
            album
                .names
                .last()
                .is_some_and(|name| clean_full_name(name).eq_ignore_ascii_case(&clean_full_name(typed_name)))
        };
        matching_albums = albums.into_iter().filter(has_that_name).collect();
    }
    Ok(match matching_albums.len() {
        0 => AlbumMatch::None,
        1 => {
            let mut album = matching_albums.remove(0);
            AlbumMatch::Single { id: album.id, name: album.names.pop().unwrap_or_default() }
        }
        _ => AlbumMatch::Several(matching_albums.iter().map(ListedAlbum::full_name).collect()),
    })
}

/// Makes an album with the name that was typed, when there is none. `Comics/Hero` is made in the album
/// `Comics` if that exists; otherwise the slash is a part of the name. Returns its id and its own name.
pub fn create_album_by_full_name(
    conn: &Connection,
    typed_name: &str,
) -> rusqlite::Result<Option<(i64, String)>> {
    let mut parent_and_name = (None, typed_name);
    if let Some((outer_name, name)) =
        typed_name.rsplit_once('/').filter(|(_, name)| clean_name(name).is_some())
    {
        let albums = flat_album_list(&album_tree_without_counts(conn)?, None);
        if let Some(album) = albums_with_full_name(&albums, outer_name).first() {
            parent_and_name = (Some(album.id), name);
        }
    }
    let name = clean_name(parent_and_name.1).unwrap_or_default();
    Ok(create_album_in(conn, &name, parent_and_name.0)?.map(|id| (id, name)))
}

/// An album's id and name.
pub type ParentAlbum = (i64, String);

/// The album's name, and the album it is in.
pub fn album_and_parent(
    conn: &Connection,
    id: i64,
) -> rusqlite::Result<Option<(String, Option<ParentAlbum>)>> {
    let sql =
        "SELECT a.name, up.id, up.name FROM albums a LEFT JOIN albums up ON up.id = a.parent WHERE a.id = ?1";
    conn.query_row(sql, [id], |row| {
        Ok((row.get(0)?, row.get::<_, Option<i64>>(1)?.zip(row.get::<_, Option<String>>(2)?)))
    })
    .optional()
}

/// The album with this name directly in `parent` (None: among the outermost).
pub fn album_in_parent(conn: &Connection, name: &str, parent: Option<i64>) -> rusqlite::Result<Option<i64>> {
    conn.prepare_cached("SELECT id FROM albums WHERE name = ?1 AND parent IS ?2")?
        .query_row(params![clean_name(name), parent], |row| row.get(0))
        .optional()
}

/// The albums that a picture was put in and shows in, without the albums that contain those.
pub fn albums_of(conn: &Connection, path: &Path) -> rusqlite::Result<Vec<ListedAlbum>> {
    let ids: HashSet<i64> = conn
        .prepare_cached(&format!(
            "SELECT ap.album FROM album_pictures ap JOIN pictures p ON p.id = ap.picture
                 WHERE p.path = ?1 AND {}",
            is_shown_in_album_sql("ap.album", "p")
        ))?
        .query_map([path.to_string_lossy()], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let mut albums = flat_album_list(&album_tree_without_counts(conn)?, None);
    albums.retain(|album| ids.contains(&album.id));
    Ok(albums)
}

/// The result of moving an album.
#[derive(Debug, PartialEq)]
pub enum MoveAlbumResult {
    Moved,
    /// Another album there has that name.
    NameTaken,
    /// The album can't go into itself or into one of its sub-albums; or one of the two doesn't exist any more.
    Impossible,
}

/// Puts an album into another, or among the outermost (None).
pub fn move_album(conn: &Connection, id: i64, parent: Option<i64>) -> rusqlite::Result<MoveAlbumResult> {
    let tx = begin_transaction(conn)?;
    let Some((name, _)) = album_and_parent(&tx, id)? else { return Ok(MoveAlbumResult::Impossible) };
    if let Some(parent) = parent {
        let sql = format!("SELECT 1 FROM albums WHERE id = ?2 AND id NOT IN {}", album_and_sub_albums_sql(1));
        if !tx.prepare(&sql)?.exists([id, parent])? {
            return Ok(MoveAlbumResult::Impossible);
        }
    }
    if album_in_parent(&tx, &name, parent)?.is_some_and(|other| other != id) {
        return Ok(MoveAlbumResult::NameTaken);
    }
    tx.execute("UPDATE albums SET parent = ?2 WHERE id = ?1", params![id, parent])?;
    tx.commit()?;
    Ok(MoveAlbumResult::Moved)
}

/// Makes an album in `parent`, or among the outermost (None). Returns None if the name is empty, if another
/// album there has it, or if the parent doesn't exist any more.
pub fn create_album_in(conn: &Connection, name: &str, parent: Option<i64>) -> rusqlite::Result<Option<i64>> {
    let Some(name) = clean_name(name) else { return Ok(None) };
    let made_count = conn.execute(
        "INSERT OR IGNORE INTO albums (name, created, parent)
         SELECT ?1, ?2, ?3 WHERE ?3 IS NULL OR EXISTS (SELECT 1 FROM albums WHERE id = ?3)",
        params![name, now(), parent],
    )?;
    Ok((made_count > 0).then(|| conn.last_insert_rowid()))
}

/// False if the name is empty, or another album in the same place has it.
pub fn rename_album(conn: &Connection, id: i64, name: &str) -> rusqlite::Result<bool> {
    let Some(name) = clean_name(name) else { return Ok(false) };
    Ok(conn.execute("UPDATE OR IGNORE albums SET name = ?2 WHERE id = ?1", params![id, name])? > 0)
}

/// Deletes an album and its sub-albums. If it was in another album, that one gets all their pictures: first
/// the album's own, then each sub-album's, in the order of the sidebar.
pub fn delete_album(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    let tx = begin_transaction(conn)?;
    let Some((_, parent)) = album_and_parent(&tx, id)? else { return Ok(()) };
    if let Some((parent, _)) = parent {
        let tree = album_tree_without_counts(&tx)?;
        let album =
            tree.iter().find_map(|album| album.find(id)).map(std::slice::from_ref).unwrap_or_default();
        for deleted_album in flat_album_list(album, None) {
            append_pictures_of_album(&tx, deleted_album.id, parent)?;
        }
    }
    // (SQLite deletes the sub-albums with it: `parent` has `ON DELETE CASCADE`.)
    tx.execute("DELETE FROM albums WHERE id = ?1", [id])?;
    tx.commit()
}

/// Adds the pictures of the album `from` at the end of the album `to`.
fn append_pictures_of_album(tx: &Connection, from: i64, to: i64) -> rusqlite::Result<()> {
    // The same picture can be in both albums for different reasons: in one it stands in for a missing
    // picture, in the other the user put it there, or it stands in for another one. Then all of them stay.
    let pictures_in_both: Vec<(i64, bool)> = tx
        .prepare(
            "SELECT there.picture, there.stands_in_for IS NOT NULL AND ap.stands_in_for IS NOT NULL FROM album_pictures there JOIN album_pictures ap ON ap.picture = there.picture
             WHERE there.album = ?2 AND ap.album = ?1
               AND there.stands_in_for IS NOT ap.stands_in_for",
        )?
        .query_map([from, to], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (picture, stands_in_for_two) in pictures_in_both {
        give_copy_its_own_place(tx, from, picture)?;
        if !stands_in_for_two {
            give_copy_its_own_place(tx, to, picture)?;
        }
    }
    tx.execute(
        "INSERT OR IGNORE INTO album_pictures (album, picture, position, stands_in_for)
         SELECT ?2, picture, position + (SELECT COALESCE(MAX(position), 0) FROM album_pictures WHERE album = ?2),
                stands_in_for
         FROM album_pictures WHERE album = ?1",
        [from, to],
    )?;
    Ok(())
}

/// Makes an outermost album.
#[cfg(any(test, feature = "testing"))]
pub fn create_album(conn: &Connection, name: &str) -> rusqlite::Result<Option<i64>> {
    create_album_in(conn, name, None)
}

/// The one album that `typed_name` means, if there is just one.
#[cfg(any(test, feature = "testing"))]
pub fn album_named(conn: &Connection, typed_name: &str) -> rusqlite::Result<Option<TagOrAlbum>> {
    let AlbumMatch::Single { id, name } = find_album_by_name(conn, typed_name)? else { return Ok(None) };
    Ok(album_node(conn, id)?.map(|album| TagOrAlbum { id, name, count: album.count }))
}

#[cfg(any(test, feature = "testing"))]
pub fn all_albums(conn: &Connection) -> rusqlite::Result<Vec<TagOrAlbum>> {
    Ok(flat_album_list(&album_tree(conn)?, None)
        .into_iter()
        .map(|album| TagOrAlbum {
            id: album.id,
            name: album.names.last().unwrap().clone(),
            count: album.count,
        })
        .collect())
}
