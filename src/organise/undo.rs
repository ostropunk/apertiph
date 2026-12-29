//! Undo: every change Apertiph makes when asked (rotating, ratings, favourites, tags, albums,
//! renaming, moving, copying, the trash) goes on one list; Ctrl+Z, or the Undo in that change's
//! toast, takes the latest back. Taking back isn't a change of its own (there's no redo), so
//! pressing Ctrl+Z again takes back the one before.

use std::collections::VecDeque;
use std::path::Path;

use super::files::Batch;
use super::*;
use apertiph_core::fsx::Moved;

/// The most changes kept.
const KEEP: usize = 50;

/// A change, with what it takes to put things back.
#[derive(Clone)]
pub(super) enum Step {
    Rotate {
        files: Vec<PathBuf>,
        by: u32,
    },
    /// Each picture's rating / favourite before.
    Rating(Vec<(PathBuf, u8)>),
    Favourite(Vec<(PathBuf, bool)>),
    /// The pictures that got the tag (not those that had it) / lost it.
    Tagged {
        name: String,
        paths: Vec<PathBuf>,
    },
    Untagged {
        name: String,
        paths: Vec<PathBuf>,
    },
    /// The pictures that went into the album (and whether it was made for them).
    IntoAlbum {
        album: i64,
        paths: Vec<PathBuf>,
        made: bool,
    },
    /// The pictures taken out of `album`, with their places in it and in those in it.
    OutOfAlbums {
        album: i64,
        places: Vec<library::AlbumPlace>,
    },
    /// A missing picture's places in albums went to the file the user pointed out.
    PointedTo(library::PointedOut),
    /// Files put somewhere else: moved or renamed (from, to), and the copies made.
    Placed {
        moved: Vec<(PathBuf, PathBuf)>,
        copies: Vec<PathBuf>,
    },
    /// The files put in the trash: pictures and their sidecars.
    Trashed(Vec<PathBuf>),
    /// The picture's quick edits before.
    Edited {
        path: PathBuf,
        before: Option<library::SavedEdits>,
    },
}

/// Which change it is, from the first one made to the last.
pub(super) type ChangeId = u64;

#[derive(Clone)]
pub(super) struct Done {
    id: ChangeId,
    /// What was done, as the toast said it.
    text: String,
    step: Step,
}

#[derive(Default)]
pub(super) struct History {
    done: RefCell<Vec<Done>>,
    next: Cell<ChangeId>,
    /// What Undo was asked for and hasn't begun with (None: the latest change).
    asked_for: RefCell<VecDeque<Option<ChangeId>>>,
    is_taking_back: Cell<bool>,
}

/// Held until a change is taken back: the next Undo begins after that.
struct TakingBack(Rc<Organiser>);

impl Drop for TakingBack {
    fn drop(&mut self) {
        self.0.history.is_taking_back.set(false);
        self.0.undo_next();
    }
}

impl History {
    fn add(&self, text: &str, step: Step) -> ChangeId {
        let id = self.next.get() + 1;
        self.next.set(id);
        let mut done = self.done.borrow_mut();
        done.push(Done { id, text: text.to_string(), step });
        if done.len() > KEEP {
            done.remove(0);
        }
        id
    }

    /// Nothing can be taken back: what was changed isn't there any more.
    pub(super) fn clear(&self) {
        self.done.borrow_mut().clear();
    }

    /// The latest change, off the list.
    fn take_latest(&self) -> Option<Done> {
        self.done.borrow_mut().pop()
    }

    /// That change, off the list; None if it has been taken back.
    fn take(&self, id: ChangeId) -> Option<Done> {
        let mut done = self.done.borrow_mut();
        let i = done.iter().position(|d| d.id == id)?;
        Some(done.remove(i))
    }

    /// A change that couldn't be taken back, where it was on the list: to try again.
    fn put_back(&self, change: Done) {
        let mut done = self.done.borrow_mut();
        let i = done.partition_point(|d| d.id < change.id);
        done.insert(i, change);
    }

    /// What was said of that change; None if it has been taken back.
    pub(super) fn text_of(&self, id: ChangeId) -> Option<String> {
        self.done.borrow().iter().find(|d| d.id == id).map(|d| d.text.clone())
    }
}

