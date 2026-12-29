//! The library: which folders Apertiph keeps track of, and what it knows about the pictures in them.
//!
//! One SQLite file. Everything in it except what only the library knows (tags, ratings,
//! favourites, albums) can be rebuilt from the folders, so a scan is always safe to run.
//!
//! - [`schema`]: the tables, and bringing an older file up to date
//! - [`scan`]: the library's folders, and finding what is in them
//! - [`views`]: what the grid and the sidebar show
//! - [`writer`]: the window's writes, off its thread
//! - [`marks`]: what only the library knows: ratings, favourites, tags, albums
//! - [`albums`]: albums in albums
//! - [`outside`]: pictures outside the library's folders, which have entries of their own
//! - [`add_to_album`]: putting pictures into an album by name
//! - [`backup`]: copies of the library file
//!
//! All of them work on a [`Connection`] and know nothing of GTK; callers use them as
//! `library::…` (everything public is re-exported here).

pub mod add_to_album;
#[cfg(test)]
mod album_tests;
mod albums;
pub mod backup;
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
mod writer;

pub use albums::*;
pub use marks::*;
pub use outside::*;
pub use scan::*;
pub use views::*;
pub use writer::Writer;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, Transaction, TransactionBehavior};

/// How long a picture that disappeared is remembered, if it has no rating, tag, album or quick edits and
/// is no favourite. One that has is remembered until it comes back.
pub const KEEP_MISSING_SECS: i64 = 30 * 24 * 3600;

/// A file gone for less than this, and there again with other contents, is the same picture: some
/// programs save by deleting the old file first. After it, it is another with the same name.
pub const REWRITE_SECS: i64 = 60;

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// When the file came to this computer: its creation time on disk (a copy or a download is new
/// then), else its date; never later than now. What "Recently Added" goes by: a folder added to
/// the library brings its old pictures in as old.
pub(crate) fn arrived_of(meta: &std::fs::Metadata) -> i64 {
    let created =
        meta.created().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
    created.unwrap_or_else(|| mtime_of(meta)).min(now())
}

pub(crate) fn mtime_of(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Opens (and if needed creates) the library file.
pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // (SQLite would make a new one, and all marks would seem to be gone.)
    if backup::is_gone(path) {
        return Err(backup::as_damage(t!("backup.gone")));
    }
    let conn = Connection::open(path)?;
    conn.busy_timeout(WAIT_FOR_LOCK)?;
    // What this Apertiph doesn't know it would leave out, or spoil.
    if matches!(schema::age(&conn)?, schema::Age::FromNewerApertiph) {
        let code = rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_SCHEMA);
        return Err(rusqlite::Error::SqliteFailure(code, Some(t!("library.newer"))));
    }
    let start = Instant::now();
    // (A file that is new, or just gone back to: SQLite doesn't wait by itself for others here.)
    while let Err(e) = conn.pragma_update(None, "journal_mode", "WAL") {
        if e.sqlite_error_code() != Some(rusqlite::ErrorCode::DatabaseBusy) || start.elapsed() > WAIT_FOR_LOCK
        {
            return Err(e);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    conn.pragma_update(None, "foreign_keys", "ON")?;
    // Whatever goes wrong with the change of its tables, there is the library as it was.
    schema::bring_up_to_date(&conn, || backup::keep_before_upgrade(path))?;
    Ok(conn)
}

/// How long to wait for another connection that is writing.
const WAIT_FOR_LOCK: Duration = Duration::from_secs(5);

/// Starts a change of several steps. It waits its turn if another connection is writing: a
/// transaction that only asks for the lock at its first write, after reading, fails at once then.
pub fn begin(conn: &Connection) -> rusqlite::Result<Transaction<'_>> {
    Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
}

/// The library for the window: only for reading, which never waits (see [`Writer`]).
pub fn open_to_read(path: &Path) -> rusqlite::Result<Connection> {
    let conn = open(path)?;
    conn.pragma_update(None, "query_only", "ON")?;
    Ok(conn)
}

/// An empty library kept in memory, for when the file can't be opened.
pub fn open_in_memory() -> rusqlite::Result<Connection> {
    let conn = Connection::open_in_memory()?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    schema::bring_up_to_date(&conn, || Ok(()))?;
    Ok(conn)
}

/// Where the library lives: `~/.local/share/apertiph/library.db`.
pub fn default_path() -> PathBuf {
    gtk::glib::user_data_dir().join("apertiph").join("library.db")
}

pub(crate) fn text(p: &Path) -> Option<&str> {
    p.to_str()
}
