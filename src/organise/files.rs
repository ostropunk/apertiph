//! The file actions, only when asked: rename, copy or move to a folder, move to the trash.

#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use apertiph_core::fsx::Moved;
use apertiph_core::sidecars;
use undo::UndoStep;

/// The longest time the window may stand still before the user thinks that it hangs.
const MAX_UI_PAUSE: std::time::Duration = std::time::Duration::from_millis(300);

/// For the tests: how long putting files in the trash is delayed, as on a slow disk.
#[cfg(test)]
pub static TEST_TRASH_DELAY_MS: AtomicU64 = AtomicU64::new(0);

impl Organiser {
    pub(super) fn ask_folder_and_copy_or_move(self: &Rc<Self>, pictures: Vec<PathBuf>, is_move: bool) {
        let count_text = picture_count_text(pictures.len());
        let folder_dialog = gtk::FileDialog::builder()
            .title(if is_move {
                t!("files.move_title", pictures = count_text)
            } else {
                t!("files.copy_title", pictures = count_text)
            })
            .accept_label(if is_move { t!("files.move_here") } else { t!("files.copy_here") })
            .modal(true)
            .build();
        if let Some(folder) = pictures[0].parent() {
            folder_dialog.set_initial_folder(Some(&gio::File::for_path(folder)));
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(organiser) = weak.upgrade() else { return };
            let Some(destination) = folder_dialog
                .select_folder_future(Some(&organiser.window))
                .await
                .ok()
                .and_then(|folder| folder.path())
            else {
                return;
            };
            let roots = library::roots(&organiser.conn).unwrap_or_default();
            let destination = library::path_in_library(&roots, &destination).unwrap_or(destination);
            organiser.copy_or_move_pictures(pictures, destination, is_move);
        });
    }

    /// Copies or moves files into a folder (as the library spells it).
    pub fn copy_or_move_pictures(
        self: &Rc<Self>,
        pictures: Vec<PathBuf>,
        destination: PathBuf,
        is_move: bool,
    ) {
        self.run_when_none_busy(pictures.clone(), move |organiser| async move {
            let folder = destination.clone();
            let result = gio::spawn_blocking(move || {
                let mut result = CopyMoveResult::default();
                for from in pictures {
                    let to = folder.join(from.file_name().unwrap_or_default());
                    result.copy_or_move(from, to, is_move);
                }
                result
            })
            .await
            .unwrap_or_else(|_| CopyMoveResult::after_panic());
            let moved = result.moved.clone();
            organiser
                .update_library_records(move |conn| {
                    moved.iter().try_for_each(|(from, to)| library::record_move(conn, from, to))
                })
                .await;
            let folder_name = name_of(&destination);
            let text = result.summary(|count| {
                if is_move {
                    t!("files.moved_to", pictures = picture_count_text(count), folder = folder_name)
                } else {
                    t!("files.copied_to", pictures = picture_count_text(count), folder = folder_name)
                }
            });
            organiser.report_copy_or_move(&text, result);
        });
    }

    pub(super) fn confirm_and_trash(self: &Rc<Self>, pictures: Vec<PathBuf>) {
        let heading = if pictures.len() == 1 {
            t!("files.trash_one", name = name_of(&pictures[0]))
        } else {
            tn!("files.trash_many", pictures.len())
        };
        let trash_text = tn!("files.trash_body", pictures.len());
        let body = match (library::count_albums_showing(&self.conn, &pictures).unwrap_or(0), pictures.len()) {
            (0, _) => trash_text,
            (album_count, 1) => {
                t!("sentence.then", text = tn!("files.trash_one_in_albums", album_count), more = trash_text)
            }
            (album_count, _) => {
                t!("sentence.then", text = tn!("files.trash_many_in_albums", album_count), more = trash_text)
            }
        };
        let (weak, window) = (Rc::downgrade(self), self.window.clone());
        // High priority, so that the question opens, and its answer is carried out, before the next key is
        // read. When the user types fast, Return then goes to the question, and a Right after it steps on
        // from the next picture, not from the one put in the trash.
        glib::MainContext::default().spawn_local_with_priority(glib::Priority::HIGH, async move {
            if !ui::confirm(
                &window,
                &heading,
                &body,
                &tn!("menu.trash", pictures.len()),
                ui::ReturnKeyAction::Confirms,
            )
            .await
            {
                return;
            }
            let Some(organiser) = weak.upgrade() else { return };
            let _work_guard = organiser.start_work();
            let writer = organiser.writer.clone();
            let result = run_off_thread_wait_briefly(move || trash_pictures(pictures, &writer)).await;
            let TrashResult { pictures, files, error } = result.unwrap_or_else(TrashResult::after_panic);
            organiser.write_due_sidecars();
            let text = match &error {
                Some(e) => t!(
                    "files.trashed_error",
                    pictures = describe_pictures(&pictures, pictures.len()),
                    error = e
                ),
                None => t!("files.trashed", pictures = describe_pictures(&pictures, pictures.len())),
            };
            let is_any_trashed = !pictures.is_empty();
            organiser.tell_result(&text, is_any_trashed.then_some(UndoStep::Trashed(files)));
            organiser.emit_change(match error {
                None => Change::Trashed(pictures),
                Some(_) => Change::Files { moved: vec![], removed: pictures },
            });
        });
    }

    /// Shows a toast that offers to repair the names of these pictures, which lack their file ending.
    pub fn offer_to_repair_names(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let text = tn!("files.misnamed", paths.len());
        let toast = toast_builder(&text).button_label(t!("files.repair")).timeout(10).build();
        let weak = Rc::downgrade(self);
        toast.connect_button_clicked(move |_| {
            if let Some(organiser) = weak.upgrade() {
                organiser.repair_names(paths.clone());
            }
        });
        self.queue_toast(toast);
    }

    /// Gives pictures the ending their contents call for (`folder::repaired_path`); Undo puts the
    /// old names back.
    pub(super) fn repair_names(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let renames: Vec<(PathBuf, PathBuf)> = paths
            .into_iter()
            .filter_map(|path| apertiph_core::folder::repaired_path(&path).map(|to| (path, to)))
            .collect();
        self.rename_files(renames, |organiser, result| {
            let text = match (result.errors.first(), result.success_count()) {
                (Some(e), 0) => t!("files.couldnt_repair", error = e),
                _ => result.summary(|count| tn!("files.repaired", count)),
            };
            organiser.report_copy_or_move(&text, result);
        });
    }

    /// Moves each file to its new path (from, to), updates the library's records, then calls `on_result`.
    pub(crate) fn rename_files(
        self: &Rc<Self>,
        renames: Vec<(PathBuf, PathBuf)>,
        on_result: impl FnOnce(&Rc<Self>, CopyMoveResult) + 'static,
    ) {
        let files = renames.iter().map(|(from, _)| from.clone()).collect();
        self.run_when_none_busy(files, move |organiser| async move {
            let result = gio::spawn_blocking(move || {
                let mut result = CopyMoveResult::default();
                for (from, to) in renames {
                    result.copy_or_move(from, to, true);
                }
                result
            })
            .await
            .unwrap_or_else(|_| CopyMoveResult::after_panic());
            let moved = result.moved.clone();
            organiser
                .update_library_records(move |conn| {
                    moved.iter().try_for_each(|(from, to)| library::record_move(conn, from, to))
                })
                .await;
            on_result(&organiser, result);
        });
    }

    /// Updates the library's records after files were changed. If that fails, the next scan does it (it
    /// recognises a file by its fingerprint). The user is told, because marks may be missing until then.
    pub(super) async fn update_library_records(
        self: &Rc<Self>,
        change: impl FnOnce(&Connection) -> rusqlite::Result<()> + Send + 'static,
    ) {
        if let Err(e) = self.writer.run(change).await {
            self.tell_user(&t!("marks.couldnt_save", error = e));
        }
        self.write_due_sidecars();
    }

    /// Tells the user how a change went. With a `step`, the toast has Undo, and the id of the change is
    /// returned.
    pub(super) fn tell_result(self: &Rc<Self>, text: &str, step: Option<UndoStep>) -> Option<undo::ChangeId> {
        match step {
            Some(step) => Some(self.tell_user_with_undo(text, step)),
            None => {
                self.tell_user(text);
                None
            }
        }
    }

    /// Tells the user how copying, moving or renaming went, and tells the pages which files moved.
    pub(crate) fn report_copy_or_move(self: &Rc<Self>, text: &str, result: CopyMoveResult) {
        let CopyMoveResult { moved, copies, .. } = result;
        if moved.is_empty() && copies.is_empty() {
            return self.tell_user(text);
        }
        self.tell_user_with_undo(text, UndoStep::CopiedOrMoved { moved: moved.clone(), copies });
        if !moved.is_empty() {
            self.emit_change(Change::Files { moved, removed: vec![] });
        }
    }
}

