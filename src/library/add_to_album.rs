//! Putting pictures into an album by name, from anywhere: `apertiph add-to-album`, D-Bus, the album
//! dialog. An album is only entries that point to pictures: nothing here copies, moves, renames or
//! deletes a file, wherever it lies (one outside the library's folders gets an entry of its own, see
//! `outside`). Files that won't last where they are aren't put in: the caller asks the user first
//! ([`Outcome::Temporary`]).
//!
//! No GTK here: it runs on its own connection, off the main thread, or in an `apertiph` with no window.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::fsx::name_of;
use crate::library::Called;
use crate::{folder, library};

/// Why pictures couldn't be put into the album. Shown to the user as it says.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", t!("albums.needs_name"))]
    NoName,
    #[error("{}", t!("add_to_album.no_pictures"))]
    NoPictures,
    #[error("{}", tn!("add_to_album.too_many", MOST_FILES))]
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
    Gone,
    #[error("{}", several(.0, .1))]
    Several(String, Vec<String>),
    #[error("{}", t!("error.library", error = .0))]
    Library(#[from] rusqlite::Error),
}

/// More at once is a mistake of the program that asks (each file outside the library's folders is
/// read a little).
const MOST_FILES: usize = 100_000;

/// Which album pictures go into.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum AlbumChoice {
    /// The user is asked.
    #[default]
    Ask,
    /// The one that this names (`library::album_called`), made if there is none.
    Called(String),
    /// A new one, in no other.
    New(String),
    /// Picked from a list.
    Picked { id: i64, name: String },
}

/// What was typed, or sent; "": ask.
impl From<&str> for AlbumChoice {
    fn from(text: &str) -> AlbumChoice {
        if text.is_empty() { AlbumChoice::Ask } else { AlbumChoice::Called(text.into()) }
    }
}

impl AlbumChoice {
    pub fn name(&self) -> String {
        match self {
            AlbumChoice::Ask => String::new(),
            AlbumChoice::Called(name) | AlbumChoice::New(name) => {
                library::clean_name(name).unwrap_or_default()
            }
            AlbumChoice::Picked { name, .. } => name.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub album: AlbumChoice,
    pub files: Vec<PathBuf>,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done {
        album: String,
        added: usize,
        /// The album, the pictures that went in (not those there already), and whether the
        /// album was made for them: for Undo.
        album_id: i64,
        new: Vec<PathBuf>,
        made: bool,
    },
    /// These lie where files don't last. Nothing was put in.
    Temporary(Vec<PathBuf>),
}

/// Why a name isn't enough: `ways` lead to albums that have it.
pub fn several(name: &str, ways: &[String]) -> String {
    t!("albums.several", name = name, albums = ways.join(", "))
}

/// Err if several albums are called so.
pub fn is_clear(conn: &Connection, text: &str) -> Result<(), Error> {
    match library::album_called(conn, text)? {
        Called::Several(ways) => Err(Error::Several(text.into(), ways)),
        _ => Ok(()),
    }
}

/// The album that pictures go into, its name, and whether it was made for them.
pub fn find_or_make(conn: &Connection, album: &AlbumChoice) -> Result<(i64, String, bool), Error> {
    let made = match album {
        AlbumChoice::Ask => return Err(Error::NoName),
        AlbumChoice::Picked { id, .. } => {
            let (name, _) = library::album_and_parent(conn, *id)?.ok_or(Error::Gone)?;
            return Ok((*id, name, false));
        }
        AlbumChoice::New(name) => library::create_album_in(conn, name, None)?.map(|id| (id, album.name())),
        AlbumChoice::Called(text) => match library::album_called(conn, text)? {
            Called::One { id, name } => return Ok((id, name, false)),
            Called::Several(ways) => return Err(Error::Several(text.clone(), ways)),
            Called::None => library::create_album_called(conn, text)?,
        },
    };
    let (id, name) = made.ok_or(Error::NameTaken)?;
    Ok((id, name, true))
}

/// Opens the library file and does what `plan` says: for a thread of its own.
pub fn run_in_default_library(plan: &Plan) -> Result<Outcome, Error> {
    run(&library::open(&library::default_path())?, plan, &library::temporary_places())
}

/// Does what `plan` says: all of it, or nothing.
pub fn run(conn: &Connection, plan: &Plan, temporary: &[PathBuf]) -> Result<Outcome, Error> {
    if plan.album.name().is_empty() {
        return Err(Error::NoName);
    }
    if plan.files.is_empty() {
        return Err(Error::NoPictures);
    }
    if plan.files.len() > MOST_FILES {
        return Err(Error::TooMany);
    }
    let roots = library::roots(conn)?;
    let mut paths = vec![];
    let mut wont_last = vec![];
    let mut given = HashSet::new();
    for f in &plan.files {
        let path = match checked(&roots, f, temporary) {
            Ok(path) => library::known_elsewhere(conn, &path)?.unwrap_or(path),
            Err(Error::Temporary(path)) => {
                wont_last.push(path.clone());
                path
            }
            Err(e) => return Err(e),
        };
        if given.insert(path.clone()) {
            paths.push(path);
        }
    }
    if !wont_last.is_empty() {
        // (Before the user is asked where to save them.)
        if let AlbumChoice::Called(text) = &plan.album {
            is_clear(conn, text)?;
        }
        return Ok(Outcome::Temporary(wont_last));
    }
    // Those the library doesn't know (just saved, or outside its folders): now.
    let tx = library::make_entries(conn, &paths)?;
    for p in &paths {
        if !library::known(&tx, p)? {
            return Err(Error::Unreadable(p.clone()));
        }
    }
    let (id, album, made) = find_or_make(&tx, &plan.album)?;
    let new = library::append_to_album(&tx, id, &paths)?;
    tx.commit()?;
    Ok(Outcome::Done { album, added: new.len(), album_id: id, new, made })
}

/// The path the library has, or will have, for the picture's file at `given`; or why it can't.
pub fn place_of(
    conn: &Connection,
    given: &Path,
    temporary: &[PathBuf],
) -> rusqlite::Result<Result<PathBuf, Error>> {
    Ok(match checked(&library::roots(conn)?, given, temporary) {
        Ok(path) => Ok(library::known_elsewhere(conn, &path)?.unwrap_or(path)),
        error => error,
    })
}

fn checked(roots: &[PathBuf], given: &Path, temporary: &[PathBuf]) -> Result<PathBuf, Error> {
    // (Only a file: a device or a pipe isn't opened.)
    if !given.is_file() {
        return Err(Error::NotAFile(given.into()));
    }
    if !folder::is_picture(given) {
        return Err(Error::NotAPicture(given.into()));
    }
    // As the library spells it, else the file itself, not a link to it: the entry is the file's.
    let in_library = library::path_in(roots, given);
    let is_outside = in_library.is_none();
    let path = match in_library {
        Some(path) => path,
        None => given.canonicalize().map_err(|_| Error::NotAFile(given.into()))?,
    };
    if path.to_str().is_none() {
        return Err(Error::NameNotText(path));
    }
    if is_outside && library::is_temporary(temporary, &path) {
        return Err(Error::Temporary(path));
    }
    Ok(path)
}

/// What `Done` says to the user.
pub fn done_text(album: &str, added: usize, given: usize) -> String {
    match (added, given) {
        (0, 1) => t!("add_to_album.already_one", album = album),
        (0, _) => t!("add_to_album.already_all", album = album),
        (n, _) => tn!("add_to_album.added", n, album = album),
    }
}
