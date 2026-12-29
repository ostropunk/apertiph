//! Undo. Every change that the user asks for (rotating, ratings, favourites, tags, albums, quick edits,
//! renaming, moving, copying, the trash) goes on one list. Ctrl+Z takes back the latest change; the Undo
//! button in a toast takes back the change that the toast is about. Undoing isn't a change of its own (there
//! is no redo), so pressing Ctrl+Z again takes back the change before.

use std::collections::VecDeque;
use std::path::Path;

use super::files::CopyMoveResult;
use super::*;
use apertiph_core::fsx::Moved;

/// The most changes kept.
const MAX_UNDOABLE_CHANGES: usize = 50;

/// A change, with what is needed to undo it.
#[derive(Clone)]
pub(super) enum UndoStep {
    Turned {
        files: Vec<PathBuf>,
        quarter_turns: u32,
    },
    /// The rating, or whether it was a favourite, that each picture had before.
    Rating(Vec<(PathBuf, u8)>),
    Favourite(Vec<(PathBuf, bool)>),
    /// The pictures that got the tag (not those that already had it), or that lost it.
    Tagged {
        name: String,
        paths: Vec<PathBuf>,
    },
    Untagged {
        name: String,
        paths: Vec<PathBuf>,
    },
    /// The pictures that went into the album (and whether it was made for them).
    AddedToAlbum {
        album_id: i64,
        paths: Vec<PathBuf>,
        is_new_album: bool,
    },
    /// Pictures were taken out of an album and the albums inside it. `places`: where they were.
    RemovedFromAlbums {
        album_id: i64,
        memberships: Vec<library::AlbumMembership>,
    },
    /// The user chose a file for a missing picture, and the picture's places in albums and its marks went to
    /// it.
    Relinked(library::Replacement),
    /// Files were moved or renamed (from, to), or copied.
    CopiedOrMoved {
        moved: Vec<(PathBuf, PathBuf)>,
        copies: Vec<PathBuf>,
    },
    /// The files put in the trash: pictures and their sidecars.
    Trashed(Vec<PathBuf>),
    /// The picture's quick edits before.
    Edited {
        path: PathBuf,
        edits_before: Option<library::SavedEdits>,
    },
}

/// The number of a change. A later change has a higher number, and no number is used twice.
pub(super) type ChangeId = u64;

#[derive(Clone)]
pub(super) struct UndoableChange {
    id: ChangeId,
    /// What was done, as the toast said it.
    text: String,
    step: UndoStep,
}

#[derive(Default)]
pub(super) struct History {
    changes: RefCell<Vec<UndoableChange>>,
    last_id: Cell<ChangeId>,
    /// The requests for Undo that haven't been started yet: the change to undo, or None for the latest.
    waiting_requests: RefCell<VecDeque<Option<ChangeId>>>,
    is_undoing: Cell<bool>,
}

/// Exists while a change is being undone. When it is dropped, the next Undo starts.
struct UndoGuard(Rc<Organiser>);

impl Drop for UndoGuard {
    fn drop(&mut self) {
        self.0.history.is_undoing.set(false);
        self.0.start_next_undo();
    }
}

impl History {
    fn add(&self, text: &str, step: UndoStep) -> ChangeId {
        let id = self.last_id.get() + 1;
        self.last_id.set(id);
        let mut changes = self.changes.borrow_mut();
        changes.push(UndoableChange { id, text: text.to_string(), step });
        if changes.len() > MAX_UNDOABLE_CHANGES {
            changes.remove(0);
        }
        id
    }

    /// Forgets all changes. For when the library they were made to has been replaced.
    pub(super) fn clear(&self) {
        self.changes.borrow_mut().clear();
    }

    /// Removes the latest change from the list and returns it.
    fn take_latest(&self) -> Option<UndoableChange> {
        self.changes.borrow_mut().pop()
    }

    /// Removes the change with this id from the list and returns it. None if it isn't there any more.
    fn take_by_id(&self, id: ChangeId) -> Option<UndoableChange> {
        let mut changes = self.changes.borrow_mut();
        let i = changes.iter().position(|change| change.id == id)?;
        Some(changes.remove(i))
    }

    /// Puts a change that couldn't be undone back where it was on the list, so that the user can try again.
    fn put_back(&self, change: UndoableChange) {
        let mut changes = self.changes.borrow_mut();
        let i = changes.partition_point(|other| other.id < change.id);
        changes.insert(i, change);
    }

    /// The text that the toast showed for this change. None if the change isn't on the list any more.
    pub(super) fn text_of(&self, id: ChangeId) -> Option<String> {
        self.changes.borrow().iter().find(|change| change.id == id).map(|change| change.text.clone())
    }
}

impl Organiser {
    /// Shows a toast that says what was done, with an Undo button, and adds the change to the Undo list.
    pub(super) fn tell_user_with_undo(self: &Rc<Self>, text: &str, step: UndoStep) -> ChangeId {
        let id = self.history.add(text, step);
        let toast = toast_builder(text).timeout(5).build();
        self.add_undo_button(&toast, id);
        self.show_toast(toast);
        self.notify_if_hidden(text);
        self.latest_toast_change.set(Some(id));
        id
    }