/// The path to copy `from` to: `folder/name`, or `folder/stem (2).ext`… if another file has that name. True:
/// the same picture is already there (every byte the same), so no copy is needed. Saving a screenshot twice
/// then makes one copy.
pub(super) fn free_destination(folder: &Path, from: &Path) -> (PathBuf, bool) {
    let name = name_of(from);
    let name_path = Path::new(&name);
    let stem = fsx::stem_of(name_path);
    let extension = name_path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let mut to = folder.join(&name);
    let mut number = 2;
    while fsx::name_taken(&to) {
        if fsx::same_contents(from, &to).unwrap_or(false) {
            return (to, true);
        }
        to = folder.join(format!("{stem} ({number}){extension}"));
        number += 1;
    }
    (to, false)
}

/// Puts a picture and its sidecars in the desktop's trash. Off the main thread, because it may have to wait
/// until the picture has been turned. Returns the files that went there.
pub(super) async fn trash_picture(picture: PathBuf) -> Result<Vec<PathBuf>, String> {
    gio::spawn_blocking(move || trash_picture_blocking(picture))
        .await
        .unwrap_or_else(|_| Err(t!("error.stumbled")))
}

fn trash_picture_blocking(picture: PathBuf) -> Result<Vec<PathBuf>, String> {
    let _file_guard = fsx::lock_file_changes();
    let move_to_trash = |path: &Path| gio::File::for_path(path).trash(gio::Cancellable::NONE);
    let sidecars = sidecars::existing_sidecars(&picture);
    move_to_trash(&picture).map_err(|e| e.to_string())?;
    let mut trashed_files = vec![picture];
    trashed_files.extend(sidecars.into_iter().filter(|sidecar| move_to_trash(sidecar).is_ok()));
    Ok(trashed_files)
}

