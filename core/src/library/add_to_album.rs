//! Puts pictures into an album by the album's name. The command `apertiph add-to-album`, D-Bus and the
//! album dialog all use this.
//!
//! An album is only entries that point to pictures. Nothing here copies, moves, renames or deletes a file,
//! wherever it lies. A picture outside the library's folders gets an entry of its own (see `outside`).
//! Files in a temporary folder aren't put in: the caller asks the user first
//! ([`AddToAlbumResult::Temporary`]).
//!
//! No GTK here: it runs on a connection of its own, off the main thread, or in an `apertiph` without a
//! window.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::fsx::name_of;
use crate::library::AlbumMatch;
use crate::{folder, library};

/// Why pictures couldn't be put into the album. The user sees this text as it is.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", t!("albums.needs_name"))]
    NoName,
    #[error("{}", t!("add_to_album.no_pictures"))]
    NoPictures,
    #[error("{}", tn!("add_to_album.too_many", MAX_FILES))]
    TooMany,
    #[error("{}", t!("add_to_album.temporary", name = name_of(.0)))]
    Temporary(PathBuf),
    #[error("{}", t!("error.not_a_file", name = .0.display()))]
    NotAFile(PathBuf),
    #[error("{}", t!("add_to_album.not_a_picture", name = name_of(.0)))]
    NotAPicture(PathBuf),
    #[error("{}", t!("add_to_album.name_not_text", name = name_of(.0)))]
    NameNotText(PathBuf),
    #[error("{}", t!("add_to_album.unreadable", name = name_of(.0)))]
    Unreadable(PathBuf),
    #[error("{}", t!("add_to_album.name_taken"))]
    NameTaken,
    #[error("{}", t!("albums.gone"))]
    AlbumGone,
    #[error("{}", ambiguous_name_text(.0, .1))]
    AmbiguousName(String, Vec<String>),
    #[error("{}", t!("error.library", error = .0))]
    Library(#[from] rusqlite::Error),
}

/// More files than this at once is a mistake in the program that asks. (Apertiph reads a part of each file
/// outside the library's folders, so very many would take long.)
const MAX_FILES: usize = 100_000;

/// The album that pictures go into.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum AlbumChoice {
    /// The user is asked.
    #[default]
    AskUser,
    /// The album that this name means (`library::find_album_by_name`). It is made if there is none.
    ByName(String),
    /// A new album, not in any other.
    New(String),
    /// Picked from a list.
    Picked { id: i64, name: String },
}

/// From what was typed or sent. An empty text means: ask the user.
impl From<&str> for AlbumChoice {
    fn from(text: &str) -> AlbumChoice {
        if text.is_empty() { AlbumChoice::AskUser } else { AlbumChoice::ByName(text.into()) }
    }
}