impl Organiser {
    /// Says what was done, with Undo, and keeps it for Ctrl+Z.
    pub(super) fn tell_done(self: &Rc<Self>, text: &str, step: Step) -> ChangeId {
        let id = self.history.add(text, step);
        let toast = toast(text).timeout(5).build();
        self.offer_undo(&toast, id);
        self.toast(toast);
        self.notify_if_hidden(text);
        self.told_of.set(Some(id));
        id
    }

    /// Keeps what was done for Ctrl+Z, without a word: more comes of it.
    pub(super) fn remember(&self, text: &str, step: Step) {
        self.history.add(text, step);
    }

    /// Says what went wrong with a change made a while ago: with that change's Undo, unless it has
    /// been taken back. A toast about something newer stays, and this one comes after it.
    pub(super) fn tell_trouble(self: &Rc<Self>, trouble: &str, of: Option<ChangeId>) {
        let change = of.and_then(|id| Some((id, self.history.text_of(id)?)));
        let text = match &change {
            Some((_, what)) => t!("sentence.then", text = what, more = trouble),
            None => trouble.to_string(),
        };
        let toast = toast(&text).timeout(5).build();
        if let Some((id, _)) = change {
            self.offer_undo(&toast, id);
        }
        if of.is_some() && self.told_of.get() == of {
            self.toast(toast);
            self.told_of.set(of);
        } else {
            self.toast_after(toast);
        }
        self.notify_if_hidden(&text);
    }

    /// Gives a toast the Undo of the change it is about.
    fn offer_undo(self: &Rc<Self>, toast: &adw::Toast, id: ChangeId) {
        toast.set_button_label(Some(&t!("undo.undo")));
        let weak = Rc::downgrade(self);
        toast.connect_button_clicked(move |_| {
            if let Some(o) = weak.upgrade() {
                o.undo_id(id);
            }
        });
    }

    /// Ctrl+Z: takes back the latest change.
    pub fn undo_last(self: &Rc<Self>) {
        self.history.asked_for.borrow_mut().push_back(None);
        self.undo_next();
    }

    /// A toast's Undo: takes back that change, if it hasn't been already.
    fn undo_id(self: &Rc<Self>, id: ChangeId) {
        self.history.asked_for.borrow_mut().push_back(Some(id));
        self.undo_next();
    }

    /// One at a time: the change before may be about the file as this one leaves it. It waits behind
    /// the pictures being turned, and what is still being written to the library (which may have to
    /// wait for a scan): those are changes too, later ones.
    fn undo_next(self: &Rc<Self>) {
        let h = &self.history;
        if h.asked_for.borrow().is_empty() || h.is_taking_back.replace(true) {
            return;
        }
        let taking_back = TakingBack(self.clone());
        self.when_none_turned(self.being_turned(), move || {
            let o = taking_back.0.clone();
            o.write(
                |_| Ok(()),
                move |o, _| {
                    let asked_for = o.history.asked_for.borrow_mut().pop_front().flatten();
                    let change = match asked_for {
                        Some(id) => o.history.take(id),
                        None => o.history.take_latest(),
                    };
                    match change {
                        Some(d) => o.take_back(d, Rc::new(taking_back)),
                        None => o.tell(&t!("undo.nothing")),
                    }
                },
            );
        });
    }

