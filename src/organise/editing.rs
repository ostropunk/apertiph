//! Quick edits, for both pages: opening the edit page, saving the edits made there, and turning them with
//! their picture.

use super::*;
use apertiph_core::edits::{self, Edits};
use apertiph_core::library::SavedEdits;
use apertiph_core::turn::TurnMethod;

type OpenEditorFn = Box<dyn Fn(PathBuf)>;
type WhenNotBusyFn = Box<dyn FnOnce()>;

#[derive(Default)]
pub(super) struct EditState {
    /// Opens the edit page.
    open_editor: RefCell<Option<OpenEditorFn>>,
    /// The files that are being turned, or whose edits are being written to the library; and what is to run
    /// once such a file is free.
    busy_files: RefCell<Vec<PathBuf>>,
    waiting_for_files: RefCell<Vec<(PathBuf, WhenNotBusyFn)>>,
}

/// A picture and its quick edits. Err: they couldn't be read, so it isn't known what is to be hidden.
pub(super) struct PictureWithEdits {
    pub path: PathBuf,
    pub edits: Result<Option<SavedEdits>, String>,
}

impl PictureWithEdits {
    /// The picture with its edits drawn on it. None: it has no edits, so its file can be used as it is.
    pub fn finished_image(&self) -> Result<Option<image::RgbaImage>, String> {
        let saved_edits = self.edits.as_ref().map_err(String::clone)?;
        saved_edits.as_ref().map(|saved_edits| edits::finished_image(&self.path, saved_edits)).transpose()
    }
}

/// Whether the edit page takes these: one picture, not an animated one.
pub fn can_edit(paths: &[PathBuf]) -> bool {
    matches!(paths, [path] if !apertiph_core::decode::is_animated(path))
}

impl Organiser {
    pub fn connect_open_editor(&self, open_editor: impl Fn(PathBuf) + 'static) {
        *self.edit_state.open_editor.borrow_mut() = Some(Box::new(open_editor));
    }

    pub fn edit_picture(self: &Rc<Self>, paths: Vec<PathBuf>) {
        if !can_edit(&paths) {
            self.tell_user(&if paths.len() > 1 { t!("edit.one_at_a_time") } else { t!("edit.animated") });
            return;
        }
        self.dismiss_toasts();
        if let (Some(open_editor), Some(path)) =
            (self.edit_state.open_editor.borrow().as_ref(), paths.into_iter().next())
        {
            open_editor(path);
        }
    }

    /// Removes all toasts before the edit page opens: the Undo button of an old one would change the picture
    /// while it is being edited. (The changes stay on the Undo list.)
    pub fn dismiss_toasts(&self) {
        self.toast_overlay.dismiss_all();
    }

    /// Runs `then` once the file isn't being turned and its edits aren't being written; at once if that is so
    /// now. Until then, the file and its edits in the library may not fit each other.
    pub fn when_not_busy(&self, path: &Path, then: impl FnOnce() + 'static) {
        if self.edit_state.busy_files.borrow().iter().any(|busy_file| busy_file == path) {
            self.edit_state.waiting_for_files.borrow_mut().push((path.to_path_buf(), Box::new(then)));
        } else {
            then();
        }
    }

    /// Like `when_not_busy`, for several files: runs `then` once none of them is busy.
    pub(super) fn when_none_busy(self: &Rc<Self>, paths: Vec<PathBuf>, then: impl FnOnce() + 'static) {
        let is_busy = |path: &&PathBuf| self.edit_state.busy_files.borrow().contains(*path);
        let Some(first_busy) = paths.iter().find(is_busy).cloned() else { return then() };
        let (weak, then): (_, WhenNotBusyFn) = (Rc::downgrade(self), Box::new(then));
        self.when_not_busy(&first_busy, move || {
            if let Some(organiser) = weak.upgrade() {
                organiser.when_none_busy(paths, then);
            }
        });
    }

    pub(crate) fn busy_files(&self) -> Vec<PathBuf> {
        self.edit_state.busy_files.borrow().clone()
    }

    /// A picture and its edits, to make a copy of off the main thread.
    pub(super) fn picture_with_edits(&self, path: PathBuf) -> PictureWithEdits {
        let edits = library::edits_of(&self.conn, &path).map_err(|e| t!("error.library", error = e));
        PictureWithEdits { path, edits }
    }

