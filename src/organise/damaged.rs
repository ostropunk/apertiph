//! When the library file is damaged or gone, Apertiph says so and offers the newest good backup. Also here:
//! what happens after the library was replaced, by this question or from the command line.

use super::*;
use apertiph_core::library::backup::{self, Replaced};

/// Makes a new window in place of the old one. `app` gives this function: it knows which picture to show
/// again.
type RenewWindowFn = Box<dyn Fn()>;

#[derive(Default)]
pub(super) struct LibraryDamage {
    /// Whether the user has been told, so that it is said only once.
    is_user_told: Cell<bool>,
    renew_window: RefCell<Option<RenewWindowFn>>,
}

impl Organiser {
    /// Sets what to call when this window was opened without a library file and there is one now.
    /// `renew_window` makes a new window in its place.
    pub fn connect_renew_window(&self, renew_window: impl Fn() + 'static) {
        *self.library_damage.renew_window.borrow_mut() = Some(Box::new(renew_window));
    }

    /// Whether the window works on an empty library in memory, because the library file couldn't be opened.
    fn is_library_in_memory(&self) -> bool {
        self.conn.path().is_none_or(str::is_empty)
    }

    pub fn handle_damaged_library(self: &Rc<Self>, error: &str) {
        glib::g_warning!("apertiph", "library {}: {error}", library::default_path().display());
        if self.library_damage.is_user_told.replace(true) {
            return;
        }
        let organiser = self.clone();
        glib::spawn_future_local(async move {
            let library_path = library::default_path();
            let check_files = move || {
                (
                    library::TABLES.latest_good_backup(&library_path),
                    std::fs::metadata(&library_path).is_ok_and(|metadata| metadata.len() > 0),
                )
            };
            let (latest_backup, is_file_there) =
                gio::spawn_blocking(check_files).await.unwrap_or((None, true));
            organiser.offer_backup(latest_backup, is_file_there).await;
        });
    }

    async fn offer_backup(self: &Rc<Self>, latest_backup: Option<backup::Backup>, is_file_there: bool) {
        let (heading, problem) = if is_file_there {
            (t!("backup.damaged_heading"), t!("backup.damaged_body"))
        } else {
            (t!("backup.gone_heading"), t!("backup.gone_body"))
        };
        let offer = match &latest_backup {
            Some(backup) => t!("backup.offer", time = backup.time()),
            None => t!("backup.no_offer"),
        };
        let kept_note = is_file_there.then(|| t!("backup.is_kept"));
        let not_now_note = self.is_library_in_memory().then(|| t!("backup.not_now_means"));
        let paragraphs: Vec<String> =
            [Some(problem), Some(offer), kept_note, not_now_note].into_iter().flatten().collect();
        let dialog = adw::AlertDialog::new(Some(&heading), Some(&paragraphs.join("\n\n")));
        dialog.add_responses(&[("not-now", &t!("backup.not_now")), ("empty", &t!("backup.start_empty"))]);
        dialog.set_response_appearance("empty", adw::ResponseAppearance::Destructive);
        if latest_backup.is_some() {
            dialog.add_response("backup", &t!("backup.go_back"));
            dialog.set_response_appearance("backup", adw::ResponseAppearance::Suggested);
        }
        // The default is the harmless answer: Return may be pressed for something else just as the question
        // comes up.
        dialog.set_default_response(Some("not-now"));
        dialog.set_close_response("not-now");
        ui::wrap_button_labels(&dialog);
        let replace_library: Box<dyn FnOnce() -> Result<Replaced, backup::Error> + Send> =
            match (dialog.choose_future(Some(&self.window)).await.as_str(), latest_backup) {
                ("backup", Some(backup)) => {
                    Box::new(move || library::TABLES.restore_backup(&library::default_path(), &backup.name()))
                }
                ("empty", _) => Box::new(|| library::TABLES.start_empty(&library::default_path())),
                _ => return,
            };
        self.run_to_end(async move |organiser| match gio::spawn_blocking(replace_library).await {
            Ok(Ok(replaced)) => organiser.handle_library_replaced(&replaced),
            Ok(Err(e)) => organiser.tell_library_not_replaced(&e.to_string()),
            Err(_) => organiser.tell_library_not_replaced(&t!("error.stumbled")),
        });
    }

    fn tell_library_not_replaced(&self, error: &str) {
        self.library_damage.is_user_told.set(false);
        self.tell_user(&t!("error.library", error = error));
    }

    /// The library was replaced: updates the pages, makes a new window, or asks the user to start Apertiph
    /// again.
    pub fn handle_library_replaced(self: &Rc<Self>, replaced: &Replaced) {
        self.library_damage.is_user_told.set(false);
        // The changes on the Undo list were made to the old library.
        self.history.clear();
        if self.is_library_in_memory() {
            if let Some(renew_window) = self.library_damage.renew_window.borrow().as_ref() {
                renew_window();
            }
        } else if replaced.is_new_file {
            self.tell_user(&t!("backup.start_again", done = replaced.text()));
        } else {
            self.emit_change(Change::LibraryReplaced);
            self.tell_user(&replaced.text());
        }
    }
}
