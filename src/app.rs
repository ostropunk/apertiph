//! The application: one Apertiph per session, the requests it gets (from its own command line, a
//! second `apertiph`, or D-Bus), and the window, made when something needs it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::contract::{dbus, style};
use crate::window::{Reply, Window};
use crate::{APP_ID, keys, organise};
use apertiph_core::cli::{self, Request};
use apertiph_core::commands::{self, Answer};
use apertiph_core::library::add_to_album::{AlbumChoice, Outcome};

/// One Apertiph per session: a second `apertiph` hands its command line to the first and waits for
/// its answer (and exit status). The window is made when something needs it.
struct App {
    app: adw::Application,
    window: RefCell<Option<Rc<Window>>>,
    exported: RefCell<Option<dbus::Exported>>,
    /// The exit status of a command line run in this process (GApplication's own is 0 once the
    /// main loop ran).
    status: Cell<u8>,
}

impl App {
    fn new(app: &adw::Application) -> Rc<App> {
        Rc::new(App {
            app: app.clone(),
            window: RefCell::default(),
            exported: RefCell::default(),
            status: Cell::new(0),
        })
    }

    /// The window there is; not one that was closed while Apertiph still has something to do, which has no
    /// application any more. (One only hidden until its work is done has.)
    fn open_window(&self) -> Option<Rc<Window>> {
        self.window.borrow().clone().filter(|w| w.window.application().is_some())
    }

    fn window(self: &Rc<Self>) -> Rc<Window> {
        if let Some(w) = self.open_window() {
            return w;
        }
        let w = Window::new(&self.app);
        let weak = Rc::downgrade(self);
        w.viewer.connect_current(move |p| {
            let Some(a) = weak.upgrade() else { return };
            if let Some(e) = a.exported.borrow().as_ref() {
                e.set_current(&p.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
            }
        });
        let weak = Rc::downgrade(self);
        w.organiser.connect_library_there(move || {
            let weak = weak.clone();
            // (Once the old window has done what it is at.)
            glib::idle_add_local_once(move || {
                if let Some(a) = weak.upgrade() {
                    a.renew_window();
                }
            });
        });
        *self.window.borrow_mut() = Some(w.clone());
        w
    }

    /// Carries out a request. Putting pictures into an album needs no window, unless Apertiph has
    /// to ask where to save some that won't last where they are.
    fn handle(self: &Rc<Self>, request: Request, reply: Reply) {
        // No album named: it's asked in the window.
        let plan = match &request {
            Request::Export(_) | Request::Import(_) => return self.transfer(request, reply),
            Request::ListBackups => return reply(commands::run(request)),
            Request::Restore(name) => return self.restore(name.clone(), reply),
            Request::AddToAlbum(plan) if plan.album != AlbumChoice::Ask => plan.clone(),
            _ => return self.window().handle(request, reply),
        };
        if let Some(w) = self.open_window() {
            w.handle(request, reply);
            return;
        }
        // No window: none is made unless Apertiph has to ask.
        let guard = self.app.hold();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let outcome = organise::run_off_thread(plan.clone()).await;
            match (&outcome, weak.upgrade()) {
                (Ok(Outcome::Temporary(_)), Some(a)) => {
                    let w = a.window();
                    w.present();
                    w.organiser.settle(plan, outcome, Some(reply));
                }
                _ => reply(commands::answer_to_adding(&plan, outcome)),
            }
            drop(guard);
        });
    }

    /// Export or import, without a window; an open window catches up after an import.
    fn transfer(self: &Rc<Self>, request: Request, reply: Reply) {
        let guard = self.app.hold();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let importing = matches!(request, Request::Import(_));
            let answer = gio::spawn_blocking(move || commands::run(request))
                .await
                .unwrap_or_else(|_| Err(t!("error.stumbled")));
            if importing && answer.is_ok() {
                if let Some(w) = weak.upgrade().and_then(|a| a.open_window()) {
                    w.organiser.marks_changed();
                }
            }
            reply(answer);
            drop(guard);
        });
    }

    /// Goes back to a backup, without a window; an open window catches up.
    fn restore(self: &Rc<Self>, name: String, reply: Reply) {
        let guard = self.app.hold();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let done = gio::spawn_blocking(move || commands::restore_library(&name))
                .await
                .unwrap_or_else(|_| Err(t!("error.stumbled")));
            let window = weak.upgrade().and_then(|a| a.open_window());
            if let (Ok(done), Some(w)) = (&done, window) {
                w.organiser.library_replaced(done);
            }
            reply(done.map(|d| (d.text(), 0)));
            drop(guard);
        });
    }

    /// The window was opened without a library (its file was damaged), and there is one now.
    fn renew_window(self: &Rc<Self>) {
        let guard = self.app.hold();
        let Some(old) = self.window.take() else { return };
        let shown = old.viewer.current();
        old.window.destroy();
        let w = self.window();
        if let Some(path) = shown {
            w.viewer.open(&[path]);
        }
        w.present();
        drop(guard);
    }

    /// A command line, from this process or a second `apertiph`.
    fn command_line(self: &Rc<Self>, cmdline: &gio::ApplicationCommandLine) -> glib::ExitCode {
        let request = match parse(cmdline) {
            Ok(request) => request,
            Err(code) => {
                self.status.set(code);
                return glib::ExitCode::from(code);
            }
        };
        // The answer may come at once or later (after a question): `answered` says which.
        let answered: Rc<Cell<Option<u8>>> = Rc::default();
        let (cl, ans, weak) = (cmdline.clone(), answered.clone(), Rc::downgrade(self));
        self.handle(
            request,
            Box::new(move |r| {
                let code = tell(&cl, r);
                cl.set_exit_code(glib::ExitCode::from(code));
                cl.done();
                ans.set(Some(code));
                if let Some(a) = weak.upgrade() {
                    a.status.set(code);
                }
            }),
        );
        glib::ExitCode::from(answered.get().unwrap_or(0))
    }
}