    pub(super) fn add_busy_files(&self, files: &[PathBuf]) {
        self.edit_state.busy_files.borrow_mut().extend_from_slice(files);
    }

    pub(super) fn release_busy_files(&self, files: &[PathBuf]) {
        let ready_to_run = {
            let mut busy_files = self.edit_state.busy_files.borrow_mut();
            for file in files {
                if let Some(i) = busy_files.iter().position(|busy_file| busy_file == file) {
                    busy_files.swap_remove(i);
                }
            }
            let (still_waiting, ready_to_run): (Vec<_>, Vec<_>) = self
                .edit_state
                .waiting_for_files
                .take()
                .into_iter()
                .partition(|(path, _)| busy_files.contains(path));
            *self.edit_state.waiting_for_files.borrow_mut() = still_waiting;
            ready_to_run
        };
        ready_to_run.into_iter().for_each(|(_, then)| then());
    }

    /// Saves a picture's edits (None: removes them) and shows a toast with Undo. `on_saved` gets whether it
    /// worked. If it didn't, the user has been told.
    pub fn save_edits(
        self: &Rc<Self>,
        path: &Path,
        edits: Option<SavedEdits>,
        on_saved: impl FnOnce(bool) + 'static,
    ) {
        let text = if edits.is_some() { t!("edit.kept") } else { t!("edit.removed") };
        let picture = path.to_path_buf();
        self.save_edits_without_toast(path, edits, move |organiser, result| {
            let change_id = result.ok().flatten().map(|edits_before| {
                organiser.tell_user_with_undo(&text, undo::UndoStep::Edited { path: picture, edits_before })
            });
            on_saved(change_id.is_some());
            change_id
        });
    }

    /// Like `save_edits`, but shows a toast only if it fails (Undo has its own message). `on_result` gets the
    /// edits that the picture had before; Ok(None): the library doesn't have the picture. It returns the id
    /// of the change: if a sidecar can't be written later, the message about it offers to undo that change.
    pub(crate) fn save_edits_without_toast(
        self: &Rc<Self>,
        path: &Path,
        edits: Option<SavedEdits>,
        on_result: impl FnOnce(&Rc<Self>, rusqlite::Result<Option<Option<SavedEdits>>>) -> Option<undo::ChangeId>
        + 'static,
    ) {
        let (picture, path) = (path.to_path_buf(), path.to_path_buf());
        self.add_busy_files(std::slice::from_ref(&path));
        let change = move |conn: &Connection| {
            let edits_before = library::edits_of(conn, &picture)?;
            Ok(library::set_edits(conn, &picture, edits.as_ref())?.then_some(edits_before))
        };
        self.change_library(change, move |organiser, result| {
            let is_saved = matches!(result, Ok(Some(_)));
            match &result {
                Ok(Some(_)) => organiser.emit_change(Change::Edited(path.clone())),
                Ok(None) => organiser.tell_user(&t!("marks.not_in_library")),
                Err(e) => organiser.tell_user(&t!("marks.couldnt_save", error = e)),
            }
            let change_id = on_result(organiser, result);
            if is_saved {
                organiser.write_edits_sidecars(std::slice::from_ref(&path), change_id);
            }
            organiser.release_busy_files(&[path]);
        });
    }
}

/// Turns a picture's saved edits, after its file was turned. The last argument is the file's fingerprint
/// before and after the turn.
pub(super) fn turn_saved_edits(
    conn: &Connection,
    path: &Path,
    quarter_turns: u32,
    turn_method: TurnMethod,
    (fingerprint_before, fingerprint_after): (String, String),
) -> Result<(), String> {
    let Some(saved_edits) = library::edits_of(conn, path).map_err(|e| e.to_string())? else {
        return Ok(());
    };
    let mut edits = Edits::from_svg(&saved_edits.svg).map_err(|e| e.to_string())?;
    let trimmed = if let TurnMethod::Trimmed { left, top } = turn_method { (left, top) } else { (0, 0) };
    edits.turn(quarter_turns, trimmed);
    // If the edits weren't made on this file before the turn, they don't belong to it after the turn either:
    // the old fingerprint stays.
    let fingerprint = if saved_edits.were_made_on(&fingerprint_before) {
        fingerprint_after
    } else {
        saved_edits.fingerprint
    };
    let turned_edits = SavedEdits { svg: edits.to_svg(None), fingerprint };
    library::set_edits(conn, path, Some(&turned_edits)).map(|_| ()).map_err(|e| e.to_string())
}
