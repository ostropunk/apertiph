//! Undo: every change Snaps makes when asked (rotating, ratings, favourites, tags, albums,
//! renaming, moving, copying, the trash) goes on one list; Ctrl+Z, or the Undo in that change's
//! toast, takes the latest back. Taking back isn't a change of its own (there's no redo), so
//! pressing Ctrl+Z again takes back the one before.

use std::path::Path;

use super::*;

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
    /// The pictures taken out, with their places in it.
    OutOfAlbum {
        album: i64,
        places: Vec<(PathBuf, i64)>,
    },
    /// (from, to)
    Moved(Vec<(PathBuf, PathBuf)>),
    /// The copies made.
    Copied(Vec<PathBuf>),
    /// The pictures put in the trash.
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
        self.told_of.set(Some(id));
        id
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
        match self.history.take_latest() {
            Some(d) => self.take_back(d),
            None => self.tell(&t!("undo.nothing")),
        }
    }

    /// A toast's Undo: takes back that change, if it hasn't been already.
    fn undo_id(self: &Rc<Self>, id: ChangeId) {
        match self.history.take(id) {
            Some(d) => self.take_back(d),
            None => self.tell(&t!("undo.nothing")),
        }
    }

    /// If the library is locked by something else, the change stays on the list, to try again. After any
    /// other error it doesn't: one that never works would keep the older ones from being taken back.
    fn take_back(self: &Rc<Self>, d: Done) {
        let again = d.clone();
        let undone = t!("undo.undone", text = d.text);
        let conn = &self.conn;
        let changed = |r: rusqlite::Result<()>, paths: &[PathBuf]| match &r {
            Ok(()) => {
                self.tell(&undone);
                self.changed(Change::Undone { moved: vec![], paths: paths.to_vec(), from_trash: false });
            }
            Err(e) => {
                if is_locked(e) {
                    self.history.put_back(again.clone());
                }
                self.tell(&t!("undo.couldnt", error = e));
            }
        };
        // What the sidecars have too.
        let marks = |r: rusqlite::Result<()>, paths: &[PathBuf]| {
            let is_done = r.is_ok();
            changed(r, paths);
            if is_done {
                self.write_sidecars(paths, None);
            }
        };
        match d.step {
            Step::Rotate { files, by } => self.turn_quietly(files, 4 - by, undone),
            Step::Rating(before) => {
                let r = by_value(&before)
                    .iter()
                    .try_for_each(|(n, paths)| library::set_rating(conn, paths, *n).map(|_| ()));
                marks(r, &paths_of(before));
            }
            Step::Favourite(before) => {
                let r = by_value(&before)
                    .iter()
                    .try_for_each(|(on, paths)| library::set_favourite(conn, paths, *on).map(|_| ()));
                marks(r, &paths_of(before));
            }
            Step::Tagged { name, paths } => {
                let r = library::remove_tag(conn, &paths, &name).map(|_| ());
                marks(r, &paths);
            }
            Step::Untagged { name, paths } => {
                let r = library::add_tag(conn, &paths, &name).map(|_| ());
                marks(r, &paths);
            }
            Step::IntoAlbum { album, paths, made } => {
                let r = library::remove_from_album(conn, album, &paths).and_then(|_| {
                    // An album made for these pictures goes with them.
                    let empty = library::albums(conn)?.iter().any(|a| a.id == album && a.count == 0);
                    if made && empty { library::delete_album(conn, album) } else { Ok(()) }
                });
                changed(r, &[]);
            }
            Step::OutOfAlbum { album, places } => {
                let r = library::put_back_in_album(conn, album, &places);
                changed(r, &paths_of(places));
            }
            Step::Moved(pairs) => self.move_back(pairs, undone),
            Step::Copied(copies) => self.trash_quietly(copies, undone),
            Step::Trashed(paths) => self.restore(paths, undone),
            Step::Edited { path, before } => match self.set_edits(&path, before.as_ref()) {
                Ok(true) => self.tell(&undone),
                Err(e) if is_locked(&e) => self.history.put_back(again.clone()),
                _ => {}
            },
        }
    }

    /// Moves files back where they were (renamed or moved), the library's records with them.
    fn move_back(self: &Rc<Self>, pairs: Vec<(PathBuf, PathBuf)>, undone: String) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let back: Vec<(PathBuf, PathBuf)> =
                pairs.iter().map(|(from, to)| (to.clone(), from.clone())).collect();
            let work = back.clone();
            let results = gio::spawn_blocking(move || {
                work.into_iter()
                    .map(|(from, to)| {
                        if to.exists() {
                            return Err(t!("undo.there_again", name = name_of(&to)));
                        }
                        fsx::move_file(&from, &to).map_err(|e| e.to_string())
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let Some(o) = weak.upgrade() else { return };
            let mut moved = vec![];
            let mut error = None;
            for ((from, to), r) in back.into_iter().zip(results) {
                match r {
                    Ok(()) => {
                        log_if_failed(library::moved(&o.conn, &from, &to));
                        // Moved out of the library before: its record waits as missing.
                        log_if_failed(library::came_back(&o.conn, std::slice::from_ref(&to)));
                        moved.push((from, to));
                    }
                    Err(e) => error = Some(e),
                }
            }
            match error {
                Some(e) => o.tell(&t!("undo.couldnt_all", error = e)),
                None => o.tell(&undone),
            }
            let paths = moved.iter().map(|(_, to)| to.clone()).collect();
            o.changed(Change::Undone { moved, paths, from_trash: false });
        });
    }

    /// Copies made by Snaps go to the trash (not deleted: they can come back from there).
    fn trash_quietly(self: &Rc<Self>, copies: Vec<PathBuf>, undone: String) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let mut removed = vec![];
            for p in copies {
                if gio::File::for_path(&p).trash_future(glib::Priority::DEFAULT).await.is_ok() {
                    removed.push(p);
                }
            }
            let Some(o) = weak.upgrade() else { return };
            log_if_failed(library::mark_missing(&o.conn, &removed));
            o.tell(&t!("undo.copies_in_trash", text = undone));
            o.changed(Change::Files { moved: vec![], removed });
        });
    }

    /// Pictures back from the trash, where they were.
    fn restore(self: &Rc<Self>, paths: Vec<PathBuf>, undone: String) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let work = paths.clone();
            let results = gio::spawn_blocking(move || {
                work.iter().map(|p| restore_from(&trash_dirs(p), p)).collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let Some(o) = weak.upgrade() else { return };
            let back: Vec<PathBuf> =
                paths.iter().zip(&results).filter(|(_, r)| r.is_ok()).map(|(p, _)| p.clone()).collect();
            log_if_failed(library::came_back(&o.conn, &back));
            match results.into_iter().find_map(|r| r.err()) {
                Some(e) => o.tell(&t!("undo.couldnt_all", error = e)),
                None => o.tell(&undone),
            }
            o.changed(Change::Undone { moved: vec![], paths: back, from_trash: true });
        });
    }
}