    /// If the library is locked by something else, the change stays on the list, to try again. After any
    /// other error it doesn't: one that never works would keep the older ones from being taken back.
    fn take_back(self: &Rc<Self>, d: Done, taking_back: Rc<TakingBack>) {
        let again = d.clone();
        let undone = t!("undo.undone", text = d.text);
        // The library as it was: written by `change`, for the pictures at `paths`.
        type Write = Box<dyn FnOnce(&Connection) -> rusqlite::Result<()> + Send>;
        let done = {
            let (undone, again, taking_back) = (undone.clone(), again.clone(), taking_back.clone());
            move |o: &Rc<Self>, r: rusqlite::Result<()>, paths: Vec<PathBuf>| {
                match r {
                    Ok(()) => {
                        o.tell(&undone);
                        // (The scanner watches those in albums: one may be in one again.)
                        o.changed(Change::Outside);
                        o.changed(Change::Undone { moved: vec![], paths, from_trash: false });
                    }
                    Err(e) => {
                        if is_locked(&e) {
                            o.history.put_back(again);
                        }
                        o.tell(&t!("undo.couldnt", error = e));
                    }
                }
                drop(taking_back);
            }
        };
        // What the sidecars have too.
        let marks = |change: Write, paths: Vec<PathBuf>| {
            let (done, shown) = (done.clone(), paths.clone());
            self.write_marks(paths, change, move |o, r| {
                done(o, r, shown);
                None
            })
        };
        match d.step {
            Step::Rotate { files, by } => self.turn_quietly(files, 4 - by, undone),
            Step::Rating(before) => {
                let paths = paths_of(&before);
                let put_back = move |c: &Connection| {
                    by_value(&before)
                        .iter()
                        .try_for_each(|(n, paths)| library::set_rating(c, paths, *n).map(drop))
                };
                marks(Box::new(put_back), paths);
            }
            Step::Favourite(before) => {
                let paths = paths_of(&before);
                let put_back = move |c: &Connection| {
                    by_value(&before)
                        .iter()
                        .try_for_each(|(on, paths)| library::set_favourite(c, paths, *on).map(drop))
                };
                marks(Box::new(put_back), paths);
            }
            Step::Tagged { name, paths } => {
                let tagged = paths.clone();
                marks(Box::new(move |c| library::remove_tag(c, &tagged, &name).map(drop)), paths);
            }
            Step::Untagged { name, paths } => {
                let untagged = paths.clone();
                marks(Box::new(move |c| library::add_tag(c, &untagged, &name).map(drop)), paths);
            }
            Step::IntoAlbum { album, paths, made } => {
                let take_out = move |c: &Connection| {
                    library::take_back_from_album(c, album, &paths)?;
                    // An album made for these pictures goes with them.
                    let empty = library::is_album_empty(c, album)?;
                    if made && empty { library::delete_album(c, album) } else { Ok(()) }
                };
                self.write(take_out, move |o, r| done(o, r, vec![]));
            }
            Step::OutOfAlbums { album, places } => {
                let paths = places.iter().map(|p| p.path.clone()).collect();
                let put_back = move |c: &Connection| library::put_back_in_albums(c, album, &places);
                self.write(put_back, move |o, r| done(o, r, paths));
            }
            Step::PointedTo(before) => {
                self.write(move |c| library::undo_pointing(c, &before), move |o, r| done(o, r, vec![]));
            }
            Step::Placed { moved, copies } => self.unplace(moved, copies, undone, taking_back),
            Step::Trashed(paths) => self.restore(paths, undone, taking_back),
            Step::Edited { path, before } => self.set_edits(&path, before, move |o, r| {
                match r {
                    Ok(Some(_)) => o.tell(&undone),
                    Err(e) if is_locked(&e) => o.history.put_back(again),
                    _ => {}
                }
                drop(taking_back);
                None
            }),
        }
    }

    /// Moves files back where they were (renamed or moved), the library's records with them.
    /// Copies made by Apertiph go to the trash (not deleted: they can come back from there).
    fn unplace(
        self: &Rc<Self>,
        moved: Vec<(PathBuf, PathBuf)>,
        copies: Vec<PathBuf>,
        undone: String,
        taking_back: Rc<TakingBack>,
    ) {
        self.run_to_end(|o| async move {
            let mut back = gio::spawn_blocking(move || {
                let mut back = Batch::default();
                for (from, to) in moved {
                    if fsx::name_taken(&from) {
                        back.errors.push(t!("undo.there_again", name = name_of(&from)));
                    } else {
                        back.place(to, from, true);
                    }
                }
                back
            })
            .await
            .unwrap_or_else(|_| Batch::stumbled());
            let removed = back.trash_copies(&copies).await;
            let (moved, gone) = (back.moved.clone(), removed.clone());
            let follow = move |c: &Connection| {
                for (from, to) in &moved {
                    library::moved(c, from, to)?;
                    // Moved out of the library before: its record waits as missing.
                    library::came_back(c, std::slice::from_ref(to))?;
                }
                library::mark_trashed(c, &gone)
            };
            o.keep_up(follow).await;
            let undone = if copies.is_empty() { undone } else { t!("undo.copies_in_trash", text = undone) };
            match back.errors.first() {
                Some(e) => o.tell(&t!("undo.couldnt_all", error = e)),
                None => o.tell(&back.text(|_| undone)),
            }
            let paths = back.moved.iter().map(|(_, to)| to.clone()).collect();
            if !removed.is_empty() {
                o.changed(Change::Files { moved: vec![], removed });
            }
            o.changed(Change::Undone { moved: back.moved, paths, from_trash: false });
            drop(taking_back);
        });
    }

