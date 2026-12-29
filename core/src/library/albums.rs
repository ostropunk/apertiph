//! The albums as a tree: each may be in one other (`albums.parent`), as deep as the user likes. What is
//! in an album is in the ones around it too: they show it, and count it once. Two albums in the same
//! place can't have the same name; elsewhere they can, so an album is told apart by its id, or by the
//! way to it (“Comics › Hero”; `Comics/Hero` where it is typed).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

#[cfg(any(test, feature = "testing"))]
use super::Named;
use super::marks::{is_shown_in, keep_beside_original};
use super::{begin, clean_name, now};

/// An album in the sidebar's tree.
#[derive(Clone, Debug, PartialEq)]
pub struct AlbumNode {
    pub id: i64,
    pub name: String,
    /// Pictures in it or in an album in it, each once.
    pub count: usize,
    pub children: Vec<AlbumNode>,
}

impl AlbumNode {
    /// How many albums are in it, however deep.
    pub fn albums_in_it(&self) -> usize {
        self.children.iter().map(|c| 1 + c.albums_in_it()).sum()
    }

    /// The album with this id, here or further down.
    pub fn find(&self, id: i64) -> Option<&AlbumNode> {
        if self.id == id { Some(self) } else { self.children.iter().find_map(|c| c.find(id)) }
    }
}

/// An album in a list, with the names of those it is in, from the outermost, and its own.
#[derive(Clone, Debug, PartialEq)]
pub struct ListedAlbum {
    pub id: i64,
    pub names: Vec<String>,
    pub count: usize,
}

/// Between the names on the way to an album, where it is shown.
pub(super) const STEP: &str = " › ";

impl ListedAlbum {
    /// “Comics › Hero”.
    pub fn way(&self) -> String {
        self.way_from(0)
    }

    /// Without the names of the `n` outermost.
    pub fn way_from(&self, n: usize) -> String {
        self.names[n..].join(STEP)
    }
}

/// `inside`: each album (`top`), with itself and all those in it (`id`).
const INSIDE: &str = "WITH RECURSIVE inside(top, id) AS (
     SELECT id, id FROM albums UNION SELECT inside.top, a.id FROM inside JOIN albums a ON a.parent = inside.id)";

/// The ids of the album `?n` and all those in it, however deep, as a list for `IN`. (`UNION` ends it,
/// whatever the file says.)
pub(super) fn with_those_in_it(n: usize) -> String {
    format!(
        "(WITH RECURSIVE below(id) AS (
            SELECT ?{n} UNION SELECT a.id FROM albums a JOIN below ON a.parent = below.id) SELECT id FROM below)"
    )
}

/// The albums that aren't in another, each with those in it; by name.
pub fn album_tree(conn: &Connection) -> rusqlite::Result<Vec<AlbumNode>> {
    let sql = format!(
        "{INSIDE} SELECT inside.top, COUNT(DISTINCT p.id) FROM inside
         JOIN album_pictures ap ON ap.album = inside.id JOIN pictures p ON p.id = ap.picture
         WHERE {} GROUP BY inside.top",
        is_shown_in("ap.album", "p")
    );
    let counts = conn
        .prepare(&sql)?
        .query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize)))?
        .collect::<Result<_, _>>()?;
    tree(conn, &counts)
}

/// All albums, without their pictures counted (that takes longer).
pub fn album_names(conn: &Connection) -> rusqlite::Result<Vec<AlbumNode>> {
    tree(conn, &HashMap::new())
}

fn tree(conn: &Connection, counts: &HashMap<i64, usize>) -> rusqlite::Result<Vec<AlbumNode>> {
    type InAlbum = HashMap<Option<i64>, Vec<AlbumNode>>;
    fn nodes(parent: Option<i64>, in_album: &mut InAlbum) -> Vec<AlbumNode> {
        let mut here = in_album.remove(&parent).unwrap_or_default();
        for album in &mut here {
            album.children = nodes(Some(album.id), in_album);
        }
        here
    }
    let mut in_album = InAlbum::new();
    let mut st = conn.prepare("SELECT parent, id, name FROM albums ORDER BY name COLLATE NOCASE")?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let id = r.get(1)?;
        let count = counts.get(&id).copied().unwrap_or(0);
        in_album.entry(r.get(0)?).or_default().push(AlbumNode {
            id,
            name: r.get(2)?,
            count,
            children: vec![],
        });
    }
    Ok(nodes(None, &mut in_album))
}

/// One album of the tree.
pub fn album_node(conn: &Connection, id: i64) -> rusqlite::Result<Option<AlbumNode>> {
    Ok(album_tree(conn)?.iter().find_map(|a| a.find(id)).cloned())
}

