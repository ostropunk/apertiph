//! The slideshow: full screen, round and round; Space pauses, Escape or F5 stops.

use super::*;

/// "Slideshow" and its interval, for a page's menu (`win.slideshow`, `win.slideshow-interval`).
pub fn slideshow_menu() -> gio::Menu {
    let section = gio::Menu::new();
    section.append(Some("Slideshow"), Some("win.slideshow"));
    let every = gio::Menu::new();
    for &secs in crate::settings::INTERVALS {
        let item = gio::MenuItem::new(Some(&format!("{secs} seconds")), None);
        item.set_action_and_target_value(Some("win.slideshow-interval"), Some(&secs.to_variant()));
        every.append_item(&item);
    }
    section.append_submenu(Some("Slideshow Interval"), &every);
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
            self.announce("No pictures for a slideshow");
            return;
        }
        self.show_page();
        self.slideshow.set(Some(secs.max(1)));
        self.window.fullscreen();
        self.schedule_slide();
        self.update_play();
        let n = self.files.borrow().len();
        self.announce(&format!(
            "Slideshow of {n} pictures, every {secs} seconds. Space pauses, Escape stops."
        ));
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
        self.announce("Slideshow stopped");
    }

    pub(super) fn toggle_pause(self: &Rc<Self>) {
        if let Some(t) = self.slideshow_timer.take() {
            t.remove();
            self.update_play();
            self.announce("Slideshow paused");
        } else {
            self.schedule_slide();
            self.announce("Slideshow goes on");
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
            let n = v.files.borrow().len();
            if n == 0 {
                v.stop_slideshow();
                return;
            }
            v.index.set((v.index.get() + 1) % n);
            v.show_current();
        });
        *self.slideshow_timer.borrow_mut() = Some(id);
        self.update_play();
    }
}