    /// Adds a change to the Undo list without a toast. For the first part of an action whose last part shows
    /// one.
    pub(super) fn add_undo_step(&self, text: &str, step: UndoStep) {
        self.history.add(text, step);
    }

    /// Tells the user of a problem with a change made earlier (its sidecar couldn't be written). The toast
    /// has that change's Undo, unless it is undone already. If the current toast is about something newer,
    /// this one comes after it.
    pub(super) fn tell_problem_with_change(self: &Rc<Self>, problem: &str, change_id: Option<ChangeId>) {
        let change = change_id.and_then(|id| Some((id, self.history.text_of(id)?)));
        let text = match &change {
            Some((_, change_text)) => t!("sentence.then", text = change_text, more = problem),
            None => problem.to_string(),
        };
        let toast = toast_builder(&text).timeout(5).build();
        if let Some((id, _)) = change {
            self.add_undo_button(&toast, id);
        }
        if change_id.is_some() && self.latest_toast_change.get() == change_id {
            self.show_toast(toast);
            self.latest_toast_change.set(change_id);
        } else {
            self.queue_toast(toast);
        }
        self.notify_if_hidden(&text);
    }

    /// Gives a toast the Undo of the change it is about.
    fn add_undo_button(self: &Rc<Self>, toast: &adw::Toast, id: ChangeId) {
        toast.set_button_label(Some(&t!("undo.undo")));
        let weak = Rc::downgrade(self);
        toast.connect_button_clicked(move |_| {
            if let Some(organiser) = weak.upgrade() {
                organiser.undo_change(id);
            }
        });
    }

    /// Ctrl+Z: takes back the latest change.
    pub fn undo_latest(self: &Rc<Self>) {
        self.history.waiting_requests.borrow_mut().push_back(None);
        self.start_next_undo();
    }

    /// A toast's Undo: takes back that change, if it hasn't been already.
    fn undo_change(self: &Rc<Self>, id: ChangeId) {
        self.history.waiting_requests.borrow_mut().push_back(Some(id));
        self.start_next_undo();
    }

    /// Starts the next waiting Undo, if none is running. One at a time, because an earlier change may need
    /// the file as this Undo leaves it. First waits for pictures being turned and for changes still being
    /// written to the library (which may wait for a scan): those are later changes, and must be on the list
    /// first.
    fn start_next_undo(self: &Rc<Self>) {
        let history = &self.history;
        if history.waiting_requests.borrow().is_empty() || history.is_undoing.replace(true) {
            return;
        }
        let undo_guard = UndoGuard(self.clone());
        self.when_none_busy(self.busy_files(), move || {
            let organiser = undo_guard.0.clone();
            organiser.change_library(
                |_| Ok(()),
                move |organiser, _| {
                    let requested_id = organiser.history.waiting_requests.borrow_mut().pop_front().flatten();
                    let change = match requested_id {
                        Some(id) => organiser.history.take_by_id(id),
                        None => organiser.history.take_latest(),
                    };
                    match change {
                        Some(change) => organiser.carry_out_undo(change, Rc::new(undo_guard)),
                        None => organiser.tell_user(&t!("undo.nothing")),
                    }
                },
            );
        });
    }