/// All albums as the sidebar lists them, each before those in it. Without the album `but`, and what is in
/// it: where that one can go.
pub fn listed(tree: &[AlbumNode], but: Option<i64>) -> Vec<ListedAlbum> {
    fn add(nodes: &[AlbumNode], above: &[String], but: Option<i64>, out: &mut Vec<ListedAlbum>) {
        for a in nodes.iter().filter(|a| Some(a.id) != but) {
            let names = [above, std::slice::from_ref(&a.name)].concat();
            out.push(ListedAlbum { id: a.id, names: names.clone(), count: a.count });
            add(&a.children, &names, but, out);
        }
    }
    let mut out = vec![];
    add(tree, &[], but, &mut out);
    out
}

/// A name or a way as it is compared: spaces that don't matter left out.
fn cleaned(text: &str) -> String {
    let parts: Vec<_> = text.split('/').map(|part| clean_name(part).unwrap_or_default()).collect();
    parts.join("/")
}

/// Those at the way `text`, `Comics/Hero`. (A stroke can also be in a name: `AC/DC` may be two.)
fn at_way(all: &[ListedAlbum], text: &str) -> Vec<ListedAlbum> {
    let is_it = |a: &&ListedAlbum| cleaned(&a.names.join("/")).eq_ignore_ascii_case(&cleaned(text));
    all.iter().filter(is_it).cloned().collect()
}

/// Which album the user means by a name.
#[derive(Debug, PartialEq)]
pub enum Called {
    One {
        id: i64,
        name: String,
    },
    None,
    /// The ways to those with that name.
    Several(Vec<String>),
}

/// The album at the way `text` (`Comics/Hero`; an outermost one by its name), else the one with that name
/// wherever it is. Case doesn't matter.
pub fn album_called(conn: &Connection, text: &str) -> rusqlite::Result<Called> {
    let all = listed(&album_names(conn)?, None);
    let mut found = at_way(&all, text);
    if found.is_empty() {
        let is_it =
            |a: &ListedAlbum| a.names.last().is_some_and(|n| cleaned(n).eq_ignore_ascii_case(&cleaned(text)));
        found = all.into_iter().filter(is_it).collect();
    }
    Ok(match found.len() {
        0 => Called::None,
        1 => {
            let mut one = found.remove(0);
            Called::One { id: one.id, name: one.names.pop().unwrap_or_default() }
        }
        _ => Called::Several(found.iter().map(ListedAlbum::way).collect()),
    })
}

/// Makes the album that `text` names, when there is none: in another, for `Comics/Hero` with an album at
/// the way `Comics`. Gives its id and its own name.
pub fn create_album_called(conn: &Connection, text: &str) -> rusqlite::Result<Option<(i64, String)>> {
    let mut place = (None, text);
    if let Some((above, name)) = text.rsplit_once('/').filter(|(_, name)| clean_name(name).is_some()) {
        let all = listed(&album_names(conn)?, None);
        if let Some(a) = at_way(&all, above).first() {
            place = (Some(a.id), name);
        }
    }
    let name = clean_name(place.1).unwrap_or_default();
    Ok(create_album_in(conn, &name, place.0)?.map(|id| (id, name)))
}

/// An album's id and name.
pub type Parent = (i64, String);

/// The album's name, and the album it is in.
pub fn album_and_parent(conn: &Connection, id: i64) -> rusqlite::Result<Option<(String, Option<Parent>)>> {
    let sql =
        "SELECT a.name, up.id, up.name FROM albums a LEFT JOIN albums up ON up.id = a.parent WHERE a.id = ?1";
    conn.query_row(sql, [id], |r| {
        Ok((r.get(0)?, r.get::<_, Option<i64>>(1)?.zip(r.get::<_, Option<String>>(2)?)))
    })
    .optional()
}

/// The album with this name right in `parent` (None: in no other).
pub fn album_at(conn: &Connection, name: &str, parent: Option<i64>) -> rusqlite::Result<Option<i64>> {
    conn.prepare_cached("SELECT id FROM albums WHERE name = ?1 AND parent IS ?2")?
        .query_row(params![clean_name(name), parent], |r| r.get(0))
        .optional()
}