impl AlbumChoice {
    pub fn name(&self) -> String {
        match self {
            AlbumChoice::AskUser => String::new(),
            AlbumChoice::ByName(name) | AlbumChoice::New(name) => {
                library::clean_name(name).unwrap_or_default()
            }
            AlbumChoice::Picked { name, .. } => name.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AddToAlbumPlan {
    pub album: AlbumChoice,
    pub files: Vec<PathBuf>,
}

#[derive(Debug, PartialEq)]
pub enum AddToAlbumResult {
    Added {
        album_name: String,
        added_count: usize,
        /// For Undo: the album, the pictures that were added (not those that were in it already), and whether
        /// the album was made for them.
        album_id: i64,
        added_pictures: Vec<PathBuf>,
        is_new_album: bool,
    },
    /// These files lie in temporary folders. No picture was added.
    Temporary(Vec<PathBuf>),
}

/// Says that several albums have this name. `full_names` are theirs.
pub fn ambiguous_name_text(name: &str, full_names: &[String]) -> String {
    t!("albums.several", name = name, albums = full_names.join(", "))
}

/// An error if several albums have this name.
pub fn check_name_is_unambiguous(conn: &Connection, typed_name: &str) -> Result<(), Error> {
    match library::find_album_by_name(conn, typed_name)? {
        AlbumMatch::Several(full_names) => Err(Error::AmbiguousName(typed_name.into(), full_names)),
        _ => Ok(()),
    }
}

/// The album that pictures go into, its name, and whether it was made for them.
pub fn find_or_make_album(conn: &Connection, album: &AlbumChoice) -> Result<(i64, String, bool), Error> {
    let made_album = match album {
        AlbumChoice::AskUser => return Err(Error::NoName),
        AlbumChoice::Picked { id, .. } => {
            let (name, _) = library::album_and_parent(conn, *id)?.ok_or(Error::AlbumGone)?;
            return Ok((*id, name, false));
        }
        AlbumChoice::New(name) => library::create_album_in(conn, name, None)?.map(|id| (id, album.name())),
        AlbumChoice::ByName(typed_name) => match library::find_album_by_name(conn, typed_name)? {
            AlbumMatch::Single { id, name } => return Ok((id, name, false)),
            AlbumMatch::Several(full_names) => {
                return Err(Error::AmbiguousName(typed_name.clone(), full_names));
            }
            AlbumMatch::None => library::create_album_by_full_name(conn, typed_name)?,
        },
    };
    let (id, name) = made_album.ok_or(Error::NameTaken)?;
    Ok((id, name, true))
}

/// Opens the library file and does what `plan` says: for a thread of its own.
pub fn add_in_default_library(plan: &AddToAlbumPlan) -> Result<AddToAlbumResult, Error> {
    add_pictures(&library::open(&library::default_path())?, plan, &library::temporary_folders())
}

/// Does what `plan` says: all of it, or nothing.
pub fn add_pictures(
    conn: &Connection,
    plan: &AddToAlbumPlan,
    temporary_folders: &[PathBuf],
) -> Result<AddToAlbumResult, Error> {
    if plan.album.name().is_empty() {
        return Err(Error::NoName);
    }
    if plan.files.is_empty() {
        return Err(Error::NoPictures);
    }
    if plan.files.len() > MAX_FILES {
        return Err(Error::TooMany);
    }
    let roots = library::roots(conn)?;
    let mut paths = vec![];
    let mut temporary_files = vec![];
    let mut seen_paths = HashSet::new();
    for file in &plan.files {
        let path = match checked_path(&roots, file, temporary_folders) {
            Ok(path) => library::other_library_path(conn, &path)?.unwrap_or(path),
            Err(Error::Temporary(path)) => {
                temporary_files.push(path.clone());
                path
            }
            Err(e) => return Err(e),
        };
        if seen_paths.insert(path.clone()) {
            paths.push(path);
        }
    }
    if !temporary_files.is_empty() {
        // (An unclear album name is reported now, before the user is asked where to save the files.)
        if let AlbumChoice::ByName(typed_name) = &plan.album {
            check_name_is_unambiguous(conn, typed_name)?;
        }
        return Ok(AddToAlbumResult::Temporary(temporary_files));
    }
    // Pictures that the library doesn't have yet (just saved, or outside its folders) get their entries now.
    let tx = library::make_entries(conn, &paths)?;
    for path in &paths {
        if !library::is_in_library(&tx, path)? {
            return Err(Error::Unreadable(path.clone()));
        }
    }
    let (id, album_name, is_new_album) = find_or_make_album(&tx, &plan.album)?;
    let added_pictures = library::append_to_album(&tx, id, &paths)?;
    tx.commit()?;
    Ok(AddToAlbumResult::Added {
        album_name,
        added_count: added_pictures.len(),
        album_id: id,
        added_pictures,
        is_new_album,
    })
}

/// The path that the library's entry for the file at `given_path` has, or will have. An error if it can't
/// have one.
pub fn entry_path(
    conn: &Connection,
    given_path: &Path,
    temporary_folders: &[PathBuf],
) -> rusqlite::Result<Result<PathBuf, Error>> {
    Ok(match checked_path(&library::roots(conn)?, given_path, temporary_folders) {
        Ok(path) => Ok(library::other_library_path(conn, &path)?.unwrap_or(path)),
        error => error,
    })
}

fn checked_path(
    roots: &[PathBuf],
    given_path: &Path,
    temporary_folders: &[PathBuf],
) -> Result<PathBuf, Error> {
    // (Only a file: a device or a pipe isn't opened.)
    if !given_path.is_file() {
        return Err(Error::NotAFile(given_path.into()));
    }
    if !folder::is_picture(given_path) {
        return Err(Error::NotAPicture(given_path.into()));
    }
    // The path as the library has it. Outside the library, the path of the file itself, not of a link to it.
    let library_path = library::path_in_library(roots, given_path);
    let is_outside = library_path.is_none();
    let path = match library_path {
        Some(path) => path,
        None => given_path.canonicalize().map_err(|_| Error::NotAFile(given_path.into()))?,
    };
    if path.to_str().is_none() {
        return Err(Error::NameNotText(path));
    }
    if is_outside && library::is_in_temporary_folder(temporary_folders, &path) {
        return Err(Error::Temporary(path));
    }
    Ok(path)
}

/// What to tell the user after `Added`.
pub fn added_text(album_name: &str, added_count: usize, given_count: usize) -> String {
    match (added_count, given_count) {
        (0, 1) => t!("add_to_album.already_one", album = album_name),
        (0, _) => t!("add_to_album.already_all", album = album_name),
        (count, _) => tn!("add_to_album.added", count, album = album_name),
    }
}