/// Says why Apertiph doesn't start, when what the user had in Snaps couldn't be copied: in the terminal,
/// and in a window if it was to open one.
pub fn tell_failure(error: &std::io::Error, with_window: bool) {
    let (title, body) = (t!("from_snaps.failed_title"), t!("from_snaps.failed_body", error = error));
    eprintln!("{title}: {body}");
    if !with_window || adw::init().is_err() {
        return;
    }
    let dialog = adw::AlertDialog::new(Some(&title), Some(&body));
    dialog.add_response("close", &t!("from_snaps.close"));
    let main_loop = glib::MainLoop::new(None, false);
    let ends = main_loop.clone();
    dialog.choose(None::<&gtk::Widget>, None::<&gio::Cancellable>, move |_| ends.quit());
    main_loop.run();
}

/// The request of a command line. One that is wrong, or only asks for help, is answered here: Err is the
/// exit status. (Only the first `apertiph` checks its command line: this one was checked there.)
pub fn parse(cmdline: &gio::ApplicationCommandLine) -> Result<Request, u8> {
    let args: Vec<String> = cmdline.arguments().iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let cwd = cmdline.cwd().unwrap_or_else(|| PathBuf::from("/"));
    cli::parse(&args, &cwd).map_err(|e| {
        let (text, code) = (e.render().to_string(), e.exit_code());
        if code == 0 {
            cmdline.print_literal(&text)
        } else {
            cmdline.printerr_literal(&text)
        }
        code as u8
    })
}

/// Writes the answer in the terminal that asked, and gives the exit status.
pub fn tell(cmdline: &gio::ApplicationCommandLine, answer: Answer) -> u8 {
    match answer {
        Ok((text, _)) => {
            if !text.is_empty() {
                cmdline.print_literal(&format!("{text}\n"));
            }
            0
        }
        Err(e) => {
            cmdline.printerr_literal(&t!("cli.error_line", error = e));
            1
        }
    }
}

/// Runs Apertiph with this command line (already checked).
pub fn run(args: &[String]) -> glib::ExitCode {
    gio::resources_register_include!("apertiph.gresource").expect("the built-in icons");
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let state = App::new(&app);
    {
        let weak = Rc::downgrade(&state);
        app.connect_startup(move |app| {
            keys::bind_window_keys(app);
            style::watch();
        });
        let exported = dbus::export(move |req, reply| {
            let Some(a) = weak.upgrade() else { return };
            a.handle(req, reply);
        });
        *state.exported.borrow_mut() = exported;
    }
    {
        let weak = Rc::downgrade(&state);
        app.connect_activate(move |_| {
            let Some(a) = weak.upgrade() else { return };
            a.window().present();
        });
    }
    {
        let weak = Rc::downgrade(&state);
        app.connect_command_line(move |_, cmdline| match weak.upgrade() {
            Some(a) => a.command_line(cmdline),
            None => glib::ExitCode::FAILURE,
        });
    }
    let code = app.run_with_args(args);
    if state.status.get() != 0 { glib::ExitCode::from(state.status.get()) } else { code }
}

