//! Turning the picture on screen. It turns at once on screen; its file is turned (see `turn`) when no
//! turn key has been pressed for a moment, so that three presses make one turn of the file. Moving on
//! to another picture turns the file at once.

use super::*;
use apertiph_core::turn;

/// How long after the last turn on screen the file is turned.
const TURN_FILE_DELAY: Duration = Duration::from_millis(700);

#[derive(Default)]
pub(super) struct TurnsOnScreen {
    /// The picture on screen, and its `Viewer::showing_id`.
    path: RefCell<Option<PathBuf>>,
    showing_id: Cell<u64>,
    /// Quarter turns the file has been given since the picture on screen was read (also one that is being
    /// made now).
    file_quarter_turns: Cell<u32>,
    /// The file is being turned now.
    is_turning_file: Cell<bool>,
    /// Quarter turns on screen that the file hasn't had yet.
    pending_quarter_turns: Cell<u32>,
    timer: RefCell<Option<glib::SourceId>>,
    /// The user has been told that this picture's format can't be turned (once for each picture).
    has_said_unsupported: Cell<bool>,
}

impl Viewer {
    /// Replaces the turn and undo actions of the `pic` group: the viewer turns the picture on screen at
    /// once, and its file a moment later.
    pub(super) fn override_turn_actions(self: &Rc<Self>, group: &gio::SimpleActionGroup) {
        for (name, quarter_turns) in [("turn-right", 1), ("turn-left", 3)] {
            group.add_action(&ui::new_action_no_repeat(name, self, move |viewer| {
                viewer.turn_on_screen(quarter_turns)
            }));
        }
        // Undo: takes back turns on screen that the file hasn't had yet; else undoes the last action.
        group.add_action(&ui::new_action_no_repeat("undo", self, |viewer| {
            if viewer.turns_on_screen.pending_quarter_turns.get() != 0 {
                viewer.stop_turn_timer();
                viewer.turns_on_screen.pending_quarter_turns.set(0);
                viewer.show_turns();
                viewer.announce(&t!("rotate.back"));
            } else {
                viewer.organiser.undo_latest();
            }
        }));
    }

    fn turn_on_screen(self: &Rc<Self>, quarter_turns: u32) {
        let path = match self.check_seen_and_get_targets() {
            Ok(paths) => paths.into_iter().next(),
            Err(reason) => return self.organiser.tell_user(&reason),
        };
        let Some(path) = path else { return };
        if self.canvas.picture_size().is_none() {
            return;
        }
        let turns_on_screen = &self.turns_on_screen;
        turns_on_screen
            .pending_quarter_turns
            .set((turns_on_screen.pending_quarter_turns.get() + quarter_turns) % 4);
        self.show_turns();
        let degrees =
            (turns_on_screen.file_quarter_turns.get() + turns_on_screen.pending_quarter_turns.get()) % 4 * 90;
        if !turn::can_turn(&path) {
            let format = decode::format_name_of_file(&path)
                .map(str::to_string)
                .unwrap_or_else(|| t!("rotate.this_kind"));
            if self.turns_on_screen.has_said_unsupported.replace(true) {
                self.announce(&t!("rotate.degrees_screen", degrees = degrees));
            } else {
                self.organiser.tell_user(&t!("rotate.unsupported", format = format));
            }
            return;
        }
        self.announce(&t!("rotate.degrees", degrees = degrees));
        self.stop_turn_timer();
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(TURN_FILE_DELAY, move || {
            if let Some(viewer) = weak.upgrade() {
                viewer.turns_on_screen.timer.borrow_mut().take();
                viewer.turn_file_as_shown();
            }
        });
        *turns_on_screen.timer.borrow_mut() = Some(timer);
    }

    fn stop_turn_timer(&self) {
        if let Some(timer) = self.turns_on_screen.timer.borrow_mut().take() {
            timer.remove();
        }
    }

    fn show_turns(&self) {
        self.canvas.set_quarter_turns(
            self.turns_on_screen.file_quarter_turns.get() + self.turns_on_screen.pending_quarter_turns.get(),
        );
        self.canvas.set_zoom(None);
        self.update_zoom_label();
    }

