//! The file actions, only when asked: rename, copy or move to a folder, move to the trash.

#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use undo::Step;

/// As long as the window may stand still without anybody taking it for stuck.
const A_BLINK: std::time::Duration = std::time::Duration::from_millis(300);

/// For the tests: a disk this slow (ms).
#[cfg(test)]
pub static TRASH_TAKES: AtomicU64 = AtomicU64::new(0);

impl Organiser {
    pub(super) fn copy_or_move(self: &Rc<Self>, targets: Vec<PathBuf>, moving: bool) {
        let what = count(targets.len());
        let dialog = gtk::FileDialog::builder()
            .title(if moving {
                t!("files.move_title", pictures = what)
            } else {
                t!("files.copy_title", pictures = what)
            })
            .accept_label(if moving { t!("files.move_here") } else { t!("files.copy_here") })
            .modal(true)
            .build();
        if let Some(dir) = targets[0].parent() {
            dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(o) = weak.upgrade() else { return };
            let Some(dest) = dialog.select_folder_future(Some(&o.window)).await.ok().and_then(|f| f.path())
            else {
                return;
            };
            let jobs = targets.clone();
            let d = dest.clone();
            let results = gio::spawn_blocking(move || {
                jobs.into_iter()
                    .map(|from| {
                        let to = d.join(from.file_name().unwrap_or_default());
                        let r = if moving { fsx::move_file(&from, &to) } else { fsx::copy_new(&from, &to) };
                        let r = r.map_err(|e| e.to_string());
                        (from, to, r)
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let roots = library::roots(&o.conn).unwrap_or_default();
            let mut moved = vec![];
            let mut copies = vec![];
            let mut errors = vec![];
            for (from, to, r) in results {
                match r {
                    Ok(()) if moving => {
                        if roots.iter().any(|r| to.starts_with(r)) {
                            log_if_failed(library::moved(&o.conn, &from, &to));
                        } else {
                            // Out of the library: its marks are kept a while, in case it comes back.
                            log_if_failed(library::mark_missing(&o.conn, std::slice::from_ref(&from)));
                        }
                        moved.push((from, to));
                    }
                    Ok(()) => copies.push(to),
                    Err(e) => errors.push(e),
                }
            }
            let folder = name_of(&dest);
            let done = moved.len() + copies.len();
            let text = batch_text(done, done + errors.len(), errors.first(), || {
                if moving {
                    t!("files.moved_to", pictures = count(done), folder = folder)
                } else {
                    t!("files.copied_to", pictures = count(done), folder = folder)
                }
            });
            if moving {
                o.files_moved(&text, moved);
            } else {
                o.finish(&text, (!copies.is_empty()).then_some(Step::Copied(copies)));
            }
        });
    }

    pub(super) fn confirm_trash(self: &Rc<Self>, targets: Vec<PathBuf>) {
        let heading = if targets.len() == 1 {
            t!("files.trash_one", name = name_of(&targets[0]))
        } else {
            tn!("files.trash_many", targets.len())
        };
        let body = tn!("files.trash_body", targets.len());
        let (weak, window) = (Rc::downgrade(self), self.window.clone());
        // Before the next key is read, both when it asks and when it is answered: a quick hand's Return
        // is for the question, and its Right goes on from the next picture, not from this one.
        glib::MainContext::default().spawn_local_with_priority(glib::Priority::HIGH, async move {
            if !ui::confirm(&window, &heading, &body, &t!("menu.trash"), ui::Return::Confirms).await {
                return;
            }
            let (removed, error) = in_a_blink_or_later(move || trash(targets)).await.unwrap_or_default();
            let Some(o) = weak.upgrade() else { return };
            log_if_failed(library::mark_missing(&o.conn, &removed));
            let text = match &error {
                Some(e) => t!("files.trashed_error", pictures = which(&removed, removed.len()), error = e),
                None => t!("files.trashed", pictures = which(&removed, removed.len())),
            };
            o.finish(&text, (!removed.is_empty()).then(|| Step::Trashed(removed.clone())));
            o.changed(match error {
                None => Change::Deleted(removed),
                Some(_) => Change::Files { moved: vec![], removed },
            });
        });
    }

    /// Pictures whose names lack their ending were found: a toast offers to repair them.
    pub fn offer_repair(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let text = tn!("files.misnamed", paths.len());
        let toast = toast(&text).button_label(t!("files.repair")).timeout(10).build();
        let weak = Rc::downgrade(self);
        toast.connect_button_clicked(move |_| {
            if let Some(o) = weak.upgrade() {
                o.repair_names(paths.clone());
            }
        });
        self.toast_after(toast);
    }

    /// Gives pictures the ending their contents call for (`folder::repaired_name`); Undo puts the
    /// old names back.
    pub(super) fn repair_names(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let plan: Vec<(PathBuf, PathBuf)> =
            paths.into_iter().filter_map(|p| crate::folder::repaired_name(&p).map(|to| (p, to))).collect();
        let total = plan.len();
        let (moved, error) = self.rename_files(plan);
        let text = match (&error, moved.len()) {
            (Some(e), 0) => t!("files.couldnt_repair", error = e),
            (e, n) => batch_text(n, total, e.as_ref(), || tn!("files.repaired", n)),
        };
        self.files_moved(&text, moved);
    }

    /// Renames files where they are, the library's records with them: those renamed (from, to),
    /// and the first error.
    pub(super) fn rename_files(
        &self,
        plan: Vec<(PathBuf, PathBuf)>,
    ) -> (Vec<(PathBuf, PathBuf)>, Option<String>) {
        let mut moved = vec![];
        let mut error = None;
        for (from, to) in plan {
            match fsx::move_file(&from, &to) {
                Ok(()) => {
                    log_if_failed(library::moved(&self.conn, &from, &to));
                    moved.push((from, to));
                }
                Err(e) => {
                    error.get_or_insert(e.to_string());
                }
            }
        }
        (moved, error)
    }

    /// Says how a change went: with Undo when something was done (`step`), which it gives the id
    /// of, else only the words.
    pub(super) fn finish(self: &Rc<Self>, text: &str, step: Option<Step>) -> Option<undo::ChangeId> {
        match step {
            Some(s) => Some(self.tell_done(text, s)),
            None => {
                self.tell(text);
                None
            }
        }
    }

    /// Says how moving or renaming went, and the pages follow the files that moved.
    pub(super) fn files_moved(self: &Rc<Self>, text: &str, moved: Vec<(PathBuf, PathBuf)>) {
        if moved.is_empty() {
            return self.tell(text);
        }
        self.tell_done(text, Step::Moved(moved.clone()));
        self.changed(Change::Files { moved, removed: vec![] });
    }
}

/// Puts files in the trash: those that went, and the last error.
fn trash(paths: Vec<PathBuf>) -> (Vec<PathBuf>, Option<String>) {
    let mut removed = vec![];
    let mut error = None;
    #[cfg(test)]
    std::thread::sleep(std::time::Duration::from_millis(TRASH_TAKES.load(Ordering::Relaxed)));
    for p in paths {
        match gio::File::for_path(&p).trash(gio::Cancellable::NONE) {
            Ok(()) => removed.push(p),
            Err(e) => error = Some(e.to_string()),
        }
    }
    (removed, error)
}

/// Does `work` off the main thread. What is done in a blink is waited for, and nothing else happens
/// meanwhile; the rest is told later. None: it panicked.
async fn in_a_blink_or_later<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tell, told) = std::sync::mpsc::channel();
    let working = gio::spawn_blocking(move || drop(tell.send(work())));
    if let Ok(done) = told.recv_timeout(A_BLINK) {
        return Some(done);
    }
    working.await.ok()?;
    told.try_recv().ok()
}

/// What a batch of file actions says: `all` when every one went, else the first error, with how
/// many of `total` went.
pub(super) fn batch_text(
    done: usize,
    total: usize,
    error: Option<&String>,
    all: impl FnOnce() -> String,
) -> String {
    match error {
        None => all(),
        Some(e) => t!("files.partly_done", done = done, of = total, error = e),
    }
}
