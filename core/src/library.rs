//! The library: which folders Apertiph keeps track of, and what it knows about the pictures in them.
//!
//! One SQLite file. A scan is always safe to run: everything in the file can be rebuilt from the folders,
//! except what only the library knows (tags, ratings, favourites, albums, quick edits).
//!
//! - [`schema`]: the tables, and bringing an older file up to date
//! - [`scan`]: the library's folders, and finding what is in them
//! - [`views`]: what the grid and the sidebar show
//! - [`marks`]: what only the library knows: ratings, favourites, tags, albums
//! - [`albums`]: albums in albums
//! - [`outside`]: pictures outside the library's folders, which have entries of their own
//! - [`add_to_album`]: putting pictures into an album by name
//! - [`backup`] and [`Writer`], from the package `tiph`: copies of the library file, and the thread that
//!   makes the window's changes to it
//!
//! All of them work on a [`Connection`] and know nothing of GTK; callers use them as
//! `library::…` (everything public is re-exported here).

pub mod add_to_album;
#[cfg(test)]
mod album_tests;
mod albums;
#[cfg(test)]
mod database_page_tests;
mod marks;
mod outside;
mod scan;
mod schema;
#[cfg(test)]
mod tests;
pub mod transfer;
mod views;

pub use albums::*;
pub use marks::*;
pub use outside::*;
pub use scan::*;
pub use tiph::backup;
pub(crate) use tiph::library::{arrival_secs, mtime_of};
pub use tiph::library::{begin_transaction, now};
pub use tiph::watch::is_away;
pub use tiph::writer::Writer;
pub use views::*;

use std::path::{Path, PathBuf};

use rusqlite::Connection;

/// How long a missing picture is remembered, if nobody has given it anything: no rating, tag, album or
/// quick edits, and not a favourite. A picture that has any of these is remembered until it comes back.
pub const KEEP_MISSING_SECS: i64 = 30 * 24 * 3600;

/// If a file is gone for less than this and then there again with other contents, it counts as the same
/// picture: some programs save by deleting the old file first. After longer, it counts as another picture
/// with the same name.
pub const MAX_REWRITE_GAP_SECS: i64 = 60;

/// The tables of Apertiph's library, for all that opens it, makes backups of it or goes back to one.
pub static TABLES: tiph::library::Tables =
    tiph::library::Tables { version: schema::SCHEMA_VERSION, upgrade: schema::upgrade };

/// Opens (and if needed creates) the library file.
pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    TABLES.open(path)
}

/// Where the library lives: `~/.local/share/apertiph/library.db`.
pub fn default_path() -> PathBuf {
    glib::user_data_dir().join("apertiph").join("library.db")
}

pub(crate) fn path_as_text(path: &Path) -> Option<&str> {
    path.to_str()
}
