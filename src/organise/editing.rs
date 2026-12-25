//! Quick edits, for both pages: opening the edit page, keeping what was made there, and turning it
//! with its picture.

use super::*;
use crate::edits::{self, Edits};
use crate::library::SavedEdits;
use crate::turn::How;

type EditFn = Box<dyn Fn(PathBuf)>;
type Waiting = Box<dyn FnOnce()>;

#[derive(Default)]
pub(super) struct Editing {
    /// Opens the edit page.
    open: RefCell<Option<EditFn>>,
    /// The files being turned now, and what waits for one of them.
    turning: RefCell<Vec<PathBuf>>,
    waiting: RefCell<Vec<(PathBuf, Waiting)>>,
}

/// A picture and its quick edits. Err: they couldn't be read, so it isn't known what is to be hidden.
pub(super) struct WithEdits {
    pub path: PathBuf,
    pub edits: Result<Option<SavedEdits>, String>,
}

impl WithEdits {
    /// The picture as its edits make it; None: it has none, and goes as its file is.
    pub fn finished(&self) -> Result<Option<image::RgbaImage>, String> {
        let saved = self.edits.as_ref().map_err(String::clone)?;
        saved.as_ref().map(|saved| edits::finished_picture(&self.path, saved)).transpose()
    }
}

/// Whether the edit page takes these: one picture, not an animated one.
pub fn can_edit(paths: &[PathBuf]) -> bool {
    matches!(paths, [p] if !crate::decode::is_animated(p))
}

impl Organiser {
    pub fn connect_edit(&self, open: impl Fn(PathBuf) + 'static) {
        *self.editing.open.borrow_mut() = Some(Box::new(open));
    }

    pub fn edit(self: &Rc<Self>, paths: Vec<PathBuf>) {
        if !can_edit(&paths) {
            self.tell(&if paths.len() > 1 { t!("edit.one_at_a_time") } else { t!("edit.animated") });
            return;
        }
        self.dismiss_toasts();
        if let (Some(open), Some(path)) = (self.editing.open.borrow().as_ref(), paths.into_iter().next()) {
            open(path);
        }
    }

    /// An older toast's Undo would change the picture under the edit page. (Its step stays on the
    /// Undo list.)
    pub fn dismiss_toasts(&self) {
        self.toasts.dismiss_all();
    }

    /// Runs `then` once the file isn't being turned (at once if it isn't): before that, the file
    /// and its edits may not belong together.
    pub fn when_turned(&self, path: &Path, then: impl FnOnce() + 'static) {
        if self.editing.turning.borrow().iter().any(|p| p == path) {
            self.editing.waiting.borrow_mut().push((path.to_path_buf(), Box::new(then)));
        } else {
            then();
        }
    }

    /// The same for several.
    pub(super) fn when_none_turned(self: &Rc<Self>, paths: Vec<PathBuf>, then: impl FnOnce() + 'static) {
        let turning = |p: &&PathBuf| self.editing.turning.borrow().contains(*p);
        let Some(first) = paths.iter().find(turning).cloned() else { return then() };
        let (weak, then): (_, Waiting) = (Rc::downgrade(self), Box::new(then));
        self.when_turned(&first, move || {
            if let Some(o) = weak.upgrade() {
                o.when_none_turned(paths, then);
            }
        });
    }

    /// A picture and its edits, to make a copy of off the main thread.
    pub(super) fn with_edits(&self, path: PathBuf) -> WithEdits {
        let edits = library::edits(&self.conn, &path).map_err(|e| t!("bring.library_error", error = e));
        WithEdits { path, edits }
    }

    pub(super) fn turn_begins(&self, files: &[PathBuf]) {
        self.editing.turning.borrow_mut().extend_from_slice(files);
    }

    pub(super) fn turn_ended(&self, files: &[PathBuf]) {
        let ready = {
            let mut turning = self.editing.turning.borrow_mut();
            for f in files {
                if let Some(i) = turning.iter().position(|p| p == f) {
                    turning.swap_remove(i);
                }
            }
            let (still, ready): (Vec<_>, Vec<_>) =
                self.editing.waiting.take().into_iter().partition(|(p, _)| turning.contains(p));
            *self.editing.waiting.borrow_mut() = still;
            ready
        };
        ready.into_iter().for_each(|(_, then)| then());
    }

    /// Keeps a picture's edits (None: it has none any more), with Undo. False: they couldn't be
    /// kept, which was said.
    pub fn keep_edits(self: &Rc<Self>, path: &Path, edits: Option<SavedEdits>) -> bool {
        let before = library::edits(&self.conn, path).ok().flatten();
        let text = if edits.is_some() { t!("edit.kept") } else { t!("edit.removed") };
        let step = undo::Step::Edited { path: path.to_path_buf(), before };
        if !matches!(self.set_edits(path, edits.as_ref()), Ok(true)) {
            return false;
        }
        self.tell_done(&text, step);
        true
    }

    /// The same without a word when it works (Undo has its own). Ok(false): the library doesn't have the
    /// picture.
    pub(super) fn set_edits(&self, path: &Path, edits: Option<&SavedEdits>) -> rusqlite::Result<bool> {
        let kept = library::set_edits(&self.conn, path, edits);
        match &kept {
            Ok(true) => {
                self.changed(Change::Edited(path.to_path_buf()));
            }
            Ok(false) => self.tell(&t!("marks.not_in_library")),
            Err(e) => self.tell(&t!("marks.couldnt_save", error = e)),
        }
        kept
    }

    /// The picture's file was turned: its edits turn too. `prints`: the file's fingerprint
    /// before and after.
    pub(super) fn turn_edits(
        &self,
        path: &Path,
        by: u32,
        how: How,
        (before, after): (String, String),
    ) -> Result<(), String> {
        let Some(saved) = library::edits(&self.conn, path).map_err(|e| e.to_string())? else {
            return Ok(());
        };
        let mut edits = Edits::from_svg(&saved.svg).map_err(|e| e.to_string())?;
        let lost = if let How::Trimmed { left, top } = how { (left, top) } else { (0, 0) };
        edits.turn(by, lost);
        // Edits of another picture than was there before the turn aren't this one's now either.
        let fingerprint = if saved.are_made_on(&before) { after } else { saved.fingerprint };
        let turned = SavedEdits { svg: edits.to_svg(None), fingerprint };
        library::set_edits(&self.conn, path, Some(&turned)).map(|_| ()).map_err(|e| e.to_string())
    }
}
