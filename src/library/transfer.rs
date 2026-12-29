//! Export and import of what only the library knows (ratings, favourites, tags, albums, quick
//! edits), as one TOML file: to keep it, or to bring it into another library. Pictures are found by
//! their path, else by their fingerprint (moved since).
//!
//! Importing adds: tags and album places are added, a rating or favourite in the file is set;
//! nothing in the library is taken away, and a picture that has quick edits there keeps those. A
//! picture in an album, or outside the library's folders, that this library doesn't have gets an
//! entry of its own: missing, if its file isn't there.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{Called, SavedEdits, clean_name, now};

/// The file's version; an import reads this one and older.
const VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Db(#[from] rusqlite::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{}", t!("transfer.not_export", error = .0))]
    Read(#[from] toml::de::Error),
    #[error("{0}")]
    Write(#[from] toml::ser::Error),
    #[error("{}", t!("transfer.newer", version = .0))]
    Newer(u32),
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct File {
    // (Its name when Apertiph was called Snaps.)
    #[serde(alias = "snaps_export")]
    apertiph_export: u32,
    #[serde(default)]
    exported: String,
    #[serde(default, rename = "picture")]
    pictures: Vec<Picture>,
    #[serde(default, rename = "album")]
    albums: Vec<Album>,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct Picture {
    path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    fingerprint: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    rating: u8,
    #[serde(default, skip_serializing_if = "is_false")]
    favourite: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tags: Vec<String>,
    /// It lies outside the library's folders.
    #[serde(default, skip_serializing_if = "is_false")]
    outside: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    edits: Option<SavedEdits>,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct Album {
    name: String,
    /// The names of the albums it is in, from the outermost. None: from an Apertiph where a name was one
    /// album's only, and none was in another.
    #[serde(default, rename = "in")]
    inside: Option<Vec<String>>,
    /// Its pictures' paths, in the album's order.
    #[serde(default)]
    pictures: Vec<String>,
}

fn is_zero(v: &u8) -> bool {
    *v == 0
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// What an export held.
#[derive(Debug, Default, PartialEq)]
pub struct Exported {
    pub pictures: usize,
    pub albums: usize,
}

/// Writes the library's marks to `to`.
pub fn export(conn: &Connection, to: &Path) -> Result<Exported, Error> {
    let mut file = File {
        apertiph_export: VERSION,
        exported: gtk::glib::DateTime::now_local()
            .and_then(|t| t.format_iso8601())
            .map(|s| s.to_string())
            .unwrap_or_default(),
        ..File::default()
    };
    // Every picture with a mark or quick edits, or in an album.
    let mut st = conn.prepare(
        "SELECT id, path, COALESCE(p.fingerprint, ''), rating, favourite, outside, e.svg, e.fingerprint
         FROM pictures p LEFT JOIN edits e ON e.picture = p.id
         WHERE e.picture IS NOT NULL OR rating > 0 OR favourite
            OR EXISTS (SELECT 1 FROM picture_tags WHERE picture = p.id)
            OR EXISTS (SELECT 1 FROM album_pictures WHERE picture = p.id)
         ORDER BY path",
    )?;
    let rows = st.query_map([], |r| {
        let edits = r.get::<_, Option<_>>(6)?.zip(r.get(7)?);
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
            r.get(4)?,
            r.get(5)?,
            edits.map(|(svg, fingerprint)| SavedEdits { svg, fingerprint }),
        ))
    })?;
    let mut tags_of = conn.prepare(
        "SELECT t.name FROM tags t JOIN picture_tags pt ON pt.tag = t.id WHERE pt.picture = ?1
         ORDER BY t.name COLLATE NOCASE",
    )?;
    for row in rows {
        let (id, path, fingerprint, rating, favourite, outside, edits) = row?;
        let tags = tags_of.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        file.pictures.push(Picture {
            path,
            fingerprint,
            rating: rating as u8,
            favourite,
            tags,
            outside,
            edits,
        });
    }
    let mut in_album = conn.prepare(
        "SELECT p.path FROM album_pictures ap JOIN pictures p ON p.id = ap.picture
         WHERE ap.album = ?1 ORDER BY ap.position",
    )?;
    for mut a in super::listed(&super::album_names(conn)?, None) {
        let name = a.names.pop().unwrap_or_default();
        let pictures = in_album.query_map([a.id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        file.albums.push(Album { name, inside: Some(a.names), pictures });
    }
    let done = Exported { pictures: file.pictures.len(), albums: file.albums.len() };
    let text = format!(
        "# What Apertiph's library knows about these pictures: ratings, favourites, tags, albums, edits.\n\
         # Import it again in Apertiph (Import Library… in the menu, or `apertiph import FILE`).\n\n{}",
        toml::to_string(&file)?
    );
    // Whole or not at all.
    crate::fsx::write_atomic(to, text.as_bytes(), None)?;
    Ok(done)
}

impl Exported {
    pub fn text(&self, to: &Path) -> String {
        t!(
            "transfer.exported",
            pictures = tn!("count.pictures", self.pictures),
            albums = tn!("count.albums", self.albums),
            file = to.display()
        )
    }
}

/// What an import did.
#[derive(Debug, Default, PartialEq)]
pub struct Imported {
    /// Pictures found (by path or fingerprint), and of those found by fingerprint.
    pub found: usize,
    pub moved: usize,
    /// Pictures in the file that aren't here (those that got an entry all the same, too).
    pub missing: usize,
    pub albums_made: usize,
    /// Pictures that have other quick edits here than in the file, and keep them.
    pub kept_edits: usize,
}

impl Imported {
    pub fn text(&self) -> String {
        let mut t = t!("transfer.imported", pictures = tn!("count.pictures", self.found));
        if self.moved > 0 {
            t = t!("transfer.and_moved", text = t, more = tn!("transfer.moved", self.moved));
        }
        if self.albums_made > 0 {
            t = t!("transfer.and_albums", text = t, more = tn!("transfer.albums_made", self.albums_made));
        }
        if self.missing > 0 {
            t = t!("transfer.and_missing", text = t, more = tn!("transfer.missing", self.missing));
        }
        if self.kept_edits > 0 {
            t = t!("transfer.and_kept_edits", text = t, more = tn!("transfer.kept_edits", self.kept_edits));
        }
        t
    }
}

/// Runs `f` on a connection of its own to the user's library (off the main thread).
pub fn in_default_library<T>(f: impl FnOnce(&mut Connection) -> Result<T, Error>) -> Result<T, Error> {
    let mut conn = super::open(&super::default_path())?;
    f(&mut conn)
}

/// The pictures of `file` that the library is to have an entry of, wherever they are: those in an album
/// and those that lay outside the library's folders. Those that are there get theirs, in the transaction
/// that the import goes on in.
fn make_entries<'c, 'f>(
    conn: &'c Connection,
    file: &'f File,
) -> rusqlite::Result<(rusqlite::Transaction<'c>, HashSet<&'f str>)> {
    let mut wanted: HashSet<&str> = file.albums.iter().flat_map(|a| &a.pictures).map(|p| &**p).collect();
    wanted.extend(file.pictures.iter().filter(|p| p.outside).map(|p| &*p.path));
    wanted.retain(|p| Path::new(p).is_absolute());
    let mut known = conn.prepare(
        "SELECT 1 FROM pictures WHERE path = ?1 OR fingerprint = ?2 AND ?2 != '' AND missing_since IS NULL",
    )?;
    let mut new = vec![];
    for p in file.pictures.iter().filter(|p| wanted.contains(&*p.path)) {
        if !known.exists([&p.path, &p.fingerprint])? {
            new.push(PathBuf::from(&p.path));
        }
    }
    Ok((super::make_entries(conn, &new)?, wanted))
}

/// An entry for a picture whose file isn't here. (Its file is found by its fingerprint, should it come.)
fn add_missing(conn: &Connection, p: &Picture) -> rusqlite::Result<i64> {
    let folder = Path::new(&p.path).parent().and_then(super::text).unwrap_or_default();
    let is_outside = !super::is_scanned(&super::roots(conn)?, Path::new(&p.path));
    conn.execute(
        "INSERT INTO pictures (path, folder, size, mtime, fingerprint, added, missing_since, outside)
         VALUES (?1, ?2, 0, ?3, ?4, ?3, ?3, ?5)",
        params![p.path, folder, now(), p.fingerprint, is_outside],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Gives the picture these quick edits. False: it has others, which stay.
fn add_edits(conn: &Connection, picture: i64, edits: &SavedEdits) -> rusqlite::Result<bool> {
    let row = params![picture, edits.svg, edits.fingerprint];
    let added =
        conn.execute("INSERT OR IGNORE INTO edits (picture, svg, fingerprint) VALUES (?1, ?2, ?3)", row)?;
    Ok(added > 0
        || conn
            .prepare("SELECT 1 FROM edits WHERE picture = ?1 AND svg = ?2 AND fingerprint = ?3")?
            .exists(row)?)
}

/// The library's album at the same place, made if need be with those around it (and counted).
fn album_for(conn: &Connection, a: &Album, made: &mut usize) -> rusqlite::Result<Option<i64>> {
    if a.inside.is_none() {
        if let Called::One { id, .. } = super::album_called(conn, &a.name)? {
            return Ok(Some(id));
        }
    }
    let mut at = None;
    for name in a.inside.iter().flatten().chain([&a.name]) {
        at = match super::album_at(conn, name, at)? {
            Some(there) => Some(there),
            None => {
                let new = super::create_album_in(conn, name, at)?;
                *made += usize::from(new.is_some());
                new
            }
        };
        if at.is_none() {
            break; // no name
        }
    }
    Ok(at)
}

/// Adds the marks in `from` to the library.
pub fn import(conn: &mut Connection, from: &Path) -> Result<Imported, Error> {
    let file: File = toml::from_str(&std::fs::read_to_string(from)?)?;
    if file.apertiph_export > VERSION {
        return Err(Error::Newer(file.apertiph_export));
    }
    let (tx, wanted) = make_entries(conn, &file)?;
    let mut done = Imported::default();
    // The library's picture for each path in the file.
    let mut ids: HashMap<String, i64> = HashMap::new();
    {
        let mut by_path = tx.prepare("SELECT id FROM pictures WHERE path = ?1")?;
        let mut by_fp = tx.prepare(
            "SELECT id FROM pictures WHERE fingerprint = ?1 AND fingerprint != ''
             ORDER BY missing_since IS NOT NULL LIMIT 1",
        )?;
        for p in &file.pictures {
            let id = match by_path.query_row([&p.path], |r| r.get::<_, i64>(0)).optional()? {
                Some(id) => Some(id),
                None if !p.fingerprint.is_empty() => {
                    let id = by_fp.query_row([&p.fingerprint], |r| r.get::<_, i64>(0)).optional()?;
                    done.moved += id.is_some() as usize;
                    id
                }
                None => None,
            };
            let id = match id {
                Some(id) => {
                    done.found += 1;
                    id
                }
                None => {
                    done.missing += 1;
                    if !wanted.contains(p.path.as_str()) {
                        continue;
                    }
                    add_missing(&tx, p)?
                }
            };
            ids.insert(p.path.clone(), id);
            if p.rating > 0 {
                tx.execute("UPDATE pictures SET rating = ?2 WHERE id = ?1", params![id, p.rating.min(5)])?;
            }
            if p.favourite {
                tx.execute("UPDATE pictures SET favourite = 1 WHERE id = ?1", [id])?;
            }
            if let Some(edits) = p.edits.as_ref().filter(|e| !e.svg.is_empty()) {
                done.kept_edits += usize::from(!add_edits(&tx, id, edits)?);
            }
            for t in p.tags.iter().filter_map(|t| clean_name(t)) {
                tx.execute("INSERT OR IGNORE INTO tags (name) VALUES (?1)", [&t])?;
                tx.execute(
                    "INSERT OR IGNORE INTO picture_tags (picture, tag)
                     VALUES (?1, (SELECT id FROM tags WHERE name = ?2))",
                    params![id, t],
                )?;
            }
        }
    }
    for a in &file.albums {
        let Some(album) = album_for(&tx, a, &mut done.albums_made)? else { continue };
        for path in &a.pictures {
            let id = match ids.get(path) {
                Some(id) => Some(*id),
                None => tx
                    .query_row("SELECT id FROM pictures WHERE path = ?1", [path], |r| r.get(0))
                    .optional()?,
            };
            if let Some(id) = id {
                tx.execute(super::marks::APPEND_TO_ALBUM, params![album, id])?;
            }
        }
    }
    tx.commit()?;
    Ok(done)
}