/// Whether the library couldn't be written only because something else was writing it.
fn is_locked(e: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};
    matches!(e.sqlite_error_code(), Some(DatabaseBusy | DatabaseLocked))
}

/// The pictures by the value they had: one write a value, not one a picture.
fn by_value<V: Ord + Copy>(before: &[(PathBuf, V)]) -> std::collections::BTreeMap<V, Vec<PathBuf>> {
    let mut out = std::collections::BTreeMap::<V, Vec<PathBuf>>::new();
    for (p, v) in before {
        out.entry(*v).or_default().push(p.clone());
    }
    out
}

fn paths_of<V>(before: Vec<(PathBuf, V)>) -> Vec<PathBuf> {
    before.into_iter().map(|(p, _)| p).collect()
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
    if path.exists() {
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
    std::fs::rename(&file, path).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(info);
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
            let conn = Rc::new(library::open_in_memory().unwrap());
            let o = Organiser::new(conn, &window, &toasts);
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

    /// Another program has the library locked: Undo says so, and can be asked for again. What only
    /// follows the files is in the log.
    #[test]
    fn window_undo_that_failed_can_be_tried_again() {
        crate::testutil::in_a_window(async |app| {
            let d = TempDir::new("undo-locked");
            let path = d.path().canonicalize().unwrap().join("a.png");
            image::RgbImage::new(8, 8).save(&path).unwrap();
            let db = d.path().join("lib/library.db");
            let conn = library::open(&db).unwrap();
            library::add_root(&conn, path.parent().unwrap()).unwrap();
            library::scan_with(&conn, true, &Default::default()).unwrap();
            let other = library::open(&db).unwrap();
            conn.pragma_update(None, "busy_timeout", 10).unwrap();
            let toasts = adw::ToastOverlay::new();
            let window = adw::ApplicationWindow::builder().application(app).content(&toasts).build();
            let o = Organiser::new(Rc::new(conn), &window, &toasts);
            let paths = vec![path.clone()];
            let rating = || library::marks(&o.conn, &path).unwrap().unwrap().rating;
            let svg = crate::edits::Edits::new((8, 8)).to_svg(None);
            let edits = library::SavedEdits { svg, fingerprint: String::new() };
            library::set_rating(&o.conn, &paths, 4).unwrap();
            o.tell_done("rated", Step::Rating(vec![(path.clone(), 0)]));
            assert!(o.keep_edits(&path, Some(edits)));
            o.tell_done("in the trash", Step::Trashed(vec![]));

            other.execute_batch("BEGIN IMMEDIATE").unwrap();
            let edited = o.history.done.borrow()[1].id;
            o.undo_id(edited);
            let ids = || o.history.done.borrow().iter().map(|d| d.id).collect::<Vec<_>>();
            assert_eq!(ids(), [1, 2, 3], "where it was");
            o.history.take_latest();
            o.undo_last();
            o.undo_id(1);
            assert_eq!((ids(), rating()), (vec![1, 2], 4));
            let logged = Rc::new(Cell::new(0));
            let count = logged.clone();
            let handler =
                glib::log_set_handler(Some("snaps"), glib::LogLevels::LEVEL_WARNING, false, false, {
                    let count = glib::thread_guard::ThreadGuard::new(count);
                    move |_, _, _| count.get_ref().set(count.get_ref().get() + 1)
                });
            let to = path.with_file_name("b.png");
            let (moved, error) = o.rename_files(vec![(path.clone(), to.clone())]);
            assert!(moved.len() == 1 && error.is_none() && logged.get() == 1);
            glib::log_remove_handler(Some("snaps"), handler);
            std::fs::rename(&to, &path).unwrap();

            other.execute_batch("COMMIT").unwrap();
            o.undo_last();
            assert!(library::edits(&o.conn, &path).unwrap().is_none());
            o.undo_last();
            assert_eq!((ids().len(), rating()), (0, 0));
        });
    }

    /// A change that can never be taken back doesn't stand in the way of the ones before it.
    #[test]
    fn window_undo_that_never_works_is_dropped() {
        crate::testutil::in_a_window(async |app| {
            let d = TempDir::new("undo-never");
            let path = d.path().canonicalize().unwrap().join("a.png");
            image::RgbImage::new(8, 8).save(&path).unwrap();
            let conn = library::open(&d.path().join("lib/library.db")).unwrap();
            library::add_root(&conn, path.parent().unwrap()).unwrap();
            library::scan_with(&conn, true, &Default::default()).unwrap();
            let toasts = adw::ToastOverlay::new();
            let window = adw::ApplicationWindow::builder().application(app).content(&toasts).build();
            let o = Organiser::new(Rc::new(conn), &window, &toasts);
            let rating = || library::marks(&o.conn, &path).unwrap().unwrap().rating;
            let left = || o.history.done.borrow().len();
            library::set_rating(&o.conn, std::slice::from_ref(&path), 4).unwrap();
            o.tell_done("rated", Step::Rating(vec![(path.clone(), 0)]));
            // Its album is gone.
            o.tell_done("out", Step::OutOfAlbum { album: 77, places: vec![(path.clone(), 1)] });
            // The library can't keep edits any more.
            o.tell_done("edited", Step::Edited { path: path.clone(), before: None });
            o.conn
                .execute_batch(
                    "INSERT INTO edits (picture, svg, fingerprint) SELECT id, '', '' FROM pictures;
                     CREATE TRIGGER broken BEFORE DELETE ON edits BEGIN SELECT RAISE(ABORT, 'broken'); END;",
                )
                .unwrap();
            o.undo_last();
            assert_eq!((left(), rating()), (2, 4));
            o.undo_last();
            assert_eq!((left(), rating()), (1, 4));
            o.undo_last();
            assert_eq!((left(), rating()), (0, 0));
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