    /// Undoes a change. If another program has the library locked, the change goes back on the list, so that
    /// the user can try again. After any other error it doesn't: a change that can never be undone would
    /// block the older ones.
    fn carry_out_undo(self: &Rc<Self>, change: UndoableChange, undo_guard: Rc<UndoGuard>) {
        let change_for_retry = change.clone();
        let undone_text = t!("undo.undone", text = change.text);
        // Writes the old values back into the library.
        type LibraryWriteFn = Box<dyn FnOnce(&Connection) -> rusqlite::Result<()> + Send>;
        let report_and_finish = {
            let (undone_text, change_for_retry, undo_guard) =
                (undone_text.clone(), change_for_retry.clone(), undo_guard.clone());
            move |organiser: &Rc<Self>, result: rusqlite::Result<()>, paths: Vec<PathBuf>| {
                match result {
                    Ok(()) => {
                        organiser.tell_user(&undone_text);
                        // The scanner also watches pictures that are in albums, and Undo may have put one
                        // back in an album.
                        organiser.emit_change(Change::OutsideEntriesAdded);
                        organiser.emit_change(Change::Undone {
                            moved: vec![],
                            pictures: paths,
                            is_from_trash: false,
                        });
                    }
                    Err(e) => {
                        if is_locked(&e) {
                            organiser.history.put_back(change_for_retry);
                        }
                        organiser.tell_user(&t!("undo.couldnt", error = e));
                    }
                }
                drop(undo_guard);
            }
        };
        // For ratings, favourites and tags, which are in the sidecars too.
        let undo_marks = |change: LibraryWriteFn, paths: Vec<PathBuf>| {
            let (report_and_finish, reported_paths) = (report_and_finish.clone(), paths.clone());
            self.change_marks(paths, change, move |organiser, result| {
                report_and_finish(organiser, result, reported_paths);
                None
            })
        };
        match change.step {
            UndoStep::Turned { files, quarter_turns } => {
                self.undo_turn(files, 4 - quarter_turns, undone_text)
            }
            UndoStep::Rating(ratings_before) => {
                let paths = paths_of(&ratings_before);
                let restore_ratings = move |conn: &Connection| {
                    group_by_value(&ratings_before)
                        .iter()
                        .try_for_each(|(rating, paths)| library::set_rating(conn, paths, *rating).map(drop))
                };
                undo_marks(Box::new(restore_ratings), paths);
            }
            UndoStep::Favourite(favourites_before) => {
                let paths = paths_of(&favourites_before);
                let restore_favourites = move |conn: &Connection| {
                    group_by_value(&favourites_before).iter().try_for_each(|(is_favourite, paths)| {
                        library::set_favourite(conn, paths, *is_favourite).map(drop)
                    })
                };
                undo_marks(Box::new(restore_favourites), paths);
            }
            UndoStep::Tagged { name, paths } => {
                let tagged_pictures = paths.clone();
                undo_marks(
                    Box::new(move |conn| library::remove_tag(conn, &tagged_pictures, &name).map(drop)),
                    paths,
                );
            }
            UndoStep::Untagged { name, paths } => {
                let untagged_pictures = paths.clone();
                undo_marks(
                    Box::new(move |conn| library::add_tag(conn, &untagged_pictures, &name).map(drop)),
                    paths,
                );
            }
            UndoStep::AddedToAlbum { album_id, paths, is_new_album } => {
                let remove_pictures = move |conn: &Connection| {
                    library::undo_add_to_album(conn, album_id, &paths)?;
                    // An album made for these pictures goes with them.
                    let is_empty = library::is_album_empty(conn, album_id)?;
                    if is_new_album && is_empty { library::delete_album(conn, album_id) } else { Ok(()) }
                };
                self.change_library(remove_pictures, move |organiser, result| {
                    report_and_finish(organiser, result, vec![])
                });
            }
            UndoStep::RemovedFromAlbums { album_id, memberships } => {
                let paths = memberships.iter().map(|membership| membership.path.clone()).collect();
                let put_back_pictures =
                    move |conn: &Connection| library::put_back_in_albums(conn, album_id, &memberships);
                self.change_library(put_back_pictures, move |organiser, result| {
                    report_and_finish(organiser, result, paths)
                });
            }
            UndoStep::Relinked(undo_info) => {
                self.change_library(
                    move |conn| library::undo_replacement(conn, &undo_info),
                    move |organiser, result| report_and_finish(organiser, result, vec![]),
                );
            }
            UndoStep::CopiedOrMoved { moved, copies } => {
                self.undo_copy_or_move(moved, copies, undone_text, undo_guard)
            }
            UndoStep::Trashed(files) => self.restore_from_trash(files, undone_text, undo_guard),
            UndoStep::Edited { path, edits_before } => {
                self.save_edits_without_toast(&path, edits_before, move |organiser, result| {
                    match result {
                        Ok(Some(_)) => organiser.tell_user(&undone_text),
                        Err(e) if is_locked(&e) => organiser.history.put_back(change_for_retry),
                        _ => {}
                    }
                    drop(undo_guard);
                    None
                })
            }
        }
    }

    /// Moves files back where they were (renamed or moved), the library's records with them.
    /// Copies made by Apertiph go to the trash (not deleted: they can come back from there).
    fn undo_copy_or_move(
        self: &Rc<Self>,
        moved: Vec<(PathBuf, PathBuf)>,
        copies: Vec<PathBuf>,
        undone_text: String,
        undo_guard: Rc<UndoGuard>,
    ) {
        self.run_to_end(|organiser| async move {
            let mut move_result = gio::spawn_blocking(move || {
                let mut move_result = CopyMoveResult::default();
                for (from, to) in moved {
                    if fsx::name_taken(&from) {
                        move_result.errors.push(t!("undo.there_again", name = name_of(&from)));
                    } else {
                        move_result.copy_or_move(to, from, true);
                    }
                }
                move_result
            })
            .await
            .unwrap_or_else(|_| CopyMoveResult::after_panic());
            let trashed_copies = move_result.trash_copies(&copies).await;
            let (moved, copies_to_mark) = (move_result.moved.clone(), trashed_copies.clone());
            let update_records = move |conn: &Connection| {
                for (from, to) in &moved {
                    library::record_move(conn, from, to)?;
                    // If the file had been moved out of the library's folders, its record is marked as
                    // missing.
                    library::mark_present(conn, std::slice::from_ref(to))?;
                }
                library::mark_trashed(conn, &copies_to_mark)
            };
            organiser.update_library_records(update_records).await;
            let undone_text =
                if copies.is_empty() { undone_text } else { t!("undo.copies_in_trash", text = undone_text) };
            match move_result.errors.first() {
                Some(e) => organiser.tell_user(&t!("undo.couldnt_all", error = e)),
                None => organiser.tell_user(&move_result.summary(|_| undone_text)),
            }
            let paths = move_result.moved.iter().map(|(_, path)| path.clone()).collect();
            if !trashed_copies.is_empty() {
                organiser.emit_change(Change::Files { moved: vec![], removed: trashed_copies });
            }
            organiser.emit_change(Change::Undone {
                moved: move_result.moved,
                pictures: paths,
                is_from_trash: false,
            });
            drop(undo_guard);
        });
    }

