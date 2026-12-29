//! The library file is damaged or gone: Apertiph says so, and offers the newest good backup. And what
//! follows when another library took the place of the one there was, also from the command line.

use super::*;
use apertiph_core::library::backup::{self, Replaced};

/// What is shown again in a new window: the viewer's pictures are the caller's to know.
type Renew = Box<dyn Fn()>;

#[derive(Default)]
pub(super) struct Damaged {
    /// It is said once.
    is_told: Cell<bool>,
    renew: RefCell<Option<Renew>>,
}

impl Organiser {
    /// `f` makes a new window in place of this one: it was opened without a library, and there is one.
    pub fn connect_library_there(&self, f: impl Fn() + 'static) {
        *self.damaged.renew.borrow_mut() = Some(Box::new(f));
    }

    /// Without a library file, this one is only in memory.
    fn has_no_file(&self) -> bool {
        self.conn.path().is_none_or(str::is_empty)
    }

    pub fn library_is_damaged(self: &Rc<Self>, error: &str) {
        glib::g_warning!("apertiph", "library {}: {error}", library::default_path().display());
        if self.damaged.is_told.replace(true) {
            return;
        }
        let o = self.clone();
        glib::spawn_future_local(async move {
            let db = library::default_path();
            let look = move || {
                (library::TABLES.latest_good_backup(&db), std::fs::metadata(&db).is_ok_and(|m| m.len() > 0))
            };
            let (latest, is_there) = gio::spawn_blocking(look).await.unwrap_or((None, true));
            o.offer_backup(latest, is_there).await;
        });
    }

    async fn offer_backup(self: &Rc<Self>, latest: Option<backup::Backup>, is_there: bool) {
        let (heading, what) = if is_there {
            (t!("backup.damaged_heading"), t!("backup.damaged_body"))
        } else {
            (t!("backup.gone_heading"), t!("backup.gone_body"))
        };
        let offer = match &latest {
            Some(b) => t!("backup.offer", time = b.time()),
            None => t!("backup.no_offer"),
        };
        let kept = is_there.then(|| t!("backup.is_kept"));
        let not_now = self.has_no_file().then(|| t!("backup.not_now_means"));
        let body: Vec<String> = [Some(what), Some(offer), kept, not_now].into_iter().flatten().collect();
        let dialog = adw::AlertDialog::new(Some(&heading), Some(&body.join("\n\n")));
        dialog.add_responses(&[("not-now", &t!("backup.not_now")), ("empty", &t!("backup.start_empty"))]);
        dialog.set_response_appearance("empty", adw::ResponseAppearance::Destructive);
        if latest.is_some() {
            dialog.add_response("backup", &t!("backup.go_back"));
            dialog.set_response_appearance("backup", adw::ResponseAppearance::Suggested);
        }
        // (Return held or pressed for something else decides nothing.)
        dialog.set_default_response(Some("not-now"));
        dialog.set_close_response("not-now");
        ui::whole_buttons(&dialog);
        let work: Box<dyn FnOnce() -> Result<Replaced, backup::Error> + Send> =
            match (dialog.choose_future(Some(&self.window)).await.as_str(), latest) {
                ("backup", Some(b)) => {
                    Box::new(move || library::TABLES.restore_backup(&library::default_path(), &b.name()))
                }
                ("empty", _) => Box::new(|| library::TABLES.start_empty(&library::default_path())),
                _ => return,
            };
        self.run_to_end(async move |o| match gio::spawn_blocking(work).await {
            Ok(Ok(done)) => o.library_replaced(&done),
            Ok(Err(e)) => o.library_not_replaced(&e.to_string()),
            Err(_) => o.library_not_replaced(&t!("error.stumbled")),
        });
    }

    fn library_not_replaced(&self, error: &str) {
        self.damaged.is_told.set(false);
        self.tell(&t!("error.library", error = error));
    }

    /// The pages catch up with the library that took the place of the one there was.
    pub fn library_replaced(self: &Rc<Self>, done: &Replaced) {
        self.damaged.is_told.set(false);
        // What was changed before isn't in it.
        self.history.clear();
        if self.has_no_file() {
            if let Some(renew) = self.damaged.renew.borrow().as_ref() {
                renew();
            }
        } else if done.is_new_file {
            self.tell(&t!("backup.start_again", done = done.text()));
        } else {
            self.changed(Change::Library);
            self.tell(&done.text());
        }
    }
}