    /// Pictures back from the trash, where they were.
    fn restore(self: &Rc<Self>, paths: Vec<PathBuf>, undone: String, taking_back: Rc<TakingBack>) {
        self.run_to_end(|o| async move {
            let work = paths.clone();
            let results = gio::spawn_blocking(move || {
                work.iter().map(|p| restore_from(&trash_dirs(p), p)).collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let back: Vec<PathBuf> =
                paths.iter().zip(&results).filter(|(_, r)| r.is_ok()).map(|(p, _)| p.clone()).collect();
            let there = back.clone();
            o.keep_up(move |c| library::came_back(c, &there)).await;
            match results.into_iter().find_map(|r| r.err()) {
                Some(e) => o.tell(&t!("undo.couldnt_all", error = e)),
                None => o.tell(&undone),
            }
            o.changed(Change::Undone { moved: vec![], paths: back, from_trash: true });
            drop(taking_back);
        });
    }
}

/// Whether the library couldn't be written only because something else was writing it.
fn is_locked(e: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};
    matches!(e.sqlite_error_code(), Some(DatabaseBusy | DatabaseLocked))
}

fn paths_of<V>(before: &[(PathBuf, V)]) -> Vec<PathBuf> {
    before.iter().map(|(p, _)| p.clone()).collect()
}

/// The pictures by the value they had: one write a value, not one a picture.
fn by_value<V: Ord + Copy>(before: &[(PathBuf, V)]) -> std::collections::BTreeMap<V, Vec<PathBuf>> {
    let mut out = std::collections::BTreeMap::<V, Vec<PathBuf>>::new();
    for (p, v) in before {
        out.entry(*v).or_default().push(p.clone());
    }
    out
}

/// The trash folders a file may have gone to: the home trash, and the trash at the top of
/// another disk (`.Trash-UID`, `.Trash/UID`), per the freedesktop trash spec.
fn trash_dirs(path: &Path) -> Vec<(PathBuf, Option<PathBuf>)> {
    let mut dirs = vec![(glib::user_data_dir().join("Trash"), None)];
    use std::os::unix::fs::MetadataExt;
    let uid = std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0);
    for top in path.ancestors().skip(1) {
        for t in [top.join(format!(".Trash-{uid}")), top.join(".Trash").join(uid.to_string())] {
            if t.is_dir() {
                dirs.push((t, Some(top.to_path_buf())));
            }
        }
    }
    dirs
}

/// Puts `path` back from the trash: its newest entry in `dirs` (each a trash folder, and the top
/// its entries' paths are relative to, None for absolute paths).
fn restore_from(dirs: &[(PathBuf, Option<PathBuf>)], path: &Path) -> Result<(), String> {
    if fsx::name_taken(path) {
        return Err(t!("undo.there_again", name = name_of(path)));
    }
    let mut best: Option<(String, PathBuf, PathBuf)> = None; // (deleted when, info, file)
    for (dir, top) in dirs {
        let Ok(entries) = std::fs::read_dir(dir.join("info")) else { continue };
        for e in entries.flatten() {
            let info = e.path();
            let Some(name) =
                info.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".trashinfo"))
            else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(&info) else { continue };
            let field = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)).map(str::trim);
            let Some(orig) = field("Path=").map(unescape) else { continue };
            let orig = match top {
                Some(t) if !orig.starts_with('/') => t.join(&orig),
                _ => PathBuf::from(&orig),
            };
            if orig != path {
                continue;
            }
            let when = field("DeletionDate=").unwrap_or_default().to_string();
            if best.as_ref().is_none_or(|(w, ..)| when > *w) {
                best = Some((when, info.clone(), dir.join("files").join(name)));
            }
        }
    }
    let (_, info, file) = best.ok_or_else(|| t!("undo.not_in_trash", name = name_of(path)))?;
    match fsx::move_file(&file, path).map_err(|e| e.to_string())? {
        Moved::Whole => {
            let _ = std::fs::remove_file(info);
        }
        // It is back, and in the trash too.
        Moved::OriginalStays(_) => {}
    }
    Ok(())
}

