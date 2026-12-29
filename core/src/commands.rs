//! What the commands of the terminal do, when no window is needed: the window's own menu does the same
//! through these.

use std::path::Path;

use crate::cli::Request;
use crate::library::add_to_album::{self, AddToAlbumPlan, AddToAlbumResult, AlbumChoice};
use crate::library::{self, backup, transfer};

/// A sentence for the user that says what was done, and how many pictures were added to an album. Err: why it
/// couldn't be done.
pub type CommandResult = Result<(String, usize), String>;

/// Carries out a request on the user's library, and waits until it is done. One that can't be done
/// without a window is refused.
pub fn run_request(request: Request) -> CommandResult {
    let text = match request {
        Request::Export(to) => export_library(&to)?,
        Request::Import(from) => import_library(&from)?,
        Request::ListBackups => backup::list_text(&library::default_path()),
        Request::Restore(name) => restore_library(&name)?.text(),
        Request::AddToAlbum(plan) if plan.album != AlbumChoice::AskUser => {
            return add_to_album_answer(&plan, add_to_album(&plan));
        }
        Request::AddToAlbum(_)
        | Request::PresentWindow
        | Request::Open(_)
        | Request::ShowAlbum(_)
        | Request::ShowFolder(_)
        | Request::Slideshow(..) => return Err(t!("cli.needs_screen")),
    };
    Ok((text, 0))
}

/// Puts pictures into an album of the user's library, or says which won't last where they are.
pub fn add_to_album(plan: &AddToAlbumPlan) -> Result<AddToAlbumResult, String> {
    add_to_album::add_in_default_library(plan).map_err(|e| e.to_string())
}

/// The answer to give for an outcome: what was done, and how many pictures were added.
pub fn add_to_album_answer(
    plan: &AddToAlbumPlan,
    outcome: Result<AddToAlbumResult, String>,
) -> CommandResult {
    match outcome? {
        AddToAlbumResult::Added { album_name, added_count, .. } => {
            Ok((add_to_album::added_text(&album_name, added_count, plan.files.len()), added_count))
        }
        AddToAlbumResult::Temporary(_) => Err(t!("albums.has_to_ask")),
    }
}

/// Writes the marks of the user's library to a file, and says what was written.
pub fn export_library(to: &Path) -> Result<String, String> {
    transfer::with_default_library(|conn| transfer::export(conn, to))
        .map(|counts| counts.summary_text(to))
        .map_err(|e| e.to_string())
}

/// Adds a file's marks to the user's library, and says what was added.
pub fn import_library(from: &Path) -> Result<String, String> {
    transfer::with_default_library(|conn| transfer::import(conn, from))
        .map(|counts| counts.summary_text())
        .map_err(|e| e.to_string())
}

/// Goes back to a backup of the user's library, by its name.
pub fn restore_library(name: &str) -> Result<backup::Replaced, String> {
    library::TABLES.restore_backup(&library::default_path(), name).map_err(|e| e.to_string())
}