    /// Turns the file as far as the picture has been turned on screen.
    pub fn turn_file_as_shown(self: &Rc<Self>) {
        self.stop_turn_timer();
        let turns_on_screen = &self.turns_on_screen;
        let quarter_turns = turns_on_screen.pending_quarter_turns.get();
        let Some(path) = turns_on_screen.path.borrow().clone() else { return };
        if quarter_turns == 0 || !turn::can_turn(&path) {
            return;
        }
        turns_on_screen.pending_quarter_turns.set(0);
        turns_on_screen
            .file_quarter_turns
            .set((turns_on_screen.file_quarter_turns.get() + quarter_turns) % 4);
        turns_on_screen.is_turning_file.set(true);
        self.organiser.turn_files(vec![path], quarter_turns, Some(turns_on_screen.showing_id.get()));
    }

    /// Another picture is about to be shown: turns the file of the one still on screen, without waiting for
    /// the timer. What was read of that file before the turn is forgotten.
    pub(super) fn finish_turns(self: &Rc<Self>) {
        self.turn_file_as_shown();
        let turns_on_screen = &self.turns_on_screen;
        if let Some(path) = turns_on_screen.path.borrow_mut().take() {
            if turns_on_screen.file_quarter_turns.get() != 0 {
                self.forget_picture(&path);
            }
        }
        turns_on_screen.file_quarter_turns.set(0);
        turns_on_screen.is_turning_file.set(false);
        turns_on_screen.pending_quarter_turns.set(0);
    }

    /// Whether the file is being turned as the viewer turned the picture on screen.
    pub(super) fn is_turning_file(&self) -> bool {
        self.turns_on_screen.is_turning_file.get()
    }

    /// The picture was read again after its file was turned: the turns are in its pixels now.
    pub(super) fn reset_file_turns(&self) {
        if self.turns_on_screen.file_quarter_turns.replace(0) != 0 {
            self.show_turns();
        }
    }

    pub(super) fn begin_turns(&self, path: &Path) {
        *self.turns_on_screen.path.borrow_mut() = Some(path.to_path_buf());
        self.turns_on_screen.showing_id.set(self.showing_id.get());
        self.turns_on_screen.has_said_unsupported.set(false);
    }

    /// Files were turned (see `Change::Turned`).
    pub(super) fn follow_turned_files(
        self: &Rc<Self>,
        turned_paths: &[PathBuf],
        turns_after: &[Turns],
        failed_paths: &[PathBuf],
        quarter_turns: u32,
        showing_id: Option<u64>,
    ) {
        let current_path = self.current_path();
        let turns_on_screen = &self.turns_on_screen;
        let is_current = |path: &PathBuf| Some(path) == current_path.as_ref();
        if showing_id.is_some() && showing_id == Some(turns_on_screen.showing_id.get()) {
            // The viewer's own turn of the picture on screen, where it is turned already.
            if failed_paths.iter().any(is_current) {
                turns_on_screen
                    .file_quarter_turns
                    .set((turns_on_screen.file_quarter_turns.get() + 4 - quarter_turns) % 4);
                self.show_turns();
            }
            if turned_paths.iter().any(is_current) {
                self.update_info_after_turn();
            }
            turns_on_screen.is_turning_file.set(false);
            self.load_next();
            return;
        }
        // Turned from elsewhere (the grid, Undo), or when the picture was shown earlier.
        for (path, turns_after) in turned_paths.iter().zip(turns_after) {
            // A picture read after its file was turned is right. (One being read now is checked when it
            // has been read: see `add_read_part`.)
            let is_read_before_turn = match self.cache.borrow().get(path) {
                Some(CacheEntry::Ready(picture)) => picture.turns.count < turns_after.count,
                Some(CacheEntry::Failed(..)) => false,
                None => false,
            };
            if !is_read_before_turn {
                continue;
            }
            if is_current(path) {
                turns_on_screen
                    .file_quarter_turns
                    .set((turns_on_screen.file_quarter_turns.get() + quarter_turns) % 4);
                self.show_turns();
                self.update_info_after_turn();
            } else {
                self.cache.borrow_mut().remove(path);
            }
        }
        self.load_next();
    }

