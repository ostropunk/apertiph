//! The slideshow: full screen, round and round; Space pauses, Escape or F5 stops.

use super::*;

/// "Slideshow" and its interval, for a page's menu (`win.slideshow`, `win.slideshow-interval`).
pub fn slideshow_menu() -> gio::Menu {
    let section = gio::Menu::new();
    section.append(Some(&t!("slideshow.menu")), Some("win.slideshow"));
    let every = gio::Menu::new();
    for &secs in apertiph_core::settings::INTERVALS {
        let item = gio::MenuItem::new(Some(&tn!("slideshow.seconds", secs)), None);
        item.set_action_and_target_value(Some("win.slideshow-interval"), Some(&secs.to_variant()));
        every.append_item(&item);
    }
    section.append_submenu(Some(&t!("slideshow.interval")), &every);
    section
}

/// The slideshow, with its seconds per picture. Only a running one has a timer.
#[derive(Default)]
pub(super) enum Slideshow {
    #[default]
    Off,
    Paused(u32),
    Running(u32, glib::SourceId),
}

impl Viewer {
    pub fn slideshow_running(&self) -> bool {
        !matches!(*self.slideshow.borrow(), Slideshow::Off)
    }

    /// Starts a slideshow of the pictures open now, from the one shown, `secs` seconds each:
    /// full screen, round and round. Space pauses, Escape (or F5) stops it.
    pub fn start_slideshow(self: &Rc<Self>, secs: u32) {
        if self.files.borrow().is_empty() {
            self.announce(&t!("slideshow.no_pictures"));
            return;
        }
        if !self.showing() {
            self.show_page();
        }
        self.window.fullscreen();
        self.run_slideshow(secs.max(1));
        let n = self.files.borrow().len();
        self.announce(&tn!("slideshow.started", n, every = tn!("slideshow.seconds", secs)));
    }

    pub fn stop_slideshow(&self) {
        if !self.slideshow_running() {
            return;
        }
        self.set_slideshow(Slideshow::Off);
        if self.window.is_fullscreen() {
            self.window.unfullscreen();
        }
        self.update_play();
        self.announce(&t!("slideshow.stopped"));
    }

    pub(super) fn toggle_pause(self: &Rc<Self>) {
        let (secs, was_running) = match *self.slideshow.borrow() {
            Slideshow::Off => return,
            Slideshow::Paused(secs) => (secs, false),
            Slideshow::Running(secs, _) => (secs, true),
        };
        if was_running {
            self.set_slideshow(Slideshow::Paused(secs));
            self.announce(&t!("slideshow.paused"));
        } else {
            self.run_slideshow(secs);
            self.announce(&t!("slideshow.goes_on"));
        }
    }

    /// If the slideshow runs, the next picture comes a whole interval from now: a step by hand starts the
    /// count again.
    pub(super) fn schedule_slide(self: &Rc<Self>) {
        let secs = match *self.slideshow.borrow() {
            Slideshow::Running(secs, _) => secs,
            _ => return,
        };
        self.run_slideshow(secs);
    }

    fn run_slideshow(self: &Rc<Self>, secs: u32) {
        self.set_slideshow(Slideshow::Running(secs, self.start_slide_timer(secs)));
    }

    fn set_slideshow(&self, slideshow: Slideshow) {
        if let Slideshow::Running(_, timer) = self.slideshow.replace(slideshow) {
            timer.remove();
        }
        self.update_play();
    }

