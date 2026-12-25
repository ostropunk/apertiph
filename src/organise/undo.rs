//! Undo: every change Snaps makes when asked (rotating, ratings, favourites, tags, albums,
//! renaming, moving, copying, the trash) goes on one list; Ctrl+Z, or the Undo in that change's
//! toast, takes the latest back. Taking back isn't a change of its own (there's no redo), so
//! pressing Ctrl+Z again takes back the one before.

use std::path::Path;

use super::files::Batch;
use super::*;
use crate::fsx::Moved;

/// The most changes kept.
const KEEP: usize = 50;

/// A change, with what it takes to put things back.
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
    /// Files put somewhere else: moved or renamed (from, to), and the copies made.
    Placed {
        moved: Vec<(PathBuf, PathBuf)>,
        copies: Vec<PathBuf>,
    },
    /// The files put in the trash: pictures and their sidecars.
    Trashed(Vec<PathBuf>),
}

pub(super) struct Done {
    id: u64,
    /// What was done, as the toast said it.
    text: String,
    step: Step,
}

#[derive(Default)]
pub(super) struct History {
    done: RefCell<Vec<Done>>,
    next: Cell<u64>,
}

impl Organiser {
    /// Says what was done, with Undo, and keeps it for Ctrl+Z.
    pub(super) fn tell_done(self: &Rc<Self>, text: &str, step: Step) {
        let h = &self.history;
        let id = h.next.get() + 1;
        h.next.set(id);
        {
            let mut done = h.done.borrow_mut();
            done.push(Done { id, text: text.to_string(), step });
            if done.len() > KEEP {
                done.remove(0);
            }
        }
        let toast = adw::Toast::builder()
            .title(glib::markup_escape_text(text))
            .button_label(t!("undo.undo"))
            .timeout(5)
            .build();
        let weak = Rc::downgrade(self);
        toast.connect_button_clicked(move |_| {
            if let Some(o) = weak.upgrade() {
                o.undo_id(id);
            }
        });
        self.toast(toast);
        self.notify_if_hidden(text);
        self.announce(text);
    }

    /// Ctrl+Z: takes back the latest change. One of the library that is still being written (it may
    /// have to wait for a scan) counts: this waits behind it, or it would take back the one before.
    pub fn undo_last(self: &Rc<Self>) {
        self.write(
            |_| Ok(()),
            |o, _| {
                let last = o.history.done.borrow_mut().pop();
                match last {
                    Some(d) => o.take_back(d),
                    None => o.tell(&t!("undo.nothing")),
                }
            },
        );
    }

    /// A toast's Undo: takes back that change, if it hasn't been already.
    fn undo_id(self: &Rc<Self>, id: u64) {
        let found = {
            let mut done = self.history.done.borrow_mut();
            done.iter().position(|d| d.id == id).map(|i| done.remove(i))
        };
        if let Some(d) = found {
            self.take_back(d);
        }
    }

    fn take_back(self: &Rc<Self>, d: Done) {
        let undone = t!("undo.undone", text = d.text);
        // Marks as they were: written by `change`, for `paths`.
        type Write = Box<dyn FnOnce(&Connection) -> rusqlite::Result<()> + Send>;
        let marks = |change: Write, paths: Vec<PathBuf>| {
            let undone = undone.clone();
            self.write_marks(paths, change, move |o, r| match r {
                Ok(()) => {
                    o.tell(&undone);
                    o.changed(Change::Marks);
                }
                Err(e) => o.tell(&t!("undo.couldnt", error = e)),
            })
        };
        match d.step {
            Step::Rotate { files, by } => self.turn_quietly(files, 4 - by, undone),
            Step::Rating(before) => {
                let paths = before.iter().map(|(p, _)| p.clone()).collect();
                let put_back = move |c: &Connection| {
                    by_value(&before)
                        .iter()
                        .try_for_each(|(n, paths)| library::set_rating(c, paths, *n).map(drop))
                };
                marks(Box::new(put_back), paths);
            }
            Step::Favourite(before) => {
                let paths = before.iter().map(|(p, _)| p.clone()).collect();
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
                    library::remove_from_album(c, album, &paths)?;
                    // An album made for these pictures goes with them.
                    let empty = library::albums(c)?.iter().any(|a| a.id == album && a.count == 0);
                    if made && empty { library::delete_album(c, album) } else { Ok(()) }
                };
                marks(Box::new(take_out), vec![]);
            }
            Step::OutOfAlbum { album, places } => {
                marks(Box::new(move |c| library::put_back_in_album(c, album, &places)), vec![]);
            }
            Step::Placed { moved, copies } => self.unplace(moved, copies, undone),
            Step::Trashed(paths) => self.restore(paths, undone),
        }
    }

    /// Moves files back where they were (renamed or moved), the library's records with them.
    /// Copies made by Snaps go to the trash (not deleted: they can come back from there).
    fn unplace(self: &Rc<Self>, moved: Vec<(PathBuf, PathBuf)>, copies: Vec<PathBuf>, undone: String) {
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
                library::mark_missing(c, &gone)
            };
            o.keep_up(follow).await;
            let undone = if copies.is_empty() { undone } else { t!("undo.copies_in_trash", text = undone) };
            match back.errors.first() {
                Some(e) => o.tell(&t!("undo.couldnt_all", error = e)),
                None => o.tell(&back.text(|_| undone)),
            }
            o.changed(Change::Files { moved: back.moved, removed });
        });
    }

    /// Pictures back from the trash, where they were.
    fn restore(self: &Rc<Self>, paths: Vec<PathBuf>, undone: String) {
        self.run_to_end(|o| async move {
            let work = paths.clone();
            let results = gio::spawn_blocking(move || {
                work.iter().map(|p| restore_from(&trash_dirs(p), p)).collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let back: Vec<PathBuf> =
                paths.iter().zip(&results).filter(|(_, r)| r.is_ok()).map(|(p, _)| p.clone()).collect();
            o.keep_up(move |c| library::came_back(c, &back)).await;
            match results.into_iter().find_map(|r| r.err()) {
                Some(e) => o.tell(&t!("undo.couldnt_all", error = e)),
                None => o.tell(&undone),
            }
            o.changed(Change::Marks);
        });
    }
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

    /// A picture goes to the trash with its sidecar, when nothing else changes files, and both come
    /// back. (In a process of its own, with a home and so a trash of its own.)
    #[test]
    fn a_sidecar_goes_to_the_trash_and_back_with_its_picture() {
        let d = TempDir::new("trash-home");
        if std::env::var_os("SNAPS_TEST_TRASH").is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "organise::undo::tests::a_sidecar_goes_to_the_trash_and_back_with_its_picture",
                ])
                .env("SNAPS_TEST_TRASH", "1")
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
        let files = [picture.clone(), crate::xmp::sidecar(&picture)];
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
