//! The slideshow: full screen, round and round; Space pauses, Escape or F5 stops.

use super::*;

/// "Slideshow" and its interval, for a page's menu (`win.slideshow`, `win.slideshow-interval`).
pub fn slideshow_menu() -> gio::Menu {
    let section = gio::Menu::new();
    section.append(Some(&t!("slideshow.menu")), Some("win.slideshow"));
    let every = gio::Menu::new();
    for &secs in crate::settings::INTERVALS {
        let item = gio::MenuItem::new(Some(&tn!("slideshow.seconds", secs)), None);
        item.set_action_and_target_value(Some("win.slideshow-interval"), Some(&secs.to_variant()));
        every.append_item(&item);
    }
    section.append_submenu(Some(&t!("slideshow.interval")), &every);
    section
}

impl Viewer {
    pub fn slideshow_running(&self) -> bool {
        self.slideshow.get().is_some()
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
        self.slideshow.set(Some(secs.max(1)));
        self.window.fullscreen();
        self.schedule_slide();
        self.update_play();
        let n = self.files.borrow().len();
        self.announce(&tn!("slideshow.started", n, every = tn!("slideshow.seconds", secs)));
    }

    pub fn stop_slideshow(&self) {
        if self.slideshow.take().is_none() {
            return;
        }
        if let Some(t) = self.slideshow_timer.take() {
            t.remove();
        }
        if self.window.is_fullscreen() {
            self.window.unfullscreen();
        }
        self.update_play();
        self.announce(&t!("slideshow.stopped"));
    }

    pub(super) fn toggle_pause(self: &Rc<Self>) {
        if let Some(t) = self.slideshow_timer.take() {
            t.remove();
            self.update_play();
            self.announce(&t!("slideshow.paused"));
        } else {
            self.schedule_slide();
            self.announce(&t!("slideshow.goes_on"));
        }
    }

    /// The next picture in `secs` (again from now: a step by hand starts the count again).
    pub(super) fn schedule_slide(self: &Rc<Self>) {
        let Some(secs) = self.slideshow.get() else { return };
        if let Some(t) = self.slideshow_timer.take() {
            t.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_seconds_local_once(secs, move || {
            let Some(v) = weak.upgrade() else { return };
            v.slideshow_timer.take();
            // A menu or a dialog is open: it is about this picture, which stays until it closes.
            if v.controls.is_menu_open() || v.window.visible_dialog().is_some() {
                v.schedule_slide();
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
        });
        *self.slideshow_timer.borrow_mut() = Some(id);
        self.update_play();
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
}
