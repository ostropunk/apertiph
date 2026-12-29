//! Turning the picture on screen: it turns at once, and its file (see `turn`) once the keys
//! rest a moment, so that three presses make one turn of the file. Moving on to another
//! picture turns the file at once.

use super::*;
use apertiph_core::turn;

/// How long the keys rest before the file is turned.
const SETTLE: Duration = Duration::from_millis(700);

#[derive(Default)]
pub(super) struct TurnsOnScreen {
    /// The picture on screen, and the showing it belongs to (`Viewer::shown`).
    path: RefCell<Option<PathBuf>>,
    session: Cell<u64>,
    /// Quarter turns the file has had (or is having) since the picture on screen was read.
    file: Cell<u32>,
    /// The file is having the last of them now.
    is_turning_file: Cell<bool>,
    /// Quarter turns on screen that the file hasn't had yet.
    pending: Cell<u32>,
    timer: RefCell<Option<glib::SourceId>>,
    /// Said that this picture's format can't be turned (once a picture).
    said_unsupported: Cell<bool>,
}

impl Viewer {
    /// The `pic` group's turns are the viewer's: on screen at once, the file a moment later.
    pub(super) fn override_turn_actions(self: &Rc<Self>, group: &gio::SimpleActionGroup) {
        for (name, by) in [("turn-right", 1), ("turn-left", 3)] {
            group.add_action(&ui::action_once(name, self, move |v| v.turn(by)));
        }
        // Undo: turns on screen that the file hasn't had yet just go; else the last turn.
        group.add_action(&ui::action_once("undo", self, |v| {
            if v.turns.pending.get() != 0 {
                v.stop_turn_timer();
                v.turns.pending.set(0);
                v.show_turns();
                v.announce(&t!("rotate.back"));
            } else {
                v.organiser.undo_last();
            }
        }));
    }

    fn turn(self: &Rc<Self>, by: u32) {
        let path = match self.target_paths() {
            Ok(paths) => paths.into_iter().next(),
            Err(why) => return self.organiser.tell(&why),
        };
        let Some(path) = path else { return };
        if self.canvas.image_size().is_none() {
            return;
        }
        let t = &self.turns;
        t.pending.set((t.pending.get() + by) % 4);
        self.show_turns();
        let degrees = (t.file.get() + t.pending.get()) % 4 * 90;
        if !turn::can_turn(&path) {
            let format =
                decode::name_by_path(&path).map(str::to_string).unwrap_or_else(|| t!("rotate.this_kind"));
            if self.turns.said_unsupported.replace(true) {
                self.announce(&t!("rotate.degrees_screen", degrees = degrees));
            } else {
                self.organiser.tell(&t!("rotate.unsupported", format = format));
            }
            return;
        }
        self.announce(&t!("rotate.degrees", degrees = degrees));
        self.stop_turn_timer();
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(SETTLE, move || {
            if let Some(v) = weak.upgrade() {
                v.turns.timer.borrow_mut().take();
                v.flush_turns();
            }
        });
        *t.timer.borrow_mut() = Some(id);
    }

    fn stop_turn_timer(&self) {
        if let Some(id) = self.turns.timer.borrow_mut().take() {
            id.remove();
        }
    }

    fn show_turns(&self) {
        self.canvas.set_turns(self.turns.file.get() + self.turns.pending.get());
        self.canvas.set_zoom(None);
        self.update_zoom_label();
    }

    /// The file gets the turns on screen.
    pub fn flush_turns(self: &Rc<Self>) {
        self.stop_turn_timer();
        let t = &self.turns;
        let n = t.pending.get();
        let Some(path) = t.path.borrow().clone() else { return };
        if n == 0 || !turn::can_turn(&path) {
            return;
        }
        t.pending.set(0);
        t.file.set((t.file.get() + n) % 4);
        t.is_turning_file.set(true);
        self.organiser.turn(vec![path], n, Some(t.session.get()));
    }

    /// Another picture is about to be shown: the one before gets its turns, and isn't kept
    /// read the old way round.
    pub(super) fn settle_turns(self: &Rc<Self>) {
        self.flush_turns();
        let t = &self.turns;
        if let Some(p) = t.path.borrow_mut().take() {
            if t.file.get() != 0 {
                self.forget(&p);
            }
        }
        t.file.set(0);
        t.is_turning_file.set(false);
        t.pending.set(0);
    }

    /// The viewer turned the shown picture on screen, and its file is following.
    pub(super) fn is_turning_file(&self) -> bool {
        self.turns.is_turning_file.get()
    }

    /// The shown picture was read again, as its file is now.
    pub(super) fn starts_unturned(&self) {
        if self.turns.file.replace(0) != 0 {
            self.show_turns();
        }
    }

    pub(super) fn begin_turns(&self, path: &Path) {
        *self.turns.path.borrow_mut() = Some(path.to_path_buf());
        self.turns.session.set(self.shown.get());
        self.turns.said_unsupported.set(false);
    }

