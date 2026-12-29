//! What the commands of the terminal do, when no window is needed: the window's own menu does the same
//! through these.

use std::path::Path;

use crate::cli::Request;
use crate::library::add_to_album::{self, AlbumChoice, Outcome, Plan};
use crate::library::{self, backup, transfer};

/// What was done, in a sentence for the user, and how many pictures were added to an album. Err: why it
/// couldn't be done.
pub type Answer = Result<(String, usize), String>;

/// Carries out a request on the user's library, and waits until it is done. One that can't be done
/// without a window is refused.
pub fn run(request: Request) -> Answer {
    let text = match request {
        Request::Export(to) => export_library(&to)?,
        Request::Import(from) => import_library(&from)?,
        Request::ListBackups => backup::list_text(&library::default_path()),
        Request::Restore(name) => restore_library(&name)?.text(),
        Request::AddToAlbum(plan) if plan.album != AlbumChoice::Ask => {
            return answer_to_adding(&plan, add_to_album(&plan));
        }
        Request::AddToAlbum(_)
        | Request::Present
        | Request::Open(_)
        | Request::ShowAlbum(_)
        | Request::ShowFolder(_)
        | Request::Slideshow(..) => return Err(t!("cli.needs_screen")),
    };
    Ok((text, 0))
}

/// Puts pictures into an album of the user's library, or says which won't last where they are.
pub fn add_to_album(plan: &Plan) -> Result<Outcome, String> {
    add_to_album::run_in_default_library(plan).map_err(|e| e.to_string())
}

/// The answer to give for an outcome: what was done, and how many pictures were added.
pub fn answer_to_adding(plan: &Plan, outcome: Result<Outcome, String>) -> Answer {
    match outcome? {
        Outcome::Done { album, added, .. } => {
            Ok((add_to_album::done_text(&album, added, plan.files.len()), added))
        }
        Outcome::Temporary(_) => Err(t!("albums.has_to_ask")),
    }
}

/// Writes the marks of the user's library to a file, and says what was written.
pub fn export_library(to: &Path) -> Result<String, String> {
    transfer::in_default_library(|c| transfer::export(c, to)).map(|e| e.text(to)).map_err(|e| e.to_string())
}

/// Adds a file's marks to the user's library, and says what was added.
pub fn import_library(from: &Path) -> Result<String, String> {
    transfer::in_default_library(|c| transfer::import(c, from)).map(|i| i.text()).map_err(|e| e.to_string())
}

/// Goes back to a backup of the user's library, by its name.
pub fn restore_library(name: &str) -> Result<backup::Replaced, String> {
    library::TABLES.restore_backup(&library::default_path(), name).map_err(|e| e.to_string())
}
