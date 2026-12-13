//! Export and import of what only the library knows (ratings, favourites, tags, albums), as one
//! TOML file: to keep it, or to bring it into another library. Pictures are found by their path,
//! else by their fingerprint (moved since).
//!
//! Importing adds: tags and album places are added, a rating or favourite in the file is set;
//! nothing in the library is taken away.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{clean_name, now};

/// The file's version; an import reads this one and older.
const VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Db(#[from] rusqlite::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("the file isn't a Snaps export: {0}")]
    Read(#[from] toml::de::Error),
    #[error("{0}")]
    Write(#[from] toml::ser::Error),
    #[error("the file is from a newer Snaps (version {0})")]
    Newer(u32),
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct File {
    snaps_export: u32,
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
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct Album {
    name: String,
    /// Where pictures from outside the library are copied or moved for this album.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<String>,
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
        snaps_export: VERSION,
        exported: gtk::glib::DateTime::now_local()
            .and_then(|t| t.format_iso8601())
            .map(|s| s.to_string())
            .unwrap_or_default(),
        ..File::default()
    };
    // Every picture with a mark or in an album.
    let mut st = conn.prepare(
        "SELECT id, path, COALESCE(fingerprint, ''), rating, favourite FROM pictures p
         WHERE rating > 0 OR favourite
            OR EXISTS (SELECT 1 FROM picture_tags WHERE picture = p.id)
            OR EXISTS (SELECT 1 FROM album_pictures WHERE picture = p.id)
         ORDER BY path",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
            r.get(4)?,
        ))
    })?;
    let mut tags_of = conn.prepare(
        "SELECT t.name FROM tags t JOIN picture_tags pt ON pt.tag = t.id WHERE pt.picture = ?1
         ORDER BY t.name COLLATE NOCASE",
    )?;
    for row in rows {
        let (id, path, fingerprint, rating, favourite) = row?;
        let tags = tags_of.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        file.pictures.push(Picture { path, fingerprint, rating: rating as u8, favourite, tags });
    }
    let mut st = conn.prepare("SELECT id, name, folder FROM albums ORDER BY name COLLATE NOCASE")?;
    let albums: Vec<(i64, String, Option<String>)> =
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut in_album = conn.prepare(
        "SELECT p.path FROM album_pictures ap JOIN pictures p ON p.id = ap.picture
         WHERE ap.album = ?1 ORDER BY ap.position",
    )?;
    for (id, name, folder) in albums {
        let pictures = in_album.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        file.albums.push(Album { name, folder, pictures });
    }
    let done = Exported { pictures: file.pictures.len(), albums: file.albums.len() };
    let text = format!(
        "# What Snaps' library knows about these pictures: ratings, favourites, tags, albums.\n\
         # Import it again in Snaps (Import Library… in the menu, or `snaps import FILE`).\n\n{}",
        toml::to_string(&file)?
    );
    // Whole or not at all.
    let tmp = to.with_extension("snaps-export-tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, to)?;
    Ok(done)
}

impl Exported {
    pub fn text(&self, to: &Path) -> String {
        format!(
            "Exported {} and {} to {}",
            count(self.pictures, "picture"),
            count(self.albums, "album"),
            to.display()
        )
    }
}

fn count(n: usize, what: &str) -> String {
    if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") }
}

/// What an import did.
#[derive(Debug, Default, PartialEq)]
pub struct Imported {
    /// Pictures found (by path or fingerprint), and of those found by fingerprint.
    pub found: usize,
    pub moved: usize,
    /// Pictures in the file the library doesn't have.
    pub missing: usize,
    pub albums_made: usize,
}

impl Imported {
    pub fn text(&self) -> String {
        let mut t = format!("Imported the marks of {}", count(self.found, "picture"));
        if self.moved > 0 {
            t.push_str(&format!(" ({} found where they had moved)", self.moved));
        }
        if self.albums_made > 0 {
            t.push_str(&format!(", {} made", count(self.albums_made, "album")));
        }
        if self.missing > 0 {
            t.push_str(&format!("; {} not in this library", count(self.missing, "picture")));
        }
        t
    }
}

/// Runs `f` on a connection of its own to the user's library (off the main thread).
pub fn in_default_library<T>(f: impl FnOnce(&mut Connection) -> Result<T, Error>) -> Result<T, Error> {
    let mut conn = super::open(&super::default_path())?;
    f(&mut conn)
}

/// Adds the marks in `from` to the library.
pub fn import(conn: &mut Connection, from: &Path) -> Result<Imported, Error> {
    let file: File = toml::from_str(&std::fs::read_to_string(from)?)?;
    if file.snaps_export > VERSION {
        return Err(Error::Newer(file.snaps_export));
    }
    let tx = conn.transaction()?;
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
            let Some(id) = id else {
                done.missing += 1;
                continue;
            };
            done.found += 1;
            ids.insert(p.path.clone(), id);
            if p.rating > 0 {
                tx.execute("UPDATE pictures SET rating = ?2 WHERE id = ?1", params![id, p.rating.min(5)])?;
            }
            if p.favourite {
                tx.execute("UPDATE pictures SET favourite = 1 WHERE id = ?1", [id])?;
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
        let Some(name) = clean_name(&a.name) else { continue };
        let album: i64 =
            match tx.query_row("SELECT id FROM albums WHERE name = ?1", [&name], |r| r.get(0)).optional()? {
                Some(id) => id,
                None => {
                    tx.execute(
                        "INSERT INTO albums (name, created, folder) VALUES (?1, ?2, ?3)",
                        params![name, now(), a.folder],
                    )?;
                    done.albums_made += 1;
                    tx.last_insert_rowid()
                }
            };
        for path in &a.pictures {
            let id = match ids.get(path) {
                Some(id) => Some(*id),
                None => tx
                    .query_row("SELECT id FROM pictures WHERE path = ?1", [path], |r| r.get(0))
                    .optional()?,
            };
            if let Some(id) = id {
                tx.execute(
                    "INSERT OR IGNORE INTO album_pictures (album, picture, position)
                     VALUES (?1, ?2, (SELECT COALESCE(MAX(position), 0) + 1 FROM album_pictures WHERE album = ?1))",
                    params![album, id],
                )?;
            }
        }
    }
    tx.commit()?;
    Ok(done)
}
