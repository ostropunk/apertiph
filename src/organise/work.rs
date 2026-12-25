//! Work on files (and what comes of it in the library) goes on to its end, whatever becomes of
//! the window: closing it hides it, and it is gone when the work is done. A move stopped in the
//! middle would leave the rest of the pictures behind, and nobody told.

use super::*;

/// Held while work is going on: Snaps stays, and so does the window (hidden, if it was closed).
struct Working {
    organiser: Rc<Organiser>,
    _stay: Option<gio::ApplicationHoldGuard>,
}

impl Drop for Working {
    fn drop(&mut self) {
        let o = &self.organiser;
        o.working.set(o.working.get() - 1);
        // Closed meanwhile, and not shown again since.
        if o.working.get() == 0 && o.closed.get() && !o.window.is_visible() {
            o.window.destroy();
        }
    }
}

impl Organiser {
    /// Runs `work` to its end, even if the window is closed meanwhile.
    pub(super) fn run_to_end<F: Future<Output = ()> + 'static>(
        self: &Rc<Self>,
        work: impl FnOnce(Rc<Self>) -> F,
    ) {
        self.working.set(self.working.get() + 1);
        let working = Working { organiser: self.clone(), _stay: self.window.application().map(|a| a.hold()) };
        let work = work(self.clone());
        glib::spawn_future_local(async move {
            work.await;
            drop(working);
        });
    }

    /// The window is being closed: true if work is going on, and it was only hidden.
    pub fn hide_until_done(&self) -> bool {
        self.closed.set(self.working.get() > 0);
        if self.closed.get() {
            self.window.set_visible(false);
        }
        self.closed.get()
    }

    /// With the window closed there is no toast to see: the desktop's notification says it.
    pub(super) fn notify_if_hidden(&self, text: &str) {
        if self.closed.get() && !self.window.is_visible() {
            if let Some(app) = self.window.application() {
                let n = gio::Notification::new("Snaps");
                n.set_body(Some(text));
                app.send_notification(None, &n);
            }
        }
    }
}