    /// Files were turned (see `Change::Turned`).
    pub(super) fn files_turned(
        self: &Rc<Self>,
        done: &[PathBuf],
        after: &[Turns],
        failed: &[PathBuf],
        by: u32,
        viewer: Option<u64>,
    ) {
        let current = self.current();
        let t = &self.turns;
        let is_current = |p: &PathBuf| Some(p) == current.as_ref();
        if viewer.is_some() && viewer == Some(t.session.get()) {
            // The viewer's own, for the picture on screen: it is already turned there.
            if failed.iter().any(is_current) {
                t.file.set((t.file.get() + 4 - by) % 4);
                self.show_turns();
            }
            if done.iter().any(is_current) {
                self.turned_info();
            }
            t.is_turning_file.set(false);
            self.load_next();
            return;
        }
        // Turned by others (the grid, Undo), or for an earlier showing.
        for (p, after) in done.iter().zip(after) {
            // One read since its file was turned is as it should be (and one being read now is
            // looked at when it comes: see `loaded`).
            let is_as_before = match self.cache.borrow().get(p) {
                Some(Entry::Ready(l)) => l.turns.count < after.count,
                Some(Entry::Failed(..)) => false,
                None => false,
            };
            if !is_as_before {
                continue;
            }
            if is_current(p) {
                t.file.set((t.file.get() + by) % 4);
                self.show_turns();
                self.turned_info();
            } else {
                self.cache.borrow_mut().remove(p);
            }
        }
        self.load_next();
    }

    /// The info panel after the file on screen was turned: its size, and its dimensions.
    fn turned_info(&self) {
        let Some(path) = self.current() else { return };
        let mut cache = self.cache.borrow_mut();
        let Some(Entry::Ready(l)) = cache.get(&path) else { return };
        let mut info = info::read(&path);
        // The picture as read, turned as far as its file has been since.
        let (w, h) = l.size;
        let (w, h) = if self.turns.file.get() % 2 == 1 { (h, w) } else { (w, h) };
        info.insert_after("size", "dimensions", format!("{w} × {h}"));
        let mut after = "dimensions";
        for name in ["format", "frames"] {
            if let Some(v) = l.info.get(name) {
                info.insert_after(after, name, v);
                after = name;
            }
        }
        let l = Rc::new(Loaded { info, ..Loaded::clone(l) });
        cache.insert(path, Entry::Ready(l));
        drop(cache);
        self.refresh_info();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;
    use crate::testutil::{TempDir, explore, in_a_window};
    use crate::viewer::window_tests::open;

    /// Every order of turning, resting, Ctrl+Z, and files that were turned or couldn't be (two at a time
    /// on their way): the picture shows as its file is or is about to be, and turns that the file hasn't
    /// had have a timer that will see to it.
    #[test]
    fn window_viewer_a_picture_shows_as_its_file_will_be() {
        let folder = TempDir::new("turn-ways");
        in_a_window(async move |app| {
            let (v, files) = open(app, folder.path(), 1).await;
            let events = ["right", "left", "rest", "undo", "turned", "failed"];
            let run = |way: &[&str]| {
                v.settle_turns();
                v.begin_turns(&files[0]);
                // How far the file is turned, and the turns on their way to it.
                let (mut file, mut on_their_way) = (0, VecDeque::new());
                let t = &v.turns;
                for event in way {
                    match *event {
                        "right" => v.turn(1),
                        "left" => v.turn(3),
                        "rest" if on_their_way.len() < 2 => {
                            let by = t.pending.get();
                            v.flush_turns();
                            on_their_way.extend((by != 0).then_some(by));
                        }
                        "undo" if t.pending.get() != 0 => {
                            v.page.activate_action("pic.undo", None).unwrap();
                        }
                        "turned" | "failed" => {
                            let Some(by) = on_their_way.pop_front() else { continue };
                            let (done, failed) = if *event == "turned" {
                                (&files[..], &[][..])
                            } else {
                                (&[][..], &files[..])
                            };
                            file += if *event == "turned" { by } else { 0 };
                            let after = vec![Turns::default(); done.len()];
                            v.files_turned(done, &after, failed, by, Some(t.session.get()));
                        }
                        _ => {}
                    }
                    let to_come: u32 = on_their_way.iter().sum();
                    let shows = (t.file.get() + t.pending.get()) % 4;
                    assert_eq!(shows, (file + to_come + t.pending.get()) % 4, "{way:?}");
                    assert!(t.pending.get() == 0 || t.timer.borrow().is_some(), "{way:?}");
                }
                (file % 4, on_their_way, t.pending.get(), t.timer.borrow().is_some(), t.is_turning_file.get())
            };
            eprintln!("{} states", explore(&events, run).len());
            v.settle_turns();
        });
    }
}
