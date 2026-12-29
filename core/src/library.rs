//! The library: which folders Apertiph keeps track of, and what it knows about the pictures in them.
//!
//! One SQLite file. Everything in it except what only the library knows (tags, ratings,
//! favourites, albums) can be rebuilt from the folders, so a scan is always safe to run.
//!
//! - [`schema`]: the tables, and bringing an older file up to date
//! - [`scan`]: the library's folders, and finding what is in them
//! - [`views`]: what the grid and the sidebar show
//! - [`marks`]: what only the library knows: ratings, favourites, tags, albums
//! - [`albums`]: albums in albums
//! - [`outside`]: pictures outside the library's folders, which have entries of their own
//! - [`add_to_album`]: putting pictures into an album by name
//! - [`backup`] and [`Writer`], from the package `tiph`: copies of the library file, and the window's writes, off its
//!   thread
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
pub(crate) use tiph::library::{arrived_of, mtime_of};
pub use tiph::library::{begin, now};
pub use tiph::watch::is_away;
pub use tiph::writer::Writer;
pub use views::*;

use std::path::{Path, PathBuf};

use rusqlite::Connection;

/// How long a picture that disappeared is remembered, if it has no rating, tag, album or quick edits and
/// is no favourite. One that has is remembered until it comes back.
pub const KEEP_MISSING_SECS: i64 = 30 * 24 * 3600;

/// A file gone for less than this, and there again with other contents, is the same picture: some
/// programs save by deleting the old file first. After it, it is another with the same name.
pub const REWRITE_SECS: i64 = 60;

/// The tables of Apertiph's library, for all that opens it, makes backups of it or goes back to one.
pub static TABLES: tiph::library::Tables =
    tiph::library::Tables { version: schema::VERSION, upgrade: schema::upgrade };

/// Opens (and if needed creates) the library file.
pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    TABLES.open(path)
}

/// Where the library lives: `~/.local/share/apertiph/library.db`.
pub fn default_path() -> PathBuf {
    glib::user_data_dir().join("apertiph").join("library.db")
}

pub(crate) fn text(p: &Path) -> Option<&str> {
    p.to_str()
}