/// A trashinfo path: %XX escapes undone.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// Each id takes back its own change, whatever was made or taken back since.
    #[test]
    fn a_change_is_undone_by_its_own_id() {
        let history = History::default();
        let trashed = |name: &str| Step::Trashed(vec![PathBuf::from(name)]);
        let first = history.add("first", trashed("1.jpg"));
        let second = history.add("second", trashed("2.jpg"));
        assert_eq!(history.text_of(first).as_deref(), Some("first"));
        let taken = history.take(first).unwrap();
        assert!(matches!(taken.step, Step::Trashed(p) if p == [PathBuf::from("1.jpg")]));
        // Gone: not the one that is the latest now instead.
        assert!(history.take(first).is_none() && history.text_of(first).is_none());
        assert_eq!(history.take_latest().map(|d| d.id), Some(second));
        assert!(history.take_latest().is_none());
        // An id isn't used again.
        assert!(history.add("third", trashed("3.jpg")) > second);
    }

    /// A sidecar that couldn't be written, for a change made a while ago: what was said since stays,
    /// with its Undo, and this comes after it.
    #[test]
    fn window_trouble_with_an_older_change_waits() {
        crate::testutil::in_a_window(async |app| {
            let toasts = adw::ToastOverlay::new();
            let window = adw::ApplicationWindow::builder().application(app).content(&toasts).build();
            let conn = Rc::new(library::TABLES.open_in_memory().unwrap());
            let o = Organiser::new(
                conn,
                library::Writer::start(&library::TABLES, library::default_path()),
                &window,
                &toasts,
            );
            let up =
                || o.toasts_up.borrow().iter().map(|t| t.title().unwrap_or_default()).collect::<Vec<_>>();
            let first = o.tell_done("first", Step::Trashed(vec![]));
            o.tell_trouble("trouble", Some(first));
            let with_trouble = t!("sentence.then", text = "first", more = "trouble");
            assert_eq!(up(), [with_trouble.as_str()], "in place of what was said of it");
            o.tell_done("second", Step::Trashed(vec![]));
            o.tell_trouble("trouble", Some(first));
            assert_eq!(up(), ["second", with_trouble.as_str()]);
        });
    }

    /// The library at `db`, with one picture of 8 × 8, and an organiser for it.
    fn with_a_picture(app: &adw::Application, d: &TempDir, db: &Path) -> (Rc<Organiser>, PathBuf) {
        let path = d.path().canonicalize().unwrap().join("a.png");
        image::RgbImage::new(8, 8).save(&path).unwrap();
        let conn = library::open(db).unwrap();
        library::add_root(&conn, path.parent().unwrap()).unwrap();
        library::scan_with(&conn, true, &Default::default()).unwrap();
        let toasts = adw::ToastOverlay::new();
        let window = adw::ApplicationWindow::builder().application(app).content(&toasts).build();
        let reading = Rc::new(library::TABLES.open_to_read(db).unwrap());
        (
            Organiser::new(
                reading,
                library::Writer::start(&library::TABLES, db.to_path_buf()),
                &window,
                &toasts,
            ),
            path,
        )
    }

    /// Another program has the library locked: Undo says so, and can be asked for again. What only
    /// follows the files is told.
    #[test]
    fn window_undo_that_failed_can_be_tried_again() {
        crate::testutil::in_a_window(async |app| {
            let d = TempDir::new("undo-locked");
            let db = d.path().join("lib/library.db");
            let (o, path) = with_a_picture(app, &d, &db);
            let other = library::open(&db).unwrap();
            let less_patient = |c: &Connection| c.pragma_update(None, "busy_timeout", 10);
            o.writer.run(less_patient).await.unwrap();
            let rating = || library::marks(&o.conn, &path).unwrap().unwrap().rating;
            let svg = apertiph_core::edits::Edits::new((8, 8)).to_svg(None);
            let edits = library::SavedEdits { svg, fingerprint: String::new() };
            library::set_rating(&other, std::slice::from_ref(&path), 4).unwrap();
            o.tell_done("rated", Step::Rating(vec![(path.clone(), 0)]));
            o.keep_edits(&path, Some(edits), |is_kept| assert!(is_kept));
            o.all_done().await;
            o.tell_done("in the trash", Step::Trashed(vec![]));

            other.execute_batch("BEGIN IMMEDIATE").unwrap();
            let edited = o.history.done.borrow()[1].id;
            o.undo_id(edited);
            o.all_done().await;
            let ids = || o.history.done.borrow().iter().map(|d| d.id).collect::<Vec<_>>();
            assert_eq!(ids(), [1, 2, 3], "where it was");
            o.history.take_latest();
            o.undo_last();
            o.all_done().await;
            o.undo_id(1);
            o.all_done().await;
            assert_eq!((ids(), rating()), (vec![1, 2], 4));
            let to = path.with_file_name("b.png");
            let moved = Rc::new(Cell::new(0));
            let m = moved.clone();
            o.rename_files(vec![(path.clone(), to.clone())], move |_, batch| m.set(batch.moved.len()));
            o.all_done().await;
            assert_eq!(moved.get(), 1);
            assert_eq!(o.toasts_up.borrow().len(), 1, "that the library doesn't know it yet");
            std::fs::rename(&to, &path).unwrap();

            other.execute_batch("COMMIT").unwrap();
            o.undo_last();
            o.all_done().await;
            assert!(library::edits(&o.conn, &path).unwrap().is_none());
            o.undo_last();
            o.all_done().await;
            assert_eq!((ids().len(), rating()), (0, 0));
        });
    }

    /// Ctrl+Z again and again, faster than the work goes: the changes are taken back from the last one
    /// to the first, each once the one after it is.
    #[test]
    fn window_undo_goes_one_change_at_a_time() {
        crate::testutil::in_a_window(async |app| {
            let d = TempDir::new("undo-quick");
            let db = d.path().join("lib/library.db");
            let (o, path) = with_a_picture(app, &d, &db);
            image::RgbImage::new(30, 20).save(&path).unwrap();
            let marks = |path: &Path| library::marks(&o.conn, path).unwrap().unwrap();
            let size = || image::image_dimensions(&path).unwrap();
            let rate = |n: u8| {
                let (paths, before) = (vec![path.clone()], vec![(path.clone(), marks(&path).rating)]);
                o.write(
                    move |c| library::set_rating(c, &paths, n),
                    move |o, _| {
                        o.tell_done("rated", Step::Rating(before));
                    },
                );
            };
            // A turn that isn't done yet is the latest change.
            rate(4);
            o.all_done().await;
            o.turn(vec![path.clone()], 1, None);
            o.undo_last();
            o.all_done().await;
            assert_eq!((size(), marks(&path).rating), ((30, 20), 4));
            o.undo_last();
            o.all_done().await;
            assert_eq!(marks(&path).rating, 0);

            // Edits, others, and a turn: the first ones come back as they were, not turned.
            let hidden = |x: f64| {
                use apertiph_core::edits::{Colour, Cover, Edits, Item, Rect};
                let mut edits = Edits::new((30, 20));
                let area = Rect { x, y: 0.0, w: 5.0, h: 5.0 };
                edits.items.push(Item::Hide { area, cover: Cover::Solid(Colour::BLACK) });
                let fingerprint = library::whole_fingerprint_now(&path);
                library::SavedEdits { svg: edits.to_svg(None), fingerprint }
            };
            let first = hidden(0.0);
            for edits in [&first, &hidden(20.0)] {
                o.keep_edits(&path, Some(edits.clone()), |is_kept| assert!(is_kept));
                o.all_done().await;
            }
            o.turn(vec![path.clone()], 1, None);
            o.all_done().await;
            // (The file is turned back only after a while.)
            let (busy, is_busy) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _alone = fsx::change_files();
                busy.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(300));
            });
            is_busy.recv().unwrap();
            o.undo_last();
            o.undo_last();
            o.all_done().await;
            assert_eq!(size(), (30, 20));
            assert_eq!(library::edits(&o.conn, &path).unwrap().unwrap().svg, first.svg);

            // Rated, then renamed: the rating goes back to the picture by its name then.
            rate(5);
            o.all_done().await;
            o.rename_files(vec![(path.clone(), path.with_file_name("b.png"))], |o, batch| {
                o.files_placed("renamed", batch);
            });
            o.all_done().await;
            o.undo_last();
            o.undo_last();
            o.all_done().await;
            assert_eq!(marks(&path).rating, 0);
        });
    }

    /// Moved or renamed while it and others are being turned: what hides a part of it turns with it.
    #[test]
    fn window_undo_a_picture_moved_while_it_is_turned_keeps_its_edits() {
        crate::testutil::in_a_window(async |app| {
            let d = TempDir::new("turn-move");
            let db = d.path().join("lib/library.db");
            let (o, path) = with_a_picture(app, &d, &db);
            let folder = path.parent().unwrap().to_path_buf();
            // Others are turned after it, which takes a while.
            let large: Vec<PathBuf> = (0..8).map(|i| folder.join(format!("large{i}.png"))).collect();
            large.iter().for_each(|p| image::RgbImage::new(2000, 1500).save(p).unwrap());
            let mut edits = apertiph_core::edits::Edits::new((8, 8));
            let area = apertiph_core::edits::Rect { x: 0.0, y: 0.0, w: 2.0, h: 2.0 };
            let cover = apertiph_core::edits::Cover::Solid(apertiph_core::edits::Colour::BLACK);
            edits.items.push(apertiph_core::edits::Item::Hide { area, cover });
            let fingerprint = library::whole_fingerprint_now(&path);
            let saved = library::SavedEdits { svg: edits.to_svg(None), fingerprint };
            o.keep_edits(&path, Some(saved), |is_kept| assert!(is_kept));
            o.all_done().await;
            edits.turn(1, (0, 0));
            let mut path = path;
            for way in ["renamed", "moved"] {
                o.turn([vec![path.clone()], large.clone()].concat(), 1, None);
                glib::timeout_future(std::time::Duration::from_millis(100)).await;
                assert!(o.being_turned().contains(&path));
                let to = folder.join(way).join("a.png");
                std::fs::create_dir(to.parent().unwrap()).unwrap();
                if way == "moved" {
                    o.place_all(vec![path.clone()], to.parent().unwrap().to_path_buf(), true);
                } else {
                    o.rename_files(vec![(path.clone(), to.clone())], |o, batch| o.files_placed("", batch));
                }
                o.all_done().await;
                assert!(to.exists());
                let saved = library::edits(&o.conn, &to).unwrap().unwrap();
                assert_eq!(saved.svg, edits.to_svg(None), "{way}");
                assert!(saved.are_made_on(&library::whole_fingerprint_now(&to)), "{way}");
                edits.turn(1, (0, 0));
                path = to;
            }
        });
    }

    /// A change that can never be taken back doesn't stand in the way of the ones before it.
    #[test]
    fn window_undo_that_never_works_is_dropped() {
        crate::testutil::in_a_window(async |app| {
            let d = TempDir::new("undo-never");
            let db = d.path().join("lib/library.db");
            let (o, path) = with_a_picture(app, &d, &db);
            let conn = library::open(&db).unwrap();
            let rating = || library::marks(&o.conn, &path).unwrap().unwrap().rating;
            let left = || o.history.done.borrow().len();
            library::set_rating(&conn, std::slice::from_ref(&path), 4).unwrap();
            o.tell_done("rated", Step::Rating(vec![(path.clone(), 0)]));
            // Its album is gone.
            let place =
                library::AlbumPlace { album: 77, path: path.clone(), position: 1, stands_in_for: None };
            o.tell_done("out", Step::OutOfAlbums { album: 77, places: vec![place] });
            // The library can't keep edits any more.
            o.tell_done("edited", Step::Edited { path: path.clone(), before: None });
            conn.execute_batch(
                "INSERT INTO edits (picture, svg, fingerprint) SELECT id, '', '' FROM pictures;
                 CREATE TRIGGER broken BEFORE DELETE ON edits BEGIN SELECT RAISE(ABORT, 'broken'); END;",
            )
            .unwrap();
            for so_far in [(2, 4), (1, 4), (0, 0)] {
                o.undo_last();
                o.all_done().await;
                assert_eq!((left(), rating()), so_far);
            }
        });
    }

    #[test]
    fn the_oldest_changes_are_forgotten() {
        let history = History::default();
        let ids: Vec<ChangeId> =
            (0..KEEP + 2).map(|i| history.add(&i.to_string(), Step::Trashed(vec![]))).collect();
        assert!(history.text_of(ids[1]).is_none());
        assert_eq!(history.text_of(ids[2]).as_deref(), Some("2"));
    }

    /// A picture goes to the trash with its sidecar, when nothing else changes files, and both come
    /// back. (In a process of its own, with a home and so a trash of its own.)
    #[test]
    fn a_sidecar_goes_to_the_trash_and_back_with_its_picture() {
        let d = TempDir::new("trash-home");
        if std::env::var_os("APERTIPH_TEST_TRASH").is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "organise::undo::tests::a_sidecar_goes_to_the_trash_and_back_with_its_picture",
                ])
                .env("APERTIPH_TEST_TRASH", "1")
                .env("HOME", d.path())
                .env("XDG_DATA_HOME", d.path().join("data"))
                .env("GIO_USE_VFS", "local")
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
            return;
        }
        let home = PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap());
        assert_eq!(glib::user_data_dir(), home, "never the user's own trash");
        std::fs::create_dir_all(&home).unwrap();
        let folder = home.parent().unwrap().join("Pictures");
        std::fs::create_dir(&folder).unwrap();
        let picture = folder.join("a.cr2");
        let files = [picture.clone(), apertiph_core::xmp::sidecar(&picture)];
        for file in &files {
            std::fs::write(file, "x").unwrap();
        }
        let changing = fsx::change_files();
        let given = picture.clone();
        let trashing =
            std::thread::spawn(move || glib::MainContext::new().block_on(super::files::trash(given)));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(picture.exists(), "trashed in the middle of another change");
        drop(changing);
        assert_eq!(trashing.join().unwrap().unwrap(), files);
        assert!(files.iter().all(|file| !file.exists()));
        for file in &files {
            restore_from(&trash_dirs(file), file).unwrap();
        }
        assert!(files.iter().all(|file| file.exists()));
    }

    #[test]
    fn unescapes_trash_paths() {
        assert_eq!(unescape("/home/me/My%20Pictures/%C3%A5.jpg"), "/home/me/My Pictures/å.jpg");
        assert_eq!(unescape("/a/100%"), "/a/100%");
    }

    /// The newest entry for the path comes back; the info file goes.
    #[test]
    fn restores_from_a_trash_folder() {
        let d = TempDir::new("undo-trash");
        let trash = d.path().join("Trash");
        std::fs::create_dir_all(trash.join("info")).unwrap();
        std::fs::create_dir_all(trash.join("files")).unwrap();
        let pics = d.path().join("My Pictures");
        std::fs::create_dir_all(&pics).unwrap();
        let orig = pics.join("a.jpg");
        let escaped = orig.to_string_lossy().replace(' ', "%20");
        for (name, when, body) in
            [("a.jpg", "2026-12-01T10:00:00", "old"), ("a.2.jpg", "2026-12-13T10:00:00", "new")]
        {
            std::fs::write(trash.join("files").join(name), body).unwrap();
            std::fs::write(
                trash.join("info").join(format!("{name}.trashinfo")),
                format!("[Trash Info]\nPath={escaped}\nDeletionDate={when}\n"),
            )
            .unwrap();
        }
        let dirs = vec![(trash.clone(), None)];
        restore_from(&dirs, &orig).unwrap();
        assert_eq!(std::fs::read_to_string(&orig).unwrap(), "new");
        assert!(!trash.join("info/a.2.jpg.trashinfo").exists());
        assert!(trash.join("info/a.jpg.trashinfo").exists());
        // It's there now: not again.
        assert!(restore_from(&dirs, &orig).is_err());
        // Nothing for another path.
        assert!(restore_from(&dirs, &pics.join("b.jpg")).is_err());
    }
}