/// The albums a picture was put in, and shows in.
pub fn albums_of(conn: &Connection, path: &Path) -> rusqlite::Result<Vec<ListedAlbum>> {
    let ids: HashSet<i64> = conn
        .prepare_cached(&format!(
            "SELECT ap.album FROM album_pictures ap JOIN pictures p ON p.id = ap.picture
                 WHERE p.path = ?1 AND {}",
            is_shown_in("ap.album", "p")
        ))?
        .query_map([path.to_string_lossy()], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let mut all = listed(&album_names(conn)?, None);
    all.retain(|a| ids.contains(&a.id));
    Ok(all)
}

/// What came of moving an album.
#[derive(Debug, PartialEq)]
pub enum Move {
    Done,
    /// There is one with that name.
    NameTaken,
    /// The other is the album itself, is in it, or is gone; or the album is.
    Impossible,
}

/// Puts an album in another, or in none.
pub fn move_album(conn: &Connection, id: i64, parent: Option<i64>) -> rusqlite::Result<Move> {
    let tx = begin(conn)?;
    let Some((name, _)) = album_and_parent(&tx, id)? else { return Ok(Move::Impossible) };
    if let Some(parent) = parent {
        let sql = format!("SELECT 1 FROM albums WHERE id = ?2 AND id NOT IN {}", with_those_in_it(1));
        if !tx.prepare(&sql)?.exists([id, parent])? {
            return Ok(Move::Impossible);
        }
    }
    if album_at(&tx, &name, parent)?.is_some_and(|other| other != id) {
        return Ok(Move::NameTaken);
    }
    tx.execute("UPDATE albums SET parent = ?2 WHERE id = ?1", params![id, parent])?;
    tx.commit()?;
    Ok(Move::Done)
}

/// A new album, in `parent` or in none. None: the name is empty, or another has it there; or the parent
/// is gone.
pub fn create_album_in(conn: &Connection, name: &str, parent: Option<i64>) -> rusqlite::Result<Option<i64>> {
    let Some(name) = clean_name(name) else { return Ok(None) };
    let made = conn.execute(
        "INSERT OR IGNORE INTO albums (name, created, parent)
         SELECT ?1, ?2, ?3 WHERE ?3 IS NULL OR EXISTS (SELECT 1 FROM albums WHERE id = ?3)",
        params![name, now(), parent],
    )?;
    Ok((made > 0).then(|| conn.last_insert_rowid()))
}

/// False if the name is empty, or another album in the same place has it.
pub fn rename_album(conn: &Connection, id: i64, name: &str) -> rusqlite::Result<bool> {
    let Some(name) = clean_name(name) else { return Ok(false) };
    Ok(conn.execute("UPDATE OR IGNORE albums SET name = ?2 WHERE id = ?1", params![id, name])? > 0)
}

/// The album goes, and all albums in it. Their pictures stay in the one around it, if there is one: first
/// the album's own, then those of each in it, in the order the sidebar lists them.
pub fn delete_album(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    let tx = begin(conn)?;
    let Some((_, parent)) = album_and_parent(&tx, id)? else { return Ok(()) };
    if let Some((parent, _)) = parent {
        let all = album_names(&tx)?;
        let album = all.iter().find_map(|a| a.find(id)).map(std::slice::from_ref).unwrap_or_default();
        for going in listed(album, None) {
            move_pictures(&tx, going.id, parent)?;
        }
    }
    // (`parent` takes those in it along.)
    tx.execute("DELETE FROM albums WHERE id = ?1", [id])?;
    tx.commit()
}

/// Puts the pictures of an album at the end of another.
fn move_pictures(tx: &Connection, from: i64, to: i64) -> rusqlite::Result<()> {
    // In one it stands in for a missing picture, in the other it was put itself, or stands in for another:
    // all stay.
    let in_both: Vec<(i64, bool)> = tx
        .prepare(
            "SELECT there.picture, there.stands_in_for IS NOT NULL AND ap.stands_in_for IS NOT NULL FROM album_pictures there JOIN album_pictures ap ON ap.picture = there.picture
             WHERE there.album = ?2 AND ap.album = ?1
               AND there.stands_in_for IS NOT ap.stands_in_for",
        )?
        .query_map([from, to], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (picture, stands_in_for_two) in in_both {
        keep_beside_original(tx, from, picture)?;
        if !stands_in_for_two {
            keep_beside_original(tx, to, picture)?;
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

/// A new album in no other.
#[cfg(any(test, feature = "testing"))]
pub fn create_album(conn: &Connection, name: &str) -> rusqlite::Result<Option<i64>> {
    create_album_in(conn, name, None)
}

/// The one album that `text` names.
#[cfg(any(test, feature = "testing"))]
pub fn album_named(conn: &Connection, text: &str) -> rusqlite::Result<Option<Named>> {
    let Called::One { id, name } = album_called(conn, text)? else { return Ok(None) };
    Ok(album_node(conn, id)?.map(|a| Named { id, name, count: a.count }))
}

#[cfg(any(test, feature = "testing"))]
pub fn albums(conn: &Connection) -> rusqlite::Result<Vec<Named>> {
    Ok(listed(&album_tree(conn)?, None)
        .into_iter()
        .map(|a| Named { id: a.id, name: a.names.last().unwrap().clone(), count: a.count })
        .collect())
}
