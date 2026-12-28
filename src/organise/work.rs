//! Work on files (and what comes of it in the library) goes on to its end, whatever becomes of
//! the window: closing it hides it, and it is gone when the work is done. A move stopped in the
//! middle would leave the rest of the pictures behind, and nobody told.

use super::*;

/// Held while work is going on: Apertiph stays, and so does the window (hidden, if it was closed).
pub(super) struct Working {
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
    /// Until what it gives is dropped, work is going on.
    pub(super) fn start_work(self: &Rc<Self>) -> Working {
        self.working.set(self.working.get() + 1);
        Working { organiser: self.clone(), _stay: self.window.application().map(|a| a.hold()) }
    }

    /// Runs `work` to its end, even if the window is closed meanwhile.
    pub fn run_to_end<F: Future<Output = ()> + 'static>(self: &Rc<Self>, work: impl FnOnce(Rc<Self>) -> F) {
        let working = self.start_work();
        let work = work(self.clone());
        glib::spawn_future_local(async move {
            work.await;
            drop(working);
        });
    }

    /// The same, once none of `files` is being turned: when they all are, their edits turn too, by the
    /// names the files had.
    pub(super) fn run_once_turned<F: Future<Output = ()> + 'static>(
        self: &Rc<Self>,
        files: Vec<PathBuf>,
        work: impl FnOnce(Rc<Self>) -> F + 'static,
    ) {
        let working = self.start_work();
        self.when_none_turned(files, move || working.organiser.run_to_end(work));
    }

    /// For the tests: once no work is going on.
    #[cfg(test)]
    pub async fn all_done(&self) {
        let start = std::time::Instant::now();
        while self.is_working() {
            assert!(start.elapsed().as_secs() < 60, "work that never ends");
            glib::timeout_future(std::time::Duration::from_millis(5)).await;
        }
    }

    #[cfg(test)]
    pub fn is_working(&self) -> bool {
        self.working.get() > 0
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
                let n = gio::Notification::new("Apertiph");
                n.set_body(Some(text));
                app.send_notification(None, &n);
            }
        }
    }
}