/// Needs a display and a home of its own: tests/grid.sh gives it both.
#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::testutil::{TempDir, find, in_a_window};
    use apertiph_core::library::{self, backup};

    fn start(app: &adw::Application) -> Rc<App> {
        let a = App::new(app);
        a.window().present();
        a
    }

    impl App {
        async fn until(&self, what: &str, is_so: impl Fn(&Window) -> bool) {
            for _ in 0..200 {
                if self.window.borrow().as_ref().is_some_and(|w| is_so(w)) {
                    return;
                }
                glib::timeout_future(Duration::from_millis(50)).await;
            }
            panic!("it doesn't come: {what}");
        }

        /// Presses a button of the question, once it is asked.
        async fn answer(self: &Rc<Self>, heading: &str, label: &str) {
            let heading_of = |w: &Window| {
                w.window.visible_dialog().and_downcast::<adw::AlertDialog>().and_then(|d| d.heading())
            };
            self.until(heading, |w| heading_of(w).as_deref() == Some(heading)).await;
            let is_it = |w: &gtk::Widget| {
                w.is_mapped()
                    && w.downcast_ref::<gtk::Button>().is_some_and(|b| b.label().as_deref() == Some(label))
            };
            let button = |w: &Window| {
                let dialog = w.window.visible_dialog()?;
                find(dialog.upcast_ref(), &is_it).and_downcast::<gtk::Button>()
            };
            self.until(label, |w| button(w).is_some()).await;
            let button = button(&self.window()).unwrap();
            button.emit_clicked();
        }

        async fn ask(self: &Rc<Self>, request: Request) -> Answer {
            let (tx, rx) = async_channel::bounded(1);
            self.handle(request, Box::new(move |r| drop(tx.send_blocking(r))));
            rx.recv().await.unwrap()
        }
    }

    /// The window gets wider and narrower under a tiling desktop: Return is still for Cancel, and the
    /// focus doesn't go to the picture.
    #[test]
    fn window_app_the_focus_stays_on_cancel() {
        in_a_window(async move |app| {
            let d = TempDir::new("app-focus");
            let picture = d.path().join("a.png");
            image::RgbImage::new(300, 200).save(&picture).unwrap();
            let a = start(app);
            let w = a.window();
            gtk::Settings::default().unwrap().set_gtk_xft_dpi(2 * 96 * 1024);
            w.window.set_default_size(1020, 700);
            w.editor.open(picture);
            let is_cancel = |w: &gtk::Widget| {
                let action = w.downcast_ref::<gtk::Button>().and_then(|b| b.action_name());
                w.is_mapped() && action.as_deref() == Some("edit.leave")
            };
            let cancel = |w: &Window| find(w.window.upcast_ref(), &is_cancel);
            a.until("Cancel", |w| cancel(w).is_some()).await;
            // (Some frames, of a second each.)
            glib::timeout_future(Duration::from_millis(3000)).await;
            assert!(cancel(&w).unwrap().grab_focus());
            for width in [440, 1020, 440] {
                w.window.set_default_size(width, 700);
                glib::timeout_future(Duration::from_millis(5000)).await;
                assert_eq!(w.window.width(), width);
                let focus = gtk::prelude::GtkWindowExt::focus(&w.window);
                assert!(focus.as_ref().is_some_and(is_cancel), "{width}: {focus:?}");
            }
            a.window.take().unwrap().window.destroy();
        });
    }

    fn spoil(file: &std::path::Path, at: usize) -> Vec<u8> {
        let mut bytes = std::fs::read(file).unwrap();
        let end = bytes.len().min(at + 40_000);
        bytes[at..end].fill(0xa5);
        std::fs::write(file, &bytes).unwrap();
        bytes
    }

    #[test]
    fn window_app_offers_a_backup_of_a_damaged_library() {
        in_a_window(async move |app| {
            let db = library::default_path();
            let shows = |album: &'static str| move |w: &Window| w.library.show_album(album).is_ok();
            {
                let conn = library::open(&db).unwrap();
                library::create_album(&conn, "One").unwrap();
                library::TABLES.make_backup(&conn, &db, backup::Why::Daily).unwrap();
                library::create_album(&conn, "Two").unwrap();
            }
            // Damaged from its start: nothing can be read.
            let spoilt = spoil(&db, 0);
            let a = start(app);
            a.answer(&t!("backup.damaged_heading"), &t!("backup.not_now")).await;
            glib::timeout_future(Duration::from_millis(500)).await;
            assert!(std::fs::read(&db).unwrap() == spoilt, "nothing is done without an answer");
            a.window.take().unwrap().window.destroy();
            // Again, and back: in a new window, which has the library.
            let a = start(app);
            let before = a.window().window.clone();
            a.answer(&t!("backup.damaged_heading"), &t!("backup.go_back")).await;
            a.until("the album", shows("One")).await;
            assert!(a.window().window != before && app.windows().len() == 1);
            assert!(!shows("Two")(&a.window()));
            // What is done now is kept.
            let add = |album: &str| {
                a.ask(Request::AddToAlbum(library::add_to_album::Plan { album: album.into(), files: vec![] }))
            };
            assert!(add("One").await.is_err(), "no pictures: the window answers");

            // Back to another while the window is open: it catches up, and Undo starts anew.
            let d = TempDir::new("app-restore");
            let picture = d.path().join("a.png");
            image::RgbImage::new(30, 20).save(&picture).unwrap();
            let plan = library::add_to_album::Plan { album: "Three".into(), files: vec![picture.clone()] };
            a.window().organiser.add_to_album(plan, None);
            a.until("the new album", shows("Three")).await;
            let lists = |w: &Window| {
                let is_it = |w: &gtk::Widget| {
                    w.is_mapped() && w.downcast_ref::<gtk::Label>().is_some_and(|l| l.label() == "Three")
                };
                find(w.library.page.upcast_ref(), &is_it).is_some()
            };
            a.until("the new album in the sidebar", lists).await;
            let window = a.window().window.clone();
            let said = a.ask(Request::Restore("latest".into())).await.unwrap().0;
            assert!(said.contains("-before-restore.db"), "{said}");
            a.until("the album gone from the sidebar", |w| !lists(w)).await;
            assert!(!shows("Three")(&a.window()));
            assert!(shows("One")(&a.window()) && a.window().window == window && picture.exists());
            // (An album made now has the number that "Three" had: Undo would take it for that.)
            library::create_album(&library::open(&db).unwrap(), "Four").unwrap();
            a.window().library.page.activate_action("pic.undo", None).unwrap();
            a.window().organiser.all_done().await;
            assert!(shows("One")(&a.window()) && shows("Four")(&a.window()));
            assert!(a.ask(Request::Restore("nothing".into())).await.is_err());
            let listed = a.ask(Request::ListBackups).await.unwrap().0;
            assert!(listed.lines().count() >= 2, "{listed}");
            a.window.take().unwrap().window.destroy();

            // Damaged further in: found by the check, and mended in the same window.
            library::open(&db).unwrap().execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
            spoil(&db, 4096);
            let a = start(app);
            a.answer(&t!("backup.damaged_heading"), &t!("backup.go_back")).await;
            a.until("the album", shows("One")).await;
            a.window.take().unwrap().window.destroy();

            // Gone.
            for file in ["library.db", "library.db-wal", "library.db-shm"] {
                let _ = std::fs::remove_file(db.with_file_name(file));
            }
            let a = start(app);
            a.answer(&t!("backup.gone_heading"), &t!("backup.start_empty")).await;
            a.until("a library", |_| db.exists()).await;
            glib::timeout_future(Duration::from_millis(1000)).await;
            assert!(!shows("One")(&a.window()) && !backup::list(&db).is_empty());
            a.window.take().unwrap().window.destroy();
        });
    }

    /// The window is closed while Apertiph still has something to do: what is asked for after that gets a
    /// new one.
    #[test]
    fn window_app_a_closed_window_is_not_used_again() {
        in_a_window(async move |app| {
            let a = start(app);
            let closed = a.window();
            closed.window.close();
            glib::timeout_future(Duration::from_millis(500)).await;
            a.ask(Request::Present).await.unwrap();
            assert!(a.window().window != closed.window);
            assert!(a.window().window.is_visible() && a.window().window.application().is_some());
            a.window.take().unwrap().window.destroy();
        });
    }
}
