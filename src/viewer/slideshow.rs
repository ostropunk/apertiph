//! The slideshow: full screen, and from the last picture to the first again. Space pauses, Escape or F5
//! stops.

use super::*;

/// "Slideshow" and its interval, for a page's menu (`win.slideshow`, `win.slideshow-interval`).
pub fn slideshow_menu() -> gio::Menu {
    let section = gio::Menu::new();
    section.append(Some(&t!("slideshow.menu")), Some("win.slideshow"));
    let interval_menu = gio::Menu::new();
    for &secs in apertiph_core::settings::SLIDESHOW_INTERVALS_SECS {
        let item = gio::MenuItem::new(Some(&tn!("slideshow.seconds", secs)), None);
        item.set_action_and_target_value(Some("win.slideshow-interval"), Some(&secs.to_variant()));
        interval_menu.append_item(&item);
    }
    section.append_submenu(Some(&t!("slideshow.interval")), &interval_menu);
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
    pub fn is_slideshow_on(&self) -> bool {
        !matches!(*self.slideshow.borrow(), Slideshow::Off)
    }

    /// Starts a slideshow of the pictures open now, from the one shown, `secs` seconds each: full screen,
    /// and after the last picture the first again. Space pauses it, Escape (or F5) stops it.
    pub fn start_slideshow(self: &Rc<Self>, secs: u32) {
        if self.files.borrow().is_empty() {
            self.announce(&t!("slideshow.no_pictures"));
            return;
        }
        if !self.is_page_showing() {
            self.show_page();
        }
        self.window.fullscreen();
        self.run_slideshow(secs.max(1));
        let count = self.files.borrow().len();
        self.announce(&tn!("slideshow.started", count, every = tn!("slideshow.seconds", secs)));
    }

    pub fn stop_slideshow(&self) {
        if !self.is_slideshow_on() {
            return;
        }
        self.set_slideshow(Slideshow::Off);
        if self.window.is_fullscreen() {
            self.window.unfullscreen();
        }
        self.update_play_button();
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

    /// Starts the count again if the slideshow runs: after a step by hand the next picture comes a whole
    /// interval later.
    pub(super) fn restart_slide_timer(self: &Rc<Self>) {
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
        self.update_play_button();
    }

    fn start_slide_timer(self: &Rc<Self>, secs: u32) -> glib::SourceId {
        let weak = Rc::downgrade(self);
        glib::timeout_add_seconds_local_once(secs, move || {
            let Some(viewer) = weak.upgrade() else { return };
            // This timer has run, so it can't be removed: it is only replaced.
            viewer.slideshow.replace(Slideshow::Running(secs, viewer.start_slide_timer(secs)));
            // While a menu or a dialog is open, the picture stays: they are about it.
            if viewer.controls.is_menu_open() || viewer.window.visible_dialog().is_some() {
                return;
            }
            let count = viewer.files.borrow().len();
            if count == 0 {
                viewer.stop_slideshow();
                return;
            }
            viewer.last_step_direction.set(1);
            viewer.current_index.set((viewer.current_index.get() + 1) % count);
            viewer.show_current_picture();
            viewer.slideshow_advanced_at.set(Some(Instant::now()));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{TempDir, in_a_window};
    use crate::viewer::window_tests::open_viewer;

    /// A key pressed just as the slideshow goes on was meant for the picture before.
    #[test]
    fn window_viewer_a_key_just_after_a_slide_does_nothing() {
        let folder = TempDir::new("slideshow");
        in_a_window(async move |app| {
            let (viewer, files) = open_viewer(app, folder.path(), 3).await;
            viewer.start_slideshow(1);
            assert_eq!(viewer.check_seen_and_get_targets(), Ok(vec![files[0].clone()]));
            for _ in 0..200 {
                if viewer.current_index.get() == 1 {
                    break;
                }
                glib::timeout_future(Duration::from_millis(20)).await;
            }
            assert_eq!(
                viewer.check_seen_and_get_targets(),
                Err(t!("slideshow.just_went_on", name = name_of(&files[1])))
            );
            // Pressed again, it is for the one shown.
            assert_eq!(viewer.check_seen_and_get_targets(), Ok(vec![files[1].clone()]));
            for _ in 0..200 {
                if viewer.current_index.get() == 2 {
                    break;
                }
                glib::timeout_future(Duration::from_millis(20)).await;
            }
            glib::timeout_future(NEW_SLIDE_SEEN_AFTER + Duration::from_millis(50)).await;
            assert_eq!(viewer.check_seen_and_get_targets(), Ok(vec![files[2].clone()]));
        });
    }

    /// While paused, the picture the user steps to stays, until Space.
    #[test]
    fn window_viewer_a_paused_slideshow_stays_paused() {
        let folder = TempDir::new("paused");
        in_a_window(async move |app| {
            let (viewer, _) = open_viewer(app, folder.path(), 5).await;
            viewer.start_slideshow(1);
            viewer.toggle_pause();
            viewer.step_by(1);
            glib::timeout_future(Duration::from_millis(2500)).await;
            assert_eq!(viewer.current_index.get(), 1);
            assert!(viewer.is_slideshow_on());
            viewer.toggle_pause();
            glib::timeout_future(Duration::from_millis(2500)).await;
            assert!(viewer.current_index.get() > 1, "and goes on after Space");
        });
    }

    /// Every order of starting, stopping, pausing and stepping. Only starting, stopping and pausing change
    /// whether the slideshow runs, and the play button shows it.
    #[test]
    fn window_viewer_a_slideshow_runs_or_is_paused_as_the_user_said() {
        let folder = TempDir::new("slideshow-ways");
        in_a_window(async move |app| {
            let (viewer, _) = open_viewer(app, folder.path(), 3).await;
            let events = ["start", "stop", "pause", "step", "read again"];
            let run_events = |events_so_far: &[&str]| {
                viewer.stop_slideshow();
                viewer.current_index.set(0);
                let mut expected = "off";
                for event in events_so_far {
                    match *event {
                        "start" => viewer.start_slideshow(30),
                        "stop" => viewer.stop_slideshow(),
                        "pause" => viewer.toggle_pause(),
                        "step" => viewer.step_by(if viewer.current_index.get() == 2 { -1 } else { 1 }),
                        "read again" => viewer.show_current_picture(),
                        _ => {}
                    }
                    expected = match (*event, expected) {
                        ("start", _) | ("pause", "paused") => "running",
                        ("stop", _) => "off",
                        ("pause", "running") => "paused",
                        _ => expected,
                    };
                    let state = match *viewer.slideshow.borrow() {
                        Slideshow::Off => "off",
                        Slideshow::Paused(_) => "paused",
                        Slideshow::Running(..) => "running",
                    };
                    assert_eq!(state, expected, "{events_so_far:?}");
                    let is_pause_shown = viewer.controls.play_button.icon_name().unwrap().contains("pause");
                    assert_eq!(is_pause_shown, state == "running", "{events_so_far:?}");
                }
                (expected, viewer.current_index.get())
            };
            eprintln!("{} states", crate::testutil::explore_states(&events, run_events).len());
            viewer.stop_slideshow();
        });
    }
}