    /// Moves files back from the trash to where they were.
    fn restore_from_trash(
        self: &Rc<Self>,
        files: Vec<PathBuf>,
        undone_text: String,
        undo_guard: Rc<UndoGuard>,
    ) {
        self.run_to_end(|organiser| async move {
            let files_to_restore = files.clone();
            let results = gio::spawn_blocking(move || {
                files_to_restore
                    .iter()
                    .map(|file| catch_panic(|| restore_file_from_trash(&trash_folders(file), file)))
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_else(|_| vec![Err(t!("error.stumbled"))]);
            let restored_files: Vec<PathBuf> = files
                .iter()
                .zip(&results)
                .filter(|(_, result)| result.is_ok())
                .map(|(file, _)| file.clone())
                .collect();
            let files_to_mark = restored_files.clone();
            organiser.update_library_records(move |conn| library::mark_present(conn, &files_to_mark)).await;
            match results.into_iter().find_map(|result| result.err()) {
                Some(e) => organiser.tell_user(&t!("undo.couldnt_all", error = e)),
                None => organiser.tell_user(&undone_text),
            }
            organiser.emit_change(Change::Undone {
                moved: vec![],
                pictures: restored_files,
                is_from_trash: true,
            });
            drop(undo_guard);
        });
    }
}

/// Whether the library couldn't be written only because something else was writing it.
fn is_locked(e: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};
    matches!(e.sqlite_error_code(), Some(DatabaseBusy | DatabaseLocked))
}

fn paths_of<V>(values_before: &[(PathBuf, V)]) -> Vec<PathBuf> {
    values_before.iter().map(|(path, _)| path.clone()).collect()
}

/// Groups the pictures by the value they had, so that the library is written once per value, not once per
/// picture.
fn group_by_value<V: Ord + Copy>(
    values_before: &[(PathBuf, V)],
) -> std::collections::BTreeMap<V, Vec<PathBuf>> {
    let mut paths_by_value = std::collections::BTreeMap::<V, Vec<PathBuf>>::new();
    for (path, value) in values_before {
        paths_by_value.entry(*value).or_default().push(path.clone());
    }
    paths_by_value
}

/// The trash folders a file may have gone to: the home trash, and the trash at the top of
/// another disk (`.Trash-UID`, `.Trash/UID`), per the freedesktop trash spec.
fn trash_folders(path: &Path) -> Vec<(PathBuf, Option<PathBuf>)> {
    let mut folders = vec![(glib::user_data_dir().join("Trash"), None)];
    use std::os::unix::fs::MetadataExt;
    let uid = std::fs::metadata("/proc/self").map(|metadata| metadata.uid()).unwrap_or(0);
    for top_folder in path.ancestors().skip(1) {
        for trash_folder in
            [top_folder.join(format!(".Trash-{uid}")), top_folder.join(".Trash").join(uid.to_string())]
        {
            if trash_folder.is_dir() {
                folders.push((trash_folder, Some(top_folder.to_path_buf())));
            }
        }
    }
    folders
}

/// Puts `path` back from the trash: its newest entry in `trash_folders`. With each trash folder comes the
/// folder that the paths of its entries are relative to (None: they are absolute).
fn restore_file_from_trash(trash_folders: &[(PathBuf, Option<PathBuf>)], path: &Path) -> Result<(), String> {
    if fsx::name_taken(path) {
        return Err(t!("undo.there_again", name = name_of(path)));
    }
    let mut newest_entry: Option<(String, PathBuf, PathBuf)> = None; // (deleted when, info, file)
    for (trash_folder, top_folder) in trash_folders {
        let Ok(entries) = std::fs::read_dir(trash_folder.join("info")) else { continue };
        for entry in entries.flatten() {
            let info_file = entry.path();
            let Some(name) = info_file
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(".trashinfo"))
            else {
                continue;
            };
            let Ok(info_text) = std::fs::read_to_string(&info_file) else { continue };
            let field = |key: &str| info_text.lines().find_map(|line| line.strip_prefix(key)).map(str::trim);
            let Some(path_text) = field("Path=").map(decode_percent) else { continue };
            let original_path = match top_folder {
                Some(top_folder) if !path_text.starts_with('/') => top_folder.join(&path_text),
                _ => PathBuf::from(&path_text),
            };
            if original_path != path {
                continue;
            }
            let deleted_at = field("DeletionDate=").unwrap_or_default().to_string();
            if newest_entry.as_ref().is_none_or(|(newest_deleted_at, ..)| deleted_at > *newest_deleted_at) {
                newest_entry = Some((deleted_at, info_file.clone(), trash_folder.join("files").join(name)));
            }
        }
    }
    let (_, info_file, trashed_file) =
        newest_entry.ok_or_else(|| t!("undo.not_in_trash", name = name_of(path)))?;
    match fsx::move_file(&trashed_file, path).map_err(|e| e.to_string())? {
        Moved::Whole => {
            let _ = std::fs::remove_file(info_file);
        }
        // It is back, and in the trash too.
        Moved::OriginalStays(_) => {}
    }
    Ok(())
}