/// What went in the trash.
#[derive(Default)]
struct TrashResult {
    pictures: Vec<PathBuf>,
    /// Those and their sidecars.
    files: Vec<PathBuf>,
    /// The last error.
    error: Option<String>,
}

impl TrashResult {
    fn after_panic() -> TrashResult {
        TrashResult { error: Some(t!("error.stumbled")), ..TrashResult::default() }
    }
}

/// Puts pictures in the trash, and marks them as such in the library.
fn trash_pictures(pictures: Vec<PathBuf>, library_writer: &library::Writer) -> TrashResult {
    #[cfg(test)]
    std::thread::sleep(std::time::Duration::from_millis(TEST_TRASH_DELAY_MS.load(Ordering::Relaxed)));
    let mut result = TrashResult::default();
    for picture in pictures {
        match trash_picture_blocking(picture.clone()) {
            Ok(files) => {
                result.files.extend(files);
                result.pictures.push(picture);
            }
            Err(e) => result.error = Some(e),
        }
    }
    let trashed_pictures = result.pictures.clone();
    log_if_library_not_updated(
        library_writer.run_and_wait(move |conn| library::mark_trashed(conn, &trashed_pictures)),
    );
    result
}

/// The result of copying or moving several files, collected one file at a time.
#[derive(Default)]
pub(crate) struct CopyMoveResult {
    /// (from, to)
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// The copies made. Also a file that was to be moved, but whose original couldn't be removed.
    pub copies: Vec<PathBuf>,
    /// Why each original that should have gone is still there.
    not_removed_errors: Vec<String>,
    /// The error of each file that couldn't be copied or moved.
    pub errors: Vec<String>,
}

impl CopyMoveResult {
    /// The result when the thread that copied or moved the files panicked.
    pub fn after_panic() -> CopyMoveResult {
        CopyMoveResult { errors: vec![t!("error.stumbled")], ..CopyMoveResult::default() }
    }