    fn start_slide_timer(self: &Rc<Self>, secs: u32) -> glib::SourceId {
        let weak = Rc::downgrade(self);
        glib::timeout_add_seconds_local_once(secs, move || {
            let Some(v) = weak.upgrade() else { return };
            // This timer has ended, so it can't be removed: it is only replaced.
            v.slideshow.replace(Slideshow::Running(secs, v.start_slide_timer(secs)));
            // A menu or a dialog is open: it is about this picture, which stays until it closes.
            if v.controls.is_menu_open() || v.window.visible_dialog().is_some() {
                return;
            }
            let n = v.files.borrow().len();
            if n == 0 {
                v.stop_slideshow();
                return;
            }
            v.last_step.set(1);
            v.index.set((v.index.get() + 1) % n);
            v.show_current();
            v.went_on_at.set(Some(Instant::now()));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{TempDir, in_a_window};
    use crate::viewer::window_tests::open;

    /// A key pressed just as the slideshow goes on was meant for the picture before.
    #[test]
    fn window_viewer_a_key_just_after_a_slide_does_nothing() {
        let folder = TempDir::new("slideshow");
        in_a_window(async move |app| {
            let (v, files) = open(app, folder.path(), 3).await;
            v.start_slideshow(1);
            assert_eq!(v.target_paths(), Ok(vec![files[0].clone()]));
            for _ in 0..200 {
                if v.index.get() == 1 {
                    break;
                }
                glib::timeout_future(Duration::from_millis(20)).await;
            }
            assert_eq!(v.target_paths(), Err(t!("slideshow.just_went_on", name = name_of(&files[1]))));
            // Pressed again, it is for the one shown.
            assert_eq!(v.target_paths(), Ok(vec![files[1].clone()]));
            for _ in 0..200 {
                if v.index.get() == 2 {
                    break;
                }
                glib::timeout_future(Duration::from_millis(20)).await;
            }
            glib::timeout_future(SEEN_AFTER + Duration::from_millis(50)).await;
            assert_eq!(v.target_paths(), Ok(vec![files[2].clone()]));
        });
    }

    /// Paused, it stays on what the user steps to, until Space.
    #[test]
    fn window_viewer_a_paused_slideshow_stays_paused() {
        let folder = TempDir::new("paused");
        in_a_window(async move |app| {
            let (v, _) = open(app, folder.path(), 5).await;
            v.start_slideshow(1);
            v.toggle_pause();
            v.step(1);
            glib::timeout_future(Duration::from_millis(2500)).await;
            assert_eq!(v.index.get(), 1);
            assert!(v.slideshow_running());
            v.toggle_pause();
            glib::timeout_future(Duration::from_millis(2500)).await;
            assert!(v.index.get() > 1, "and goes on after Space");
        });
    }

    /// Every order of starting, stopping, pausing and stepping: only Space, starting and stopping change
    /// whether the slideshow runs, and the button says so.
    #[test]
    fn window_viewer_a_slideshow_runs_or_is_paused_as_the_user_said() {
        let folder = TempDir::new("slideshow-ways");
        in_a_window(async move |app| {
            let (v, _) = open(app, folder.path(), 3).await;
            let events = ["start", "stop", "pause", "step", "read again"];
            let run = |way: &[&str]| {
                v.stop_slideshow();
                v.index.set(0);
                let mut expected = "off";
                for event in way {
                    match *event {
                        "start" => v.start_slideshow(30),
                        "stop" => v.stop_slideshow(),
                        "pause" => v.toggle_pause(),
                        "step" => v.step(if v.index.get() == 2 { -1 } else { 1 }),
                        "read again" => v.show_current(),
                        _ => {}
                    }
                    expected = match (*event, expected) {
                        ("start", _) | ("pause", "paused") => "running",
                        ("stop", _) => "off",
                        ("pause", "running") => "paused",
                        _ => expected,
                    };
                    let state = match *v.slideshow.borrow() {
                        Slideshow::Off => "off",
                        Slideshow::Paused(_) => "paused",
                        Slideshow::Running(..) => "running",
                    };
                    assert_eq!(state, expected, "{way:?}");
                    let shows_pause = v.controls.play.icon_name().unwrap().contains("pause");
                    assert_eq!(shows_pause, state == "running", "{way:?}");
                }
                (expected, v.index.get())
            };
            eprintln!("{} states", crate::testutil::explore(&events, run).len());
            v.stop_slideshow();
        });
    }
}