/// Decodes the %XX escapes in a path from a `.trashinfo` file.
fn decode_percent(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(byte) = text.get(i + 1..i + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                decoded.push(byte);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// Each id takes back its own change, whatever was made or taken back since.
    #[test]
    fn a_change_is_undone_by_its_own_id() {
        let history = History::default();
        let trashed_step = |name: &str| UndoStep::Trashed(vec![PathBuf::from(name)]);
        let first_id = history.add("first", trashed_step("1.jpg"));
        let second_id = history.add("second", trashed_step("2.jpg"));
        assert_eq!(history.text_of(first_id).as_deref(), Some("first"));
        let taken_change = history.take_by_id(first_id).unwrap();
        assert!(matches!(taken_change.step, UndoStep::Trashed(paths) if paths == [PathBuf::from("1.jpg")]));
        // It is gone, and asking for it again doesn't give the latest change instead.
        assert!(history.take_by_id(first_id).is_none() && history.text_of(first_id).is_none());
        assert_eq!(history.take_latest().map(|change| change.id), Some(second_id));
        assert!(history.take_latest().is_none());
        // An id isn't used again.
        assert!(history.add("third", trashed_step("3.jpg")) > second_id);
    }

    /// A sidecar for an earlier change couldn't be written. The toast of a newer change stays, with its Undo,
    /// and the message about the sidecar comes after it.
    #[test]
    fn window_trouble_with_an_older_change_waits() {
        crate::testutil::in_a_window(async |app| {
            let toast_overlay = adw::ToastOverlay::new();
            let window = adw::ApplicationWindow::builder().application(app).content(&toast_overlay).build();
            let conn = Rc::new(library::TABLES.open_in_memory().unwrap());
            let organiser = Organiser::new(
                conn,
                library::Writer::start(&library::TABLES, library::default_path()),
                &window,
                &toast_overlay,
            );
            let current_titles = || {
                organiser
                    .current_toasts
                    .borrow()
                    .iter()
                    .map(|toast| toast.title().unwrap_or_default())
                    .collect::<Vec<_>>()
            };
            let first_id = organiser.tell_user_with_undo("first", UndoStep::Trashed(vec![]));
            organiser.tell_problem_with_change("trouble", Some(first_id));
            let text_with_problem = t!("sentence.then", text = "first", more = "trouble");
            assert_eq!(current_titles(), [text_with_problem.as_str()], "in place of what was said of it");
            organiser.tell_user_with_undo("second", UndoStep::Trashed(vec![]));
            organiser.tell_problem_with_change("trouble", Some(first_id));
            assert_eq!(current_titles(), ["second", text_with_problem.as_str()]);
        });
    }

    /// Makes a library at `library_path` with one 8 × 8 picture. Returns an organiser for it and the
    /// picture's path.
    fn organiser_with_picture(
        app: &adw::Application,
        temp_dir: &TempDir,
        library_path: &Path,
    ) -> (Rc<Organiser>, PathBuf) {
        let path = temp_dir.path().canonicalize().unwrap().join("a.png");
        image::RgbImage::new(8, 8).save(&path).unwrap();
        let conn = library::open(library_path).unwrap();
        library::add_root(&conn, path.parent().unwrap()).unwrap();
        library::scan_with(&conn, true, &Default::default()).unwrap();
        let toast_overlay = adw::ToastOverlay::new();
        let window = adw::ApplicationWindow::builder().application(app).content(&toast_overlay).build();
        let reading_conn = Rc::new(library::TABLES.open_to_read(library_path).unwrap());
        (
            Organiser::new(
                reading_conn,
                library::Writer::start(&library::TABLES, library_path.to_path_buf()),
                &window,
                &toast_overlay,
            ),
            path,
        )
    }

    /// Another program has the library locked: Undo says so, and can be tried again. Renaming a file still
    /// works, and the user is told that the library couldn't record it.
    #[test]
    fn window_undo_that_failed_can_be_tried_again() {
        crate::testutil::in_a_window(async |app| {
            let temp_dir = TempDir::new("undo-locked");
            let library_path = temp_dir.path().join("lib/library.db");
            let (organiser, path) = organiser_with_picture(app, &temp_dir, &library_path);
            let other_conn = library::open(&library_path).unwrap();
            let shorten_busy_timeout = |conn: &Connection| conn.pragma_update(None, "busy_timeout", 10);
            organiser.writer.run(shorten_busy_timeout).await.unwrap();
            let rating = || library::marks_of(&organiser.conn, &path).unwrap().unwrap().rating;
            let svg = apertiph_core::edits::Edits::new((8, 8)).to_svg(None);
            let saved_edits = library::SavedEdits { svg, fingerprint: String::new() };
            library::set_rating(&other_conn, std::slice::from_ref(&path), 4).unwrap();
            organiser.tell_user_with_undo("rated", UndoStep::Rating(vec![(path.clone(), 0)]));
            organiser.save_edits(&path, Some(saved_edits), |is_saved| assert!(is_saved));
            organiser.wait_until_idle().await;
            organiser.tell_user_with_undo("in the trash", UndoStep::Trashed(vec![]));

            other_conn.execute_batch("BEGIN IMMEDIATE").unwrap();
            let edited_id = organiser.history.changes.borrow()[1].id;
            organiser.undo_change(edited_id);
            organiser.wait_until_idle().await;
            let change_ids =
                || organiser.history.changes.borrow().iter().map(|change| change.id).collect::<Vec<_>>();
            assert_eq!(change_ids(), [1, 2, 3], "where it was");
            organiser.history.take_latest();
            organiser.undo_latest();
            organiser.wait_until_idle().await;
            organiser.undo_change(1);
            organiser.wait_until_idle().await;
            assert_eq!((change_ids(), rating()), (vec![1, 2], 4));
            let new_path = path.with_file_name("b.png");
            let moved_count = Rc::new(Cell::new(0));
            let reported_count = moved_count.clone();
            organiser.rename_files(vec![(path.clone(), new_path.clone())], move |_, result| {
                reported_count.set(result.moved.len())
            });
            organiser.wait_until_idle().await;
            assert_eq!(moved_count.get(), 1);
            assert_eq!(organiser.current_toasts.borrow().len(), 1, "that the library doesn't know it yet");
            std::fs::rename(&new_path, &path).unwrap();

            other_conn.execute_batch("COMMIT").unwrap();
            organiser.undo_latest();
            organiser.wait_until_idle().await;
            assert!(library::edits_of(&organiser.conn, &path).unwrap().is_none());
            organiser.undo_latest();
            organiser.wait_until_idle().await;
            assert_eq!((change_ids().len(), rating()), (0, 0));
        });
    }

    /// Ctrl+Z is pressed again and again, faster than the work is done. The changes are undone from the last
    /// to the first, one at a time.
    #[test]
    fn window_undo_goes_one_change_at_a_time() {
        crate::testutil::in_a_window(async |app| {
            let temp_dir = TempDir::new("undo-quick");
            let library_path = temp_dir.path().join("lib/library.db");
            let (organiser, path) = organiser_with_picture(app, &temp_dir, &library_path);
            image::RgbImage::new(30, 20).save(&path).unwrap();
            let marks = |path: &Path| library::marks_of(&organiser.conn, path).unwrap().unwrap();
            let picture_size = || image::image_dimensions(&path).unwrap();
            let rate = |rating: u8| {
                let (paths, ratings_before) = (vec![path.clone()], vec![(path.clone(), marks(&path).rating)]);
                organiser.change_library(
                    move |conn| library::set_rating(conn, &paths, rating),
                    move |organiser, _| {
                        organiser.tell_user_with_undo("rated", UndoStep::Rating(ratings_before));
                    },
                );
            };
            // A turn that isn't done yet is the latest change.
            rate(4);
            organiser.wait_until_idle().await;
            organiser.turn_files(vec![path.clone()], 1, None);
            organiser.undo_latest();
            organiser.wait_until_idle().await;
            assert_eq!((picture_size(), marks(&path).rating), ((30, 20), 4));
            organiser.undo_latest();
            organiser.wait_until_idle().await;
            assert_eq!(marks(&path).rating, 0);

            // Save edits, then other edits, then turn the picture. Undoing the turn and the second edits
            // gives back the first edits as they were, not turned.
            let edits_hiding_at = |x: f64| {
                use apertiph_core::edits::{Colour, Cover, Edits, Item, Rect};
                let mut edits = Edits::new((30, 20));
                let area = Rect { x, y: 0.0, w: 5.0, h: 5.0 };
                edits.items.push(Item::HiddenArea { area, cover: Cover::Solid(Colour::BLACK) });
                let fingerprint = library::whole_file_fingerprint(&path);
                library::SavedEdits { svg: edits.to_svg(None), fingerprint }
            };
            let first_edits = edits_hiding_at(0.0);
            for edits in [&first_edits, &edits_hiding_at(20.0)] {
                organiser.save_edits(&path, Some(edits.clone()), |is_saved| assert!(is_saved));
                organiser.wait_until_idle().await;
            }
            organiser.turn_files(vec![path.clone()], 1, None);
            organiser.wait_until_idle().await;
            // (The file is turned back only after a while.)
            let (started_sender, started_receiver) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _file_guard = fsx::lock_file_changes();
                started_sender.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(300));
            });
            started_receiver.recv().unwrap();
            organiser.undo_latest();
            organiser.undo_latest();
            organiser.wait_until_idle().await;
            assert_eq!(picture_size(), (30, 20));
            assert_eq!(library::edits_of(&organiser.conn, &path).unwrap().unwrap().svg, first_edits.svg);

            // Rated, then renamed: the rating goes back to the picture by its name then.
            rate(5);
            organiser.wait_until_idle().await;
            organiser.rename_files(
                vec![(path.clone(), path.with_file_name("b.png"))],
                |organiser, result| {
                    organiser.report_copy_or_move("renamed", result);
                },
            );
            organiser.wait_until_idle().await;
            organiser.undo_latest();
            organiser.undo_latest();
            organiser.wait_until_idle().await;
            assert_eq!(marks(&path).rating, 0);
        });
    }

    /// A picture is moved or renamed while it and others are being turned. The edit that hides a part of it
    /// turns with it.
    #[test]
    fn window_undo_a_picture_moved_while_it_is_turned_keeps_its_edits() {
        crate::testutil::in_a_window(async |app| {
            let temp_dir = TempDir::new("turn-move");
            let library_path = temp_dir.path().join("lib/library.db");
            let (organiser, path) = organiser_with_picture(app, &temp_dir, &library_path);
            let folder = path.parent().unwrap().to_path_buf();
            // Others are turned after it, which takes a while.
            let large_pictures: Vec<PathBuf> = (0..8).map(|i| folder.join(format!("large{i}.png"))).collect();
            large_pictures.iter().for_each(|path| image::RgbImage::new(2000, 1500).save(path).unwrap());
            let mut edits = apertiph_core::edits::Edits::new((8, 8));
            let area = apertiph_core::edits::Rect { x: 0.0, y: 0.0, w: 2.0, h: 2.0 };
            let cover = apertiph_core::edits::Cover::Solid(apertiph_core::edits::Colour::BLACK);
            edits.items.push(apertiph_core::edits::Item::HiddenArea { area, cover });
            let fingerprint = library::whole_file_fingerprint(&path);
            let saved_edits = library::SavedEdits { svg: edits.to_svg(None), fingerprint };
            organiser.save_edits(&path, Some(saved_edits), |is_saved| assert!(is_saved));
            organiser.wait_until_idle().await;
            edits.turn(1, (0, 0));
            let mut path = path;
            for action in ["renamed", "moved"] {
                organiser.turn_files([vec![path.clone()], large_pictures.clone()].concat(), 1, None);
                glib::timeout_future(std::time::Duration::from_millis(100)).await;
                assert!(organiser.busy_files().contains(&path));
                let new_path = folder.join(action).join("a.png");
                std::fs::create_dir(new_path.parent().unwrap()).unwrap();
                if action == "moved" {
                    organiser.copy_or_move_pictures(
                        vec![path.clone()],
                        new_path.parent().unwrap().to_path_buf(),
                        true,
                    );
                } else {
                    organiser.rename_files(vec![(path.clone(), new_path.clone())], |organiser, result| {
                        organiser.report_copy_or_move("", result)
                    });
                }
                organiser.wait_until_idle().await;
                assert!(new_path.exists());
                let saved_edits = library::edits_of(&organiser.conn, &new_path).unwrap().unwrap();
                assert_eq!(saved_edits.svg, edits.to_svg(None), "{action}");
                assert!(saved_edits.were_made_on(&library::whole_file_fingerprint(&new_path)), "{action}");
                edits.turn(1, (0, 0));
                path = new_path;
            }
        });
    }

    /// A change that can never be taken back doesn't stand in the way of the ones before it.
    #[test]
    fn window_undo_that_never_works_is_dropped() {
        crate::testutil::in_a_window(async |app| {
            let temp_dir = TempDir::new("undo-never");
            let library_path = temp_dir.path().join("lib/library.db");
            let (organiser, path) = organiser_with_picture(app, &temp_dir, &library_path);
            let conn = library::open(&library_path).unwrap();
            let rating = || library::marks_of(&organiser.conn, &path).unwrap().unwrap().rating;
            let change_count = || organiser.history.changes.borrow().len();
            library::set_rating(&conn, std::slice::from_ref(&path), 4).unwrap();
            organiser.tell_user_with_undo("rated", UndoStep::Rating(vec![(path.clone(), 0)]));
            // Its album is gone.
            let membership =
                library::AlbumMembership { album: 77, path: path.clone(), position: 1, stands_in_for: None };
            organiser.tell_user_with_undo(
                "out",
                UndoStep::RemovedFromAlbums { album_id: 77, memberships: vec![membership] },
            );
            // The library can't keep edits any more.
            organiser
                .tell_user_with_undo("edited", UndoStep::Edited { path: path.clone(), edits_before: None });
            conn.execute_batch(
                "INSERT INTO edits (picture, svg, fingerprint) SELECT id, '', '' FROM pictures;
                 CREATE TRIGGER broken BEFORE DELETE ON edits BEGIN SELECT RAISE(ABORT, 'broken'); END;",
            )
            .unwrap();
            for expected in [(2, 4), (1, 4), (0, 0)] {
                organiser.undo_latest();
                organiser.wait_until_idle().await;
                assert_eq!((change_count(), rating()), expected);
            }
        });
    }

    #[test]
    fn the_oldest_changes_are_forgotten() {
        let history = History::default();
        let ids: Vec<ChangeId> = (0..MAX_UNDOABLE_CHANGES + 2)
            .map(|i| history.add(&i.to_string(), UndoStep::Trashed(vec![])))
            .collect();
        assert!(history.text_of(ids[1]).is_none());
        assert_eq!(history.text_of(ids[2]).as_deref(), Some("2"));
    }

    /// A picture goes to the trash with its sidecar, when nothing else changes files, and both come
    /// back. (In a process of its own, with a home and so a trash of its own.)
    #[test]
    fn a_sidecar_goes_to_the_trash_and_back_with_its_picture() {
        let temp_dir = TempDir::new("trash-home");
        if std::env::var_os("APERTIPH_TEST_TRASH").is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "organise::undo::tests::a_sidecar_goes_to_the_trash_and_back_with_its_picture",
                ])
                .env("APERTIPH_TEST_TRASH", "1")
                .env("HOME", temp_dir.path())
                .env("XDG_DATA_HOME", temp_dir.path().join("data"))
                .env("GIO_USE_VFS", "local")
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
            return;
        }
        let data_home = PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap());
        assert_eq!(glib::user_data_dir(), data_home, "never the user's own trash");
        std::fs::create_dir_all(&data_home).unwrap();
        let folder = data_home.parent().unwrap().join("Pictures");
        std::fs::create_dir(&folder).unwrap();
        let picture = folder.join("a.cr2");
        let files = [picture.clone(), apertiph_core::xmp::sidecar_path(&picture)];
        for file in &files {
            std::fs::write(file, "x").unwrap();
        }
        let file_guard = fsx::lock_file_changes();
        let picture_to_trash = picture.clone();
        let trash_thread = std::thread::spawn(move || {
            glib::MainContext::new().block_on(super::files::trash_picture(picture_to_trash))
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(picture.exists(), "trashed in the middle of another change");
        drop(file_guard);
        assert_eq!(trash_thread.join().unwrap().unwrap(), files);
        assert!(files.iter().all(|file| !file.exists()));
        for file in &files {
            restore_file_from_trash(&trash_folders(file), file).unwrap();
        }
        assert!(files.iter().all(|file| file.exists()));
    }

    #[test]
    fn unescapes_trash_paths() {
        assert_eq!(decode_percent("/home/me/My%20Pictures/%C3%A5.jpg"), "/home/me/My Pictures/å.jpg");
        assert_eq!(decode_percent("/a/100%"), "/a/100%");
    }

    /// The newest entry for the path comes back; the info file goes.
    #[test]
    fn restores_from_a_trash_folder() {
        let temp_dir = TempDir::new("undo-trash");
        let trash_folder = temp_dir.path().join("Trash");
        std::fs::create_dir_all(trash_folder.join("info")).unwrap();
        std::fs::create_dir_all(trash_folder.join("files")).unwrap();
        let pictures_folder = temp_dir.path().join("My Pictures");
        std::fs::create_dir_all(&pictures_folder).unwrap();
        let original_path = pictures_folder.join("a.jpg");
        let escaped_path = original_path.to_string_lossy().replace(' ', "%20");
        for (name, deleted_at, contents) in
            [("a.jpg", "2026-12-01T10:00:00", "old"), ("a.2.jpg", "2026-12-13T10:00:00", "new")]
        {
            std::fs::write(trash_folder.join("files").join(name), contents).unwrap();
            std::fs::write(
                trash_folder.join("info").join(format!("{name}.trashinfo")),
                format!("[Trash Info]\nPath={escaped_path}\nDeletionDate={deleted_at}\n"),
            )
            .unwrap();
        }
        let trash_folders = vec![(trash_folder.clone(), None)];
        restore_file_from_trash(&trash_folders, &original_path).unwrap();
        assert_eq!(std::fs::read_to_string(&original_path).unwrap(), "new");
        assert!(!trash_folder.join("info/a.2.jpg.trashinfo").exists());
        assert!(trash_folder.join("info/a.jpg.trashinfo").exists());
        // It's there now: not again.
        assert!(restore_file_from_trash(&trash_folders, &original_path).is_err());
        // Nothing for another path.
        assert!(restore_file_from_trash(&trash_folders, &pictures_folder.join("b.jpg")).is_err());
    }
}
