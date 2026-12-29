//! The file actions, only when asked: rename, copy or move to a folder, move to the trash.

#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use apertiph_core::fsx::Moved;
use apertiph_core::sidecars;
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
            let roots = library::roots(&o.conn).unwrap_or_default();
            let dest = library::path_in(&roots, &dest).unwrap_or(dest);
            o.place_all(targets, dest, moving);
        });
    }

    /// Copies or moves files into a folder (as the library spells it).
    pub fn place_all(self: &Rc<Self>, targets: Vec<PathBuf>, dest: PathBuf, moving: bool) {
        self.run_once_turned(targets.clone(), move |o| async move {
            let d = dest.clone();
            let batch = gio::spawn_blocking(move || {
                let mut batch = Batch::default();
                for from in targets {
                    let to = d.join(from.file_name().unwrap_or_default());
                    batch.place(from, to, moving);
                }
                batch
            })
            .await
            .unwrap_or_else(|_| Batch::stumbled());
            let moved = batch.moved.clone();
            o.keep_up(move |c| moved.iter().try_for_each(|(from, to)| library::moved(c, from, to))).await;
            let folder = name_of(&dest);
            let text = batch.text(|done| {
                if moving {
                    t!("files.moved_to", pictures = count(done), folder = folder)
                } else {
                    t!("files.copied_to", pictures = count(done), folder = folder)
                }
            });
            o.files_placed(&text, batch);
        });
    }

    pub(super) fn confirm_trash(self: &Rc<Self>, targets: Vec<PathBuf>) {
        let heading = if targets.len() == 1 {
            t!("files.trash_one", name = name_of(&targets[0]))
        } else {
            tn!("files.trash_many", targets.len())
        };
        let back = tn!("files.trash_body", targets.len());
        let body = match (library::albums_with(&self.conn, &targets).unwrap_or(0), targets.len()) {
            (0, _) => back,
            (n, 1) => t!("sentence.then", text = tn!("files.trash_one_in_albums", n), more = back),
            (n, _) => t!("sentence.then", text = tn!("files.trash_many_in_albums", n), more = back),
        };
        let (weak, window) = (Rc::downgrade(self), self.window.clone());
        // Before the next key is read, both when it asks and when it is answered: a quick hand's Return
        // is for the question, and its Right goes on from the next picture, not from this one.
        glib::MainContext::default().spawn_local_with_priority(glib::Priority::HIGH, async move {
            if !ui::confirm(&window, &heading, &body, &tn!("menu.trash", targets.len()), ui::Return::Confirms)
                .await
            {
                return;
            }
            let Some(o) = weak.upgrade() else { return };
            let _working = o.start_work();
            let writer = o.writer.clone();
            let done = in_a_blink_or_later(move || trash_all(targets, &writer)).await;
            let Trashed { pictures, files, error } = done.unwrap_or_else(Trashed::stumbled);
            o.write_due_sidecars();
            let text = match &error {
                Some(e) => t!("files.trashed_error", pictures = which(&pictures, pictures.len()), error = e),
                None => t!("files.trashed", pictures = which(&pictures, pictures.len())),
            };
            let any = !pictures.is_empty();
            o.finish(&text, any.then_some(Step::Trashed(files)));
            o.changed(match error {
                None => Change::Deleted(pictures),
                Some(_) => Change::Files { moved: vec![], removed: pictures },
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
        let plan: Vec<(PathBuf, PathBuf)> = paths
            .into_iter()
            .filter_map(|p| apertiph_core::folder::repaired_name(&p).map(|to| (p, to)))
            .collect();
        self.rename_files(plan, |o, batch| {
            let text = match (batch.errors.first(), batch.done()) {
                (Some(e), 0) => t!("files.couldnt_repair", error = e),
                _ => batch.text(|n| tn!("files.repaired", n)),
            };
            o.files_placed(&text, batch);
        });
    }

    /// Renames files where they are, the library's records with them, then does what comes `after`.
    pub(crate) fn rename_files(
        self: &Rc<Self>,
        plan: Vec<(PathBuf, PathBuf)>,
        after: impl FnOnce(&Rc<Self>, Batch) + 'static,
    ) {
        let files = plan.iter().map(|(from, _)| from.clone()).collect();
        self.run_once_turned(files, move |o| async move {
            let batch = gio::spawn_blocking(move || {
                let mut batch = Batch::default();
                for (from, to) in plan {
                    batch.place(from, to, true);
                }
                batch
            })
            .await
            .unwrap_or_else(|_| Batch::stumbled());
            let moved = batch.moved.clone();
            o.keep_up(move |c| moved.iter().try_for_each(|(from, to)| library::moved(c, from, to))).await;
            after(&o, batch);
        });
    }

    /// Brings the library's records up to what was done with the files. If that fails, the next
    /// scan does it (it knows a file by its fingerprint): told, as marks may take a while to show.
    pub(super) async fn keep_up(
        self: &Rc<Self>,
        change: impl FnOnce(&Connection) -> rusqlite::Result<()> + Send + 'static,
    ) {
        if let Err(e) = self.writer.run(change).await {
            self.tell(&t!("marks.couldnt_save", error = e));
        }
        self.write_due_sidecars();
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

    /// Says how copying, moving or renaming went, and the pages follow the files that moved.
    pub(crate) fn files_placed(self: &Rc<Self>, text: &str, batch: Batch) {
        let Batch { moved, copies, .. } = batch;
        if moved.is_empty() && copies.is_empty() {
            return self.tell(text);
        }
        self.tell_done(text, Step::Placed { moved: moved.clone(), copies });
        if !moved.is_empty() {
            self.changed(Change::Files { moved, removed: vec![] });
        }
    }
}

/// `dir/name`, or `dir/stem (2).ext`… if that is taken by another file; and whether the same
/// picture is there already (every byte the same): saving a screenshot twice makes no second copy.
pub(super) fn free_place(dir: &Path, from: &Path) -> (PathBuf, bool) {
    let name = name_of(from);
    let p = Path::new(&name);
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let mut to = dir.join(&name);
    let mut n = 2;
    while fsx::name_taken(&to) {
        if fsx::same_contents(from, &to).unwrap_or(false) {
            return (to, true);
        }
        to = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    (to, false)
}

/// Puts a picture in the desktop's trash, its sidecars with it, off the main thread (it may be in
/// the middle of being turned). Gives the files that went there.
pub(super) async fn trash(picture: PathBuf) -> Result<Vec<PathBuf>, String> {
    gio::spawn_blocking(move || trash_now(picture)).await.unwrap_or_else(|_| Err(t!("error.stumbled")))
}

fn trash_now(picture: PathBuf) -> Result<Vec<PathBuf>, String> {
    let _alone = fsx::change_files();
    let trash = |p: &Path| gio::File::for_path(p).trash(gio::Cancellable::NONE);
    let sidecars = sidecars::of(&picture);
    trash(&picture).map_err(|e| e.to_string())?;
    let mut gone = vec![picture];
    gone.extend(sidecars.into_iter().filter(|sidecar| trash(sidecar).is_ok()));
    Ok(gone)
}

/// What went in the trash.
#[derive(Default)]
struct Trashed {
    pictures: Vec<PathBuf>,
    /// Those and their sidecars.
    files: Vec<PathBuf>,
    /// The last error.
    error: Option<String>,
}

impl Trashed {
    fn stumbled() -> Trashed {
        Trashed { error: Some(t!("error.stumbled")), ..Trashed::default() }
    }
}

/// Puts pictures in the trash, their records in the library with them.
fn trash_all(pictures: Vec<PathBuf>, library: &library::Writer) -> Trashed {
    #[cfg(test)]
    std::thread::sleep(std::time::Duration::from_millis(TRASH_TAKES.load(Ordering::Relaxed)));
    let mut done = Trashed::default();
    for picture in pictures {
        match trash_now(picture.clone()) {
            Ok(files) => {
                done.files.extend(files);
                done.pictures.push(picture);
            }
            Err(e) => done.error = Some(e),
        }
    }
    let gone = done.pictures.clone();
    log_if_failed(library.run_and_wait(move |c| library::mark_trashed(c, &gone)));
    done
}

/// What became of files that were copied or moved, one after the other.
#[derive(Default)]
pub(crate) struct Batch {
    /// (from, to)
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// The copies made: asked for, or because the original couldn't be removed.
    pub copies: Vec<PathBuf>,
    /// Why each original that should have gone is still there.
    originals_stay: Vec<String>,
    /// Why each file that didn't get anywhere didn't.
    pub errors: Vec<String>,
}

impl Batch {
    /// The thread that worked on the files ended in the middle.
    pub fn stumbled() -> Batch {
        Batch { errors: vec![t!("error.stumbled")], ..Batch::default() }
    }

    /// Copies or moves one file.
    pub fn place(&mut self, from: PathBuf, to: PathBuf, moving: bool) {
        if !moving {
            match sidecars::copy_picture(&from, &to) {
                Ok(()) => self.copies.push(to),
                Err(e) => self.errors.push(e.to_string()),
            }
            return;
        }
        match sidecars::move_picture(&from, &to) {
            Ok(Moved::Whole) => self.moved.push((from, to)),
            Ok(Moved::OriginalStays(e)) => {
                self.originals_stay.push(e.to_string());
                self.copies.push(to);
            }
            Err(e) => self.errors.push(e.to_string()),
        }
    }

    /// Puts copies in the trash; why one couldn't go there is one of the errors. Gives those that
    /// went.
    pub async fn trash_copies(&mut self, copies: &[PathBuf]) -> Vec<PathBuf> {
        let mut gone = vec![];
        for copy in copies {
            match trash(copy.clone()).await {
                Ok(_) => gone.push(copy.clone()),
                Err(e) => self.errors.push(e),
            }
        }
        gone
    }

    /// Every file in its new place.
    pub fn arrived(&self) -> impl Iterator<Item = &PathBuf> {
        self.moved.iter().map(|(_, to)| to).chain(&self.copies)
    }

    pub fn done(&self) -> usize {
        self.moved.len() + self.copies.len()
    }

    /// What to say: `all` (given how many) when every file went, else the first error; and the
    /// originals that are still there.
    pub fn text(&self, all: impl FnOnce(usize) -> String) -> String {
        let done = self.done();
        let text = batch_text(done, done + self.errors.len(), self.errors.first(), || all(done));
        match self.originals_stay.first() {
            Some(e) => tn!("files.originals_stay", self.originals_stay.len(), text = text, error = e),
            None => text,
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::os::unix::fs::PermissionsExt;

    /// A copy that can't go to the trash (here: it is gone already) is told of.
    #[test]
    fn a_copy_that_isnt_trashed_is_told_of() {
        let d = TempDir::new("batch-copies");
        let copies = [d.path().join("gone.jpg")];
        let mut batch = Batch::default();
        let gone = glib::MainContext::new().block_on(batch.trash_copies(&copies));
        assert_eq!((gone.len(), batch.errors.len()), (0, 1));
    }

    /// Moved off a write-protected card: a copy, not a failure, and the words say so.
    #[test]
    fn an_original_that_stays_is_told_of() {
        let d = TempDir::new("batch");
        let Some(other) = TempDir::on_another_disk("batch") else { return };
        let card = other.path().join("card");
        std::fs::create_dir(&card).unwrap();
        std::fs::write(card.join("a.jpg"), "a").unwrap();
        let protect = |on| {
            let mode = if on { 0o555 } else { 0o755 };
            std::fs::set_permissions(&card, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        protect(true);
        if std::fs::File::create(card.join("root-may-write")).is_ok() {
            return;
        }
        let to = d.path().join("a.jpg");
        let mut b = Batch::default();
        b.place(card.join("a.jpg"), to.clone(), true);
        protect(false);
        assert_eq!((b.moved.len(), &b.copies, b.errors.len()), (0, &vec![to], 0));
        assert_ne!(b.text(|n| format!("{n} moved")), "1 moved");
    }
}
