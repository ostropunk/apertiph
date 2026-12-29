//! Work on files, and the changes to the library that follow, always runs to its end. If the user closes the
//! window meanwhile, it is only hidden, and destroyed when the work is done. Otherwise a move could stop
//! halfway, without the user knowing which pictures were left behind.

use super::*;

/// Exists while work is going on. It keeps Apertiph running and the window alive (hidden, if it was closed).
pub(super) struct WorkGuard {
    organiser: Rc<Organiser>,
    _app_hold: Option<gio::ApplicationHoldGuard>,
}

impl Drop for WorkGuard {
    fn drop(&mut self) {
        let organiser = &self.organiser;
        organiser.work_count.set(organiser.work_count.get() - 1);
        // Closed meanwhile, and not shown again since.
        if organiser.work_count.get() == 0
            && organiser.is_closed_during_work.get()
            && !organiser.window.is_visible()
        {
            organiser.window.destroy();
        }
    }
}

impl Organiser {
    /// Counts as work going on until the returned guard is dropped.
    pub(super) fn start_work(self: &Rc<Self>) -> WorkGuard {
        self.work_count.set(self.work_count.get() + 1);
        WorkGuard { organiser: self.clone(), _app_hold: self.window.application().map(|app| app.hold()) }
    }

    /// Runs `work` to its end, even if the window is closed meanwhile.
    pub fn run_to_end<F: Future<Output = ()> + 'static>(self: &Rc<Self>, work: impl FnOnce(Rc<Self>) -> F) {
        let work_guard = self.start_work();
        let work = work(self.clone());
        glib::spawn_future_local(async move {
            work.await;
            drop(work_guard);
        });
    }

    /// Like `run_to_end`, but first waits until none of `files` is busy (see `EditState`). While files are
    /// being turned, their edits are found by the files' names, so the files mustn't be renamed yet.
    pub(super) fn run_when_none_busy<F: Future<Output = ()> + 'static>(
        self: &Rc<Self>,
        files: Vec<PathBuf>,
        work: impl FnOnce(Rc<Self>) -> F + 'static,
    ) {
        let work_guard = self.start_work();
        self.when_none_busy(files, move || work_guard.organiser.run_to_end(work));
    }

    /// For the tests: waits until no work is going on.
    #[cfg(test)]
    pub async fn wait_until_idle(&self) {
        let start = std::time::Instant::now();
        while self.is_working() {
            assert!(start.elapsed().as_secs() < 60, "work that never ends");
            glib::timeout_future(std::time::Duration::from_millis(5)).await;
        }
    }

    #[cfg(test)]
    pub fn is_working(&self) -> bool {
        self.work_count.get() > 0
    }

    /// Call when the window is being closed. If work is going on, hides the window and returns true: it
    /// mustn't be destroyed yet.
    pub fn hide_if_working(&self) -> bool {
        self.is_closed_during_work.set(self.work_count.get() > 0);
        if self.is_closed_during_work.get() {
            self.window.set_visible(false);
        }
        self.is_closed_during_work.get()
    }

    /// If the window is closed, no toast can be seen, so the message is shown as a desktop notification.
    pub(super) fn notify_if_hidden(&self, text: &str) {
        if self.is_closed_during_work.get() && !self.window.is_visible() {
            if let Some(app) = self.window.application() {
                let notification = gio::Notification::new("Apertiph");
                notification.set_body(Some(text));
                app.send_notification(None, &notification);
            }
        }
    }
}