    /// Copies or moves one file.
    pub fn copy_or_move(&mut self, from: PathBuf, to: PathBuf, is_move: bool) {
        if !is_move {
            match sidecars::copy_picture(&from, &to) {
                Ok(()) => self.copies.push(to),
                Err(e) => self.errors.push(e.to_string()),
            }
            return;
        }
        match sidecars::move_picture(&from, &to) {
            Ok(Moved::Whole) => self.moved.push((from, to)),
            Ok(Moved::OriginalStays(e)) => {
                self.not_removed_errors.push(e.to_string());
                self.copies.push(to);
            }
            Err(e) => self.errors.push(e.to_string()),
        }
    }

    /// Puts copies in the trash and returns those that went there. An error is added to `errors`.
    pub async fn trash_copies(&mut self, copies: &[PathBuf]) -> Vec<PathBuf> {
        let mut trashed_copies = vec![];
        for copy in copies {
            match trash_picture(copy.clone()).await {
                Ok(_) => trashed_copies.push(copy.clone()),
                Err(e) => self.errors.push(e),
            }
        }
        trashed_copies
    }

    /// The new path of every file that was copied or moved.
    pub fn new_paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.moved.iter().map(|(_, to)| to).chain(&self.copies)
    }

    pub fn success_count(&self) -> usize {
        self.moved.len() + self.copies.len()
    }

    /// The message for the user: `success_text` (called with the number of files) if every file worked, else
    /// the first error. It also says if some originals couldn't be removed.
    pub fn summary(&self, success_text: impl FnOnce(usize) -> String) -> String {
        let success_count = self.success_count();
        let text =
            batch_result_text(success_count, success_count + self.errors.len(), self.errors.first(), || {
                success_text(success_count)
            });
        match self.not_removed_errors.first() {
            Some(e) => tn!("files.originals_stay", self.not_removed_errors.len(), text = text, error = e),
            None => text,
        }
    }
}

/// Does `work` off the main thread. First blocks the window for at most `MAX_UI_PAUSE`: if the work is done
/// by then, nothing else could happen in between. Otherwise waits without blocking. None: `work` panicked.
async fn run_off_thread_wait_briefly<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let running_work = gio::spawn_blocking(move || drop(sender.send(work())));
    if let Ok(result) = receiver.recv_timeout(MAX_UI_PAUSE) {
        return Some(result);
    }
    running_work.await.ok()?;
    receiver.try_recv().ok()
}

/// The message after an action on several files: `success_text` if there was no error, else the error and how
/// many of `total_count` worked.
pub(super) fn batch_result_text(
    success_count: usize,
    total_count: usize,
    error: Option<&String>,
    success_text: impl FnOnce() -> String,
) -> String {
    match error {
        None => success_text(),
        Some(e) => t!("files.partly_done", done = success_count, of = total_count, error = e),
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
        let temp_dir = TempDir::new("batch-copies");
        let copies = [temp_dir.path().join("gone.jpg")];
        let mut result = CopyMoveResult::default();
        let trashed_copies = glib::MainContext::new().block_on(result.trash_copies(&copies));
        assert_eq!((trashed_copies.len(), result.errors.len()), (0, 1));
    }

    /// Moved off a write-protected card: a copy, not a failure, and the words say so.
    #[test]
    fn an_original_that_stays_is_told_of() {
        let temp_dir = TempDir::new("batch");
        let Some(other_disk) = TempDir::on_another_disk("batch") else { return };
        let card_folder = other_disk.path().join("card");
        std::fs::create_dir(&card_folder).unwrap();
        std::fs::write(card_folder.join("a.jpg"), "a").unwrap();
        let set_protected = |is_protected| {
            let mode = if is_protected { 0o555 } else { 0o755 };
            std::fs::set_permissions(&card_folder, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        set_protected(true);
        if std::fs::File::create(card_folder.join("root-may-write")).is_ok() {
            return;
        }
        let to = temp_dir.path().join("a.jpg");
        let mut result = CopyMoveResult::default();
        result.copy_or_move(card_folder.join("a.jpg"), to.clone(), true);
        set_protected(false);
        assert_eq!((result.moved.len(), &result.copies, result.errors.len()), (0, &vec![to], 0));
        assert_ne!(result.summary(|count| format!("{count} moved")), "1 moved");
    }
}