    /// Updates the file size and dimensions in the info panel after the file on screen was turned.
    fn update_info_after_turn(&self) {
        let Some(path) = self.current_path() else { return };
        let mut cache = self.cache.borrow_mut();
        let Some(CacheEntry::Ready(picture)) = cache.get(&path) else { return };
        let mut info = info::read(&path);
        // The size of the picture as it was read, turned as far as its file has been turned since.
        let (w, h) = picture.size;
        let (w, h) = if self.turns_on_screen.file_quarter_turns.get() % 2 == 1 { (h, w) } else { (w, h) };
        info.insert_after("size", "dimensions", format!("{w} × {h}"));
        let mut previous_name = "dimensions";
        for name in ["format", "frames"] {
            if let Some(value) = picture.info.get(name) {
                info.insert_after(previous_name, name, value);
                previous_name = name;
            }
        }
        let picture = Rc::new(LoadedPicture { info, ..LoadedPicture::clone(picture) });
        cache.insert(path, CacheEntry::Ready(picture));
        drop(cache);
        self.refresh_info();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;
    use crate::testutil::{TempDir, explore_states, in_a_window};
    use crate::viewer::window_tests::open_viewer;

    /// Every order of turning, waiting, Ctrl+Z, and files that were turned or couldn't be (at most two
    /// turns under way at a time). The picture always shows as its file is or is about to be, and turns
    /// that the file hasn't had yet have a timer that will make them.
    #[test]
    fn window_viewer_a_picture_shows_as_its_file_will_be() {
        let folder = TempDir::new("turn-ways");
        in_a_window(async move |app| {
            let (viewer, files) = open_viewer(app, folder.path(), 1).await;
            let events = ["right", "left", "rest", "undo", "turned", "failed"];
            let run_events = |events_so_far: &[&str]| {
                viewer.finish_turns();
                viewer.begin_turns(&files[0]);
                // How far the file has been turned, and the turns that are being made.
                let (mut file_quarter_turns, mut turns_under_way) = (0, VecDeque::new());
                let turns_on_screen = &viewer.turns_on_screen;
                for event in events_so_far {
                    match *event {
                        "right" => viewer.turn_on_screen(1),
                        "left" => viewer.turn_on_screen(3),
                        "rest" if turns_under_way.len() < 2 => {
                            let quarter_turns = turns_on_screen.pending_quarter_turns.get();
                            viewer.turn_file_as_shown();
                            turns_under_way.extend((quarter_turns != 0).then_some(quarter_turns));
                        }
                        "undo" if turns_on_screen.pending_quarter_turns.get() != 0 => {
                            viewer.page.activate_action("pic.undo", None).unwrap();
                        }
                        "turned" | "failed" => {
                            let Some(quarter_turns) = turns_under_way.pop_front() else { continue };
                            let (turned_paths, failed_paths) = if *event == "turned" {
                                (&files[..], &[][..])
                            } else {
                                (&[][..], &files[..])
                            };
                            file_quarter_turns += if *event == "turned" { quarter_turns } else { 0 };
                            let turns_after = vec![Turns::default(); turned_paths.len()];
                            viewer.follow_turned_files(
                                turned_paths,
                                &turns_after,
                                failed_paths,
                                quarter_turns,
                                Some(turns_on_screen.showing_id.get()),
                            );
                        }
                        _ => {}
                    }
                    let quarter_turns_under_way: u32 = turns_under_way.iter().sum();
                    let shown_quarter_turns = (turns_on_screen.file_quarter_turns.get()
                        + turns_on_screen.pending_quarter_turns.get())
                        % 4;
                    assert_eq!(
                        shown_quarter_turns,
                        (file_quarter_turns
                            + quarter_turns_under_way
                            + turns_on_screen.pending_quarter_turns.get())
                            % 4,
                        "{events_so_far:?}"
                    );
                    assert!(
                        turns_on_screen.pending_quarter_turns.get() == 0
                            || turns_on_screen.timer.borrow().is_some(),
                        "{events_so_far:?}"
                    );
                }
                (
                    file_quarter_turns % 4,
                    turns_under_way,
                    turns_on_screen.pending_quarter_turns.get(),
                    turns_on_screen.timer.borrow().is_some(),
                    turns_on_screen.is_turning_file.get(),
                )
            };
            eprintln!("{} states", explore_states(&events, run_events).len());
            viewer.finish_turns();
        });
    }
}
