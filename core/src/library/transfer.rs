//! Export and import of what only the library knows (ratings, favourites, tags, albums, quick edits), as
//! one TOML file: to keep it, or to bring it into another library. An import finds a picture by its path,
//! or, if it was moved since, by its fingerprint.
//!
//! An import only adds. It adds tags and pictures in albums, and sets the ratings and favourites that the
//! file has. It takes nothing away, and a picture that already has quick edits keeps them. If the library
//! doesn't have a picture of the file, and it is in an album or was outside the library's folders, it gets
//! an entry of its own, marked as missing if its file isn't there.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{AlbumMatch, SavedEdits, clean_name, now};

/// The version of the export file's format. An import reads this one and older ones.
const EXPORT_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Library(#[from] rusqlite::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{}", t!("transfer.not_export", error = .0))]
    NotAnExport(#[from] toml::de::Error),
    #[error("{0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("{}", t!("transfer.newer", version = .0))]
    NewerVersion(u32),
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct ExportFile {
    // (The alias is its name from when Apertiph was called Snaps.)
    #[serde(rename = "apertiph_export", alias = "snaps_export")]
    version: u32,
    #[serde(default, rename = "exported")]
    exported_at: String,
    #[serde(default, rename = "picture")]
    pictures: Vec<ExportedPicture>,
    #[serde(default, rename = "album")]
    albums: Vec<ExportedAlbum>,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct ExportedPicture {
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
    /// Apertiph put its file in the trash. Its albums then don't show it as missing.
    #[serde(default, skip_serializing_if = "is_false")]
    trashed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    edits: Option<SavedEdits>,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct ExportedAlbum {
    name: String,
    /// The names of the albums that contain it, from the outermost. None: the file is from an Apertiph that
    /// had no sub-albums, where each name was unique.
    #[serde(default, rename = "in")]
    outer_albums: Option<Vec<String>>,
    /// Its pictures' paths, in the album's order.
    #[serde(default)]
    pictures: Vec<String>,
}

fn is_zero(value: &u8) -> bool {
    *value == 0
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// How much an export wrote.
#[derive(Debug, Default, PartialEq)]
pub struct ExportCounts {
    pub pictures: usize,
    pub albums: usize,
}

/// Writes the library's marks to `to`.
pub fn export(conn: &Connection, to: &Path) -> Result<ExportCounts, Error> {
    let mut export_file = ExportFile {
        version: EXPORT_VERSION,
        exported_at: glib::DateTime::now_local()
            .and_then(|now| now.format_iso8601())
            .map(|text| text.to_string())
            .unwrap_or_default(),
        ..ExportFile::default()
    };
    // Every picture with a mark or quick edits, or in an album.
    let mut statement = conn.prepare(
        "SELECT id, path, COALESCE(p.fingerprint, ''), rating, favourite, outside, e.svg, e.fingerprint, trashed
         FROM pictures p LEFT JOIN edits e ON e.picture = p.id
         WHERE e.picture IS NOT NULL OR rating > 0 OR favourite
            OR EXISTS (SELECT 1 FROM picture_tags WHERE picture = p.id)
            OR EXISTS (SELECT 1 FROM album_pictures WHERE picture = p.id)
         ORDER BY path",
    )?;
    let rows = statement.query_map([], |row| {
        let edits = row.get::<_, Option<_>>(6)?.zip(row.get(7)?);
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
            row.get(4)?,
            row.get(5)?,
            edits.map(|(svg, fingerprint)| SavedEdits { svg, fingerprint }),
            row.get(8)?,
        ))
    })?;
    let mut tags_statement = conn.prepare(
        "SELECT t.name FROM tags t JOIN picture_tags pt ON pt.tag = t.id WHERE pt.picture = ?1
         ORDER BY t.name COLLATE NOCASE",
    )?;
    for row in rows {
        let (id, path, fingerprint, rating, favourite, outside, edits, trashed) = row?;
        let tags = tags_statement.query_map([id], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
        export_file.pictures.push(ExportedPicture {
            path,
            fingerprint,
            rating: rating as u8,
            favourite,
            tags,
            outside,
            trashed,
            edits,
        });
    }
    let mut pictures_statement = conn.prepare(
        "SELECT p.path FROM album_pictures ap JOIN pictures p ON p.id = ap.picture
         WHERE ap.album = ?1 ORDER BY ap.position",
    )?;
    for mut album in super::flat_album_list(&super::album_tree_without_counts(conn)?, None) {
        let name = album.names.pop().unwrap_or_default();
        let pictures =
            pictures_statement.query_map([album.id], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
        export_file.albums.push(ExportedAlbum { name, outer_albums: Some(album.names), pictures });
    }
    let counts = ExportCounts { pictures: export_file.pictures.len(), albums: export_file.albums.len() };
    let text = format!(
        "# What Apertiph's library knows about these pictures: ratings, favourites, tags, albums, edits.\n\
         # Import it again in Apertiph (Import Library… in the menu, or `apertiph import FILE`).\n\n{}",
        toml::to_string(&export_file)?
    );
    // The file is written completely, or not at all.
    crate::fsx::write_atomic(to, text.as_bytes())?;
    Ok(counts)
}

impl ExportCounts {
    pub fn summary_text(&self, to: &Path) -> String {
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
pub struct ImportCounts {
    /// Pictures found by path or fingerprint. `moved` are those found by fingerprint.
    pub found: usize,
    pub moved: usize,
    /// Pictures in the file that aren't here, also those that got an entry marked as missing.
    pub missing: usize,
    pub albums_made: usize,
    /// Pictures that have other quick edits here than in the file, and keep them.
    pub kept_edits: usize,
}

impl ImportCounts {
    pub fn summary_text(&self) -> String {
        let mut text = t!("transfer.imported", pictures = tn!("count.pictures", self.found));
        if self.moved > 0 {
            text = t!("transfer.and_moved", text = text, more = tn!("transfer.moved", self.moved));
        }
        if self.albums_made > 0 {
            text =
                t!("transfer.and_albums", text = text, more = tn!("transfer.albums_made", self.albums_made));
        }
        if self.missing > 0 {
            text = t!("transfer.and_missing", text = text, more = tn!("transfer.missing", self.missing));
        }
        if self.kept_edits > 0 {
            text = t!(
                "transfer.and_kept_edits",
                text = text,
                more = tn!("transfer.kept_edits", self.kept_edits)
            );
        }
        text
    }
}

/// Runs `action` with a new connection to the user's library. Call it off the main thread.
pub fn with_default_library<T>(action: impl FnOnce(&mut Connection) -> Result<T, Error>) -> Result<T, Error> {
    let mut conn = super::open(&super::default_path())?;
    action(&mut conn)
}

impl ExportedPicture {
    /// The fingerprint to find the picture by where it has another path. None ("") for one in the trash: a file with
    /// the same contents is then a copy that was kept, with marks of its own.
    fn fingerprint_to_match(&self) -> &str {
        if self.trashed { "" } else { &self.fingerprint }
    }
}

/// The paths of the pictures that need an entry even where no scan looks: those in an album, and those that
/// were outside the library's folders. Those whose files are here get their entries now, in the transaction
/// that the rest of the import uses.
fn make_needed_entries<'c, 'f>(
    conn: &'c Connection,
    export_file: &'f ExportFile,
) -> rusqlite::Result<(rusqlite::Transaction<'c>, HashSet<&'f str>)> {
    let mut needed_paths: HashSet<&str> =
        export_file.albums.iter().flat_map(|album| &album.pictures).map(|path| &**path).collect();
    needed_paths
        .extend(export_file.pictures.iter().filter(|picture| picture.outside).map(|picture| &*picture.path));
    needed_paths.retain(|path| Path::new(path).is_absolute());
    let mut known_statement = conn.prepare(
        "SELECT 1 FROM pictures WHERE path = ?1 OR fingerprint = ?2 AND ?2 != '' AND missing_since IS NULL",
    )?;
    let mut new_paths = vec![];
    for picture in export_file.pictures.iter().filter(|picture| needed_paths.contains(&*picture.path)) {
        if !known_statement.exists([&picture.path, picture.fingerprint_to_match()])? {
            new_paths.push(PathBuf::from(&picture.path));
        }
    }
    Ok((super::make_entries(conn, &new_paths)?, needed_paths))
}

/// Adds an entry for a picture whose file isn't here. (If the file comes later, a scan finds it by its
/// fingerprint.)
fn add_missing_picture(conn: &Connection, picture: &ExportedPicture) -> rusqlite::Result<i64> {
    let folder = Path::new(&picture.path).parent().and_then(super::path_as_text).unwrap_or_default();
    let missing_since = if picture.trashed { super::marks::missing_since_when_removed() } else { now() };
    let is_outside = !super::is_in_scanned_folder(&super::roots(conn)?, Path::new(&picture.path));
    conn.execute(
        "INSERT INTO pictures (path, folder, size, mtime, fingerprint, added, missing_since, outside, trashed)
         VALUES (?1, ?2, 0, ?3, ?4, ?3, ?5, ?6, ?7)",
        params![picture.path, folder, now(), picture.fingerprint, missing_since, is_outside, picture.trashed],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Gives the picture these quick edits. Returns false if it has others: then it keeps those.
fn add_edits(conn: &Connection, picture: i64, edits: &SavedEdits) -> rusqlite::Result<bool> {
    let row = params![picture, edits.svg, edits.fingerprint];
    let added_count =
        conn.execute("INSERT OR IGNORE INTO edits (picture, svg, fingerprint) VALUES (?1, ?2, ?3)", row)?;
    Ok(added_count > 0
        || conn
            .prepare("SELECT 1 FROM edits WHERE picture = ?1 AND svg = ?2 AND fingerprint = ?3")?
            .exists(row)?)
}

/// The library's album with the same full name. If there is none, it is made, and so are the missing albums
/// that contain it; `made_count` goes up by one for each.
fn find_or_make_album(
    conn: &Connection,
    album: &ExportedAlbum,
    made_count: &mut usize,
) -> rusqlite::Result<Option<i64>> {
    if album.outer_albums.is_none() {
        if let AlbumMatch::Single { id, .. } = super::find_album_by_name(conn, &album.name)? {
            return Ok(Some(id));
        }
    }
    let mut parent = None;
    for name in album.outer_albums.iter().flatten().chain([&album.name]) {
        parent = match super::album_in_parent(conn, name, parent)? {
            Some(existing) => Some(existing),
            None => {
                let new_album = super::create_album_in(conn, name, parent)?;
                *made_count += usize::from(new_album.is_some());
                new_album
            }
        };
        if parent.is_none() {
            break; // no name
        }
    }
    Ok(parent)
}

/// Adds the marks in `from` to the library.
pub fn import(conn: &mut Connection, from: &Path) -> Result<ImportCounts, Error> {
    let export_file: ExportFile = toml::from_str(&std::fs::read_to_string(from)?)?;
    if export_file.version > EXPORT_VERSION {
        return Err(Error::NewerVersion(export_file.version));
    }
    let (tx, needed_paths) = make_needed_entries(conn, &export_file)?;
    let mut counts = ImportCounts::default();
    // The library's picture for each path in the file.
    let mut ids_by_path: HashMap<String, i64> = HashMap::new();
    {
        let mut by_path = tx.prepare("SELECT id FROM pictures WHERE path = ?1")?;
        let mut by_fingerprint = tx.prepare(
            "SELECT id FROM pictures WHERE fingerprint = ?1 AND fingerprint != ''
             ORDER BY missing_since IS NOT NULL LIMIT 1",
        )?;
        for picture in &export_file.pictures {
            let id = match by_path.query_row([&picture.path], |row| row.get::<_, i64>(0)).optional()? {
                Some(id) => Some(id),
                None if !picture.fingerprint_to_match().is_empty() => {
                    let id = by_fingerprint
                        .query_row([picture.fingerprint_to_match()], |row| row.get::<_, i64>(0))
                        .optional()?;
                    counts.moved += id.is_some() as usize;
                    id
                }
                None => None,
            };
            let id = match id {
                Some(id) => {
                    counts.found += 1;
                    id
                }
                None => {
                    counts.missing += 1;
                    if !needed_paths.contains(picture.path.as_str()) {
                        continue;
                    }
                    add_missing_picture(&tx, picture)?
                }
            };
            ids_by_path.insert(picture.path.clone(), id);
            if picture.trashed {
                tx.execute(
                    "UPDATE pictures SET trashed = 1 WHERE id = ?1 AND missing_since IS NOT NULL",
                    [id],
                )?;
            }
            if picture.rating > 0 {
                tx.execute(
                    "UPDATE pictures SET rating = ?2 WHERE id = ?1",
                    params![id, picture.rating.min(5)],
                )?;
            }
            if picture.favourite {
                tx.execute("UPDATE pictures SET favourite = 1 WHERE id = ?1", [id])?;
            }
            if let Some(edits) = picture.edits.as_ref().filter(|edits| !edits.svg.is_empty()) {
                counts.kept_edits += usize::from(!add_edits(&tx, id, edits)?);
            }
            for tag in picture.tags.iter().filter_map(|tag| clean_name(tag)) {
                tx.execute("INSERT OR IGNORE INTO tags (name) VALUES (?1)", [&tag])?;
                tx.execute(
                    "INSERT OR IGNORE INTO picture_tags (picture, tag)
                     VALUES (?1, (SELECT id FROM tags WHERE name = ?2))",
                    params![id, tag],
                )?;
            }
        }
    }
    for exported_album in &export_file.albums {
        let Some(album_id) = find_or_make_album(&tx, exported_album, &mut counts.albums_made)? else {
            continue;
        };
        for path in &exported_album.pictures {
            let id = match ids_by_path.get(path) {
                Some(id) => Some(*id),
                None => tx
                    .query_row("SELECT id FROM pictures WHERE path = ?1", [path], |row| row.get(0))
                    .optional()?,
            };
            if let Some(id) = id {
                tx.execute(super::marks::APPEND_TO_ALBUM_SQL, params![album_id, id])?;
            }
        }
    }
    tx.commit()?;
    Ok(counts)
}
