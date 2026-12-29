//! The application: one Apertiph per session, the requests it gets (from its own command line, a
//! second `apertiph`, or D-Bus), and the window, made when something needs it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::contract::{dbus, style};
use crate::window::{ReplyFn, Window};
use crate::{APP_ID, keys, organise};
use apertiph_core::cli::{self, Request};
use apertiph_core::commands::{self, CommandResult};
use apertiph_core::library::add_to_album::{AddToAlbumResult, AlbumChoice};

/// The running application. There is one per session: a second `apertiph` gives its command line to the first
/// and waits for its answer and exit status. The window is made when something needs it.
struct App {
    application: adw::Application,
    window: RefCell<Option<Rc<Window>>>,
    dbus_interface: RefCell<Option<dbus::DbusInterface>>,
    /// The exit status of a command line run in this process (GApplication's own is 0 once the
    /// main loop ran).
    exit_code: Cell<u8>,
}

impl App {
    fn new(application: &adw::Application) -> Rc<App> {
        Rc::new(App {
            application: application.clone(),
            window: RefCell::default(),
            dbus_interface: RefCell::default(),
            exit_code: Cell::new(0),
        })
    }

    /// The window, if there is one. A window that was closed doesn't count: it has no application any more.
    /// One that is only hidden until its work is done still counts.
    fn existing_window(&self) -> Option<Rc<Window>> {
        self.window.borrow().clone().filter(|window| window.adw_window.application().is_some())
    }

    fn ensure_window(self: &Rc<Self>) -> Rc<Window> {
        if let Some(window) = self.existing_window() {
            return window;
        }
        let window = Window::new(&self.application);
        let weak = Rc::downgrade(self);
        window.viewer.connect_current_picture_changed(move |picture| {
            let Some(app) = weak.upgrade() else { return };
            if let Some(dbus_interface) = app.dbus_interface.borrow().as_ref() {
                dbus_interface.set_current_picture(
                    &picture.map(|picture| picture.to_string_lossy().into_owned()).unwrap_or_default(),
                );
            }
        });
        let weak = Rc::downgrade(self);
        window.organiser.connect_renew_window(move || {
            let weak = weak.clone();
            // Later, when the old window has finished what it is doing now.
            glib::idle_add_local_once(move || {
                if let Some(app) = weak.upgrade() {
                    app.renew_window();
                }
            });
        });
        *self.window.borrow_mut() = Some(window.clone());
        window
    }

    /// Carries out a request. Putting pictures into an album needs no window, unless Apertiph has
    /// to ask where to save some that won't last where they are.
    fn handle_request(self: &Rc<Self>, request: Request, reply: ReplyFn) {
        // A request without an album name falls through to the window, which asks for one.
        let plan = match &request {
            Request::Export(_) | Request::Import(_) => return self.export_or_import(request, reply),
            Request::ListBackups => return reply(commands::run_request(request)),
            Request::Restore(backup_name) => return self.restore_backup(backup_name.clone(), reply),
            Request::AddToAlbum(plan) if plan.album != AlbumChoice::AskUser => plan.clone(),
            _ => return self.ensure_window().handle_request(request, reply),
        };
        if let Some(window) = self.existing_window() {
            window.handle_request(request, reply);
            return;
        }
        // There is no window, and none is made unless Apertiph has to ask something.
        let hold_guard = self.application.hold();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let outcome = organise::add_to_album_in_background(plan.clone()).await;
            match (&outcome, weak.upgrade()) {
                (Ok(AddToAlbumResult::Temporary(_)), Some(app)) => {
                    let window = app.ensure_window();
                    window.present();
                    window.organiser.handle_add_to_album_result(plan, outcome, Some(reply));
                }
                _ => reply(commands::add_to_album_answer(&plan, outcome)),
            }
            drop(hold_guard);
        });
    }

    /// Export or import, without a window; an open window catches up after an import.
    fn export_or_import(self: &Rc<Self>, request: Request, reply: ReplyFn) {
        let hold_guard = self.application.hold();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let is_import = matches!(request, Request::Import(_));
            let answer = gio::spawn_blocking(move || commands::run_request(request))
                .await
                .unwrap_or_else(|_| Err(t!("error.stumbled")));
            if is_import && answer.is_ok() {
                if let Some(window) = weak.upgrade().and_then(|app| app.existing_window()) {
                    window.organiser.notify_marks_changed();
                }
            }
            reply(answer);
            drop(hold_guard);
        });
    }

    /// Goes back to a backup, without a window; an open window catches up.
    fn restore_backup(self: &Rc<Self>, backup_name: String, reply: ReplyFn) {
        let hold_guard = self.application.hold();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || commands::restore_library(&backup_name))
                .await
                .unwrap_or_else(|_| Err(t!("error.stumbled")));
            let window = weak.upgrade().and_then(|app| app.existing_window());
            if let (Ok(replaced), Some(window)) = (&result, window) {
                window.organiser.handle_library_replaced(replaced);
            }
            reply(result.map(|replaced| (replaced.text(), 0)));
            drop(hold_guard);
        });
    }

    /// The window was opened without a library (its file was damaged), and there is one now.
    fn renew_window(self: &Rc<Self>) {
        let hold_guard = self.application.hold();
        let Some(old_window) = self.window.take() else { return };
        let shown_picture = old_window.viewer.current_path();
        old_window.adw_window.destroy();
        let window = self.ensure_window();
        if let Some(path) = shown_picture {
            window.viewer.open_paths(&[path]);
        }
        window.present();
        drop(hold_guard);
    }

    /// A command line, from this process or a second `apertiph`.
    fn handle_command_line(self: &Rc<Self>, cmdline: &gio::ApplicationCommandLine) -> glib::ExitCode {
        let request = match parse_request(cmdline) {
            Ok(request) => request,
            Err(exit_code) => return glib::ExitCode::from(exit_code),
        };
        // The answer may come at once, or later (after a question). `immediate_exit_code` is set if it came
        // at once.
        let immediate_exit_code: Rc<Cell<Option<u8>>> = Rc::default();
        let (cmdline, code_from_reply, weak) =
            (cmdline.clone(), immediate_exit_code.clone(), Rc::downgrade(self));
        self.handle_request(
            request,
            Box::new(move |answer| {
                let exit_code = print_answer(&cmdline, answer);
                cmdline.set_exit_code(glib::ExitCode::from(exit_code));
                cmdline.done();
                code_from_reply.set(Some(exit_code));
                // The exit status of a second `apertiph` is its own, not this process's.
                if !cmdline.is_remote()
                    && let Some(app) = weak.upgrade()
                {
                    app.exit_code.set(exit_code);
                }
            }),
        );
        glib::ExitCode::from(immediate_exit_code.get().unwrap_or(0))
    }
}

/// Says why Apertiph doesn't start: the library and settings from Snaps couldn't be copied. Says it in the
/// terminal, and also in a window if `wants_window` (Apertiph would have opened one).
pub fn show_snaps_copy_failure(error: &std::io::Error, wants_window: bool) {
    let (title, body) = (t!("from_snaps.failed_title"), t!("from_snaps.failed_body", error = error));
    eprintln!("{title}: {body}");
    if !wants_window || adw::init().is_err() {
        return;
    }
    let dialog = adw::AlertDialog::new(Some(&title), Some(&body));
    dialog.add_response("close", &t!("from_snaps.close"));
    let main_loop = glib::MainLoop::new(None, false);
    let loop_to_quit = main_loop.clone();
    dialog.choose(None::<&gtk::Widget>, None::<&gio::Cancellable>, move |_| loop_to_quit.quit());
    main_loop.run();
}

/// The request that a command line makes. If the command line is wrong or only asks for help, this answers it
/// and returns the exit status as Err. (That is rare: `main` has already checked it, in the process it was
/// typed in.)
pub fn parse_request(cmdline: &gio::ApplicationCommandLine) -> Result<Request, u8> {
    let args: Vec<String> =
        cmdline.arguments().iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
    let cwd = cmdline.cwd().unwrap_or_else(|| PathBuf::from("/"));
    cli::parse(&args, &cwd).map_err(|e| {
        let (text, exit_code) = (e.render().to_string(), e.exit_code());
        if exit_code == 0 {
            cmdline.print_literal(&text)
        } else {
            cmdline.printerr_literal(&text)
        }
        exit_code as u8
    })
}

/// Writes the answer in the terminal that asked, and gives the exit status.
pub fn print_answer(cmdline: &gio::ApplicationCommandLine, answer: CommandResult) -> u8 {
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
    let application = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let app = App::new(&application);
    {
        let weak = Rc::downgrade(&app);
        application.connect_startup(move |application| {
            keys::bind_window_keys(application);
            style::watch_stylesheet();
        });
        let dbus_interface = dbus::export_interface(move |request, reply| {
            let Some(app) = weak.upgrade() else { return };
            app.handle_request(request, reply);
        });
        *app.dbus_interface.borrow_mut() = dbus_interface;
    }
    {
        let weak = Rc::downgrade(&app);
        application.connect_activate(move |_| {
            let Some(app) = weak.upgrade() else { return };
            app.ensure_window().present();
        });
    }
    {
        let weak = Rc::downgrade(&app);
        application.connect_command_line(move |_, cmdline| match weak.upgrade() {
            Some(app) => app.handle_command_line(cmdline),
            None => glib::ExitCode::FAILURE,
        });
    }
    let exit_code = application.run_with_args(args);
    if app.exit_code.get() != 0 { glib::ExitCode::from(app.exit_code.get()) } else { exit_code }
}

/// Needs a display and a home of its own: tests/grid.sh gives it both.
#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::testutil::{TempDir, find_widget, in_a_window};
    use apertiph_core::library::{self, backup};

    fn start_app(application: &adw::Application) -> Rc<App> {
        let app = App::new(application);
        app.ensure_window().present();
        app
    }

    impl App {
        async fn wait_until(&self, awaited: &str, condition: impl Fn(&Window) -> bool) {
            for _ in 0..400 {
                if self.window.borrow().as_ref().is_some_and(|window| condition(window)) {
                    return;
                }
                glib::timeout_future(Duration::from_millis(50)).await;
            }
            panic!("it doesn't come: {awaited}");
        }

        /// Presses a button of the question, once it is asked.
        async fn answer_question(self: &Rc<Self>, heading: &str, button_label: &str) {
            let heading_of = |window: &Window| {
                window
                    .adw_window
                    .visible_dialog()
                    .and_downcast::<adw::AlertDialog>()
                    .and_then(|dialog| dialog.heading())
            };
            self.wait_until(heading, |window| heading_of(window).as_deref() == Some(heading)).await;
            let is_wanted_button = |widget: &gtk::Widget| {
                widget.is_mapped()
                    && widget
                        .downcast_ref::<gtk::Button>()
                        .is_some_and(|button| button.label().as_deref() == Some(button_label))
            };
            let find_button = |window: &Window| {
                let dialog = window.adw_window.visible_dialog()?;
                find_widget(dialog.upcast_ref(), &is_wanted_button).and_downcast::<gtk::Button>()
            };
            self.wait_until(button_label, |window| find_button(window).is_some()).await;
            let button = find_button(&self.ensure_window()).unwrap();
            button.emit_clicked();
        }

        async fn send_request(self: &Rc<Self>, request: Request) -> CommandResult {
            let (answer_sender, answer_receiver) = async_channel::bounded(1);
            self.handle_request(request, Box::new(move |answer| drop(answer_sender.send_blocking(answer))));
            answer_receiver.recv().await.unwrap()
        }
    }

    /// A tiling desktop makes the window narrower and wider. The focus stays on Cancel, and doesn't go to the
    /// picture.
    #[test]
    fn window_app_the_focus_stays_on_cancel() {
        in_a_window(async move |application| {
            let temp_dir = TempDir::new("app-focus");
            let picture = temp_dir.path().join("a.png");
            image::RgbImage::new(300, 200).save(&picture).unwrap();
            let app = start_app(application);
            let window = app.ensure_window();
            gtk::Settings::default().unwrap().set_gtk_xft_dpi(2 * 96 * 1024);
            window.adw_window.set_default_size(1020, 700);
            window.editor.open(picture);
            let is_cancel_button = |widget: &gtk::Widget| {
                let action_name =
                    widget.downcast_ref::<gtk::Button>().and_then(|button| button.action_name());
                widget.is_mapped() && action_name.as_deref() == Some("edit.leave")
            };
            let find_cancel_button =
                |window: &Window| find_widget(window.adw_window.upcast_ref(), &is_cancel_button);
            app.wait_until("Cancel", |window| find_cancel_button(window).is_some()).await;
            // (Some frames, of a second each.)
            glib::timeout_future(Duration::from_millis(3000)).await;
            assert!(find_cancel_button(&window).unwrap().grab_focus());
            for width in [440, 1020, 440] {
                window.adw_window.set_default_size(width, 700);
                glib::timeout_future(Duration::from_millis(5000)).await;
                assert_eq!(window.adw_window.width(), width);
                let focus = gtk::prelude::GtkWindowExt::focus(&window.adw_window);
                assert!(focus.as_ref().is_some_and(is_cancel_button), "{width}: {focus:?}");
            }
            app.window.take().unwrap().adw_window.destroy();
        });
    }

    fn damage_file(file: &std::path::Path, offset: usize) -> Vec<u8> {
        let mut bytes = std::fs::read(file).unwrap();
        let end = bytes.len().min(offset + 40_000);
        bytes[offset..end].fill(0xa5);
        std::fs::write(file, &bytes).unwrap();
        bytes
    }

    #[test]
    fn window_app_offers_a_backup_of_a_damaged_library() {
        in_a_window(async move |application| {
            let library_path = library::default_path();
            let shows_album = |album_name: &'static str| {
                move |window: &Window| window.library_page.show_album(album_name).is_ok()
            };
            {
                let conn = library::open(&library_path).unwrap();
                library::create_album(&conn, "One").unwrap();
                library::TABLES.make_backup(&conn, &library_path, backup::Why::Daily).unwrap();
                library::create_album(&conn, "Two").unwrap();
            }
            // Damaged from its start: nothing can be read.
            let damaged_bytes = damage_file(&library_path, 0);
            let app = start_app(application);
            app.answer_question(&t!("backup.damaged_heading"), &t!("backup.not_now")).await;
            glib::timeout_future(Duration::from_millis(500)).await;
            assert!(
                std::fs::read(&library_path).unwrap() == damaged_bytes,
                "nothing is done without an answer"
            );
            app.window.take().unwrap().adw_window.destroy();
            // Again, and back: in a new window, which has the library.
            let app = start_app(application);
            let old_window = app.ensure_window().adw_window.clone();
            app.answer_question(&t!("backup.damaged_heading"), &t!("backup.go_back")).await;
            app.wait_until("the album", shows_album("One")).await;
            assert!(app.ensure_window().adw_window != old_window && application.windows().len() == 1);
            assert!(!shows_album("Two")(&app.ensure_window()));
            // What is done now is kept.
            let add_no_pictures_to = |album_name: &str| {
                app.send_request(Request::AddToAlbum(library::add_to_album::AddToAlbumPlan {
                    album: album_name.into(),
                    files: vec![],
                }))
            };
            assert!(add_no_pictures_to("One").await.is_err(), "no pictures: the window answers");

            // Back to another while the window is open: it catches up, and Undo starts anew.
            let temp_dir = TempDir::new("app-restore");
            let picture = temp_dir.path().join("a.png");
            image::RgbImage::new(30, 20).save(&picture).unwrap();
            let plan =
                library::add_to_album::AddToAlbumPlan { album: "Three".into(), files: vec![picture.clone()] };
            app.ensure_window().organiser.add_to_album(plan, None);
            app.wait_until("the new album", shows_album("Three")).await;
            let lists_album = |window: &Window| {
                let is_album_label = |widget: &gtk::Widget| {
                    widget.is_mapped()
                        && widget.downcast_ref::<gtk::Label>().is_some_and(|label| label.label() == "Three")
                };
                find_widget(window.library_page.page.upcast_ref(), &is_album_label).is_some()
            };
            app.wait_until("the new album in the sidebar", lists_album).await;
            let window = app.ensure_window().adw_window.clone();
            let answer_text = app.send_request(Request::Restore("latest".into())).await.unwrap().0;
            assert!(answer_text.contains("-before-restore.db"), "{answer_text}");
            app.wait_until("the album gone from the sidebar", |window| !lists_album(window)).await;
            assert!(!shows_album("Three")(&app.ensure_window()));
            assert!(
                shows_album("One")(&app.ensure_window())
                    && app.ensure_window().adw_window == window
                    && picture.exists()
            );
            // (An album made now has the number that "Three" had: Undo would take it for that.)
            library::create_album(&library::open(&library_path).unwrap(), "Four").unwrap();
            app.ensure_window().library_page.page.activate_action("pic.undo", None).unwrap();
            app.ensure_window().organiser.wait_until_idle().await;
            assert!(shows_album("One")(&app.ensure_window()) && shows_album("Four")(&app.ensure_window()));
            assert!(app.send_request(Request::Restore("nothing".into())).await.is_err());
            let backup_list = app.send_request(Request::ListBackups).await.unwrap().0;
            assert!(backup_list.lines().count() >= 2, "{backup_list}");
            app.window.take().unwrap().adw_window.destroy();

            // Damaged further in: found by the check, and mended in the same window.
            library::open(&library_path).unwrap().execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
            damage_file(&library_path, 4096);
            let app = start_app(application);
            app.answer_question(&t!("backup.damaged_heading"), &t!("backup.go_back")).await;
            // (The album can be read from the damaged file too, so it doesn't tell that the backup is back.)
            let is_whole = |_: &Window| {
                let conn = rusqlite::Connection::open(&library_path).unwrap();
                let answer = conn.query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0));
                answer.is_ok_and(|answer| answer == "ok")
            };
            app.wait_until("the backup", is_whole).await;
            app.ensure_window().organiser.wait_until_idle().await;
            assert!(shows_album("One")(&app.ensure_window()));
            app.window.take().unwrap().adw_window.destroy();

            // Gone.
            for file in ["library.db", "library.db-wal", "library.db-shm"] {
                let _ = std::fs::remove_file(library_path.with_file_name(file));
            }
            let app = start_app(application);
            app.answer_question(&t!("backup.gone_heading"), &t!("backup.start_empty")).await;
            app.wait_until("a library", |_| library_path.exists()).await;
            glib::timeout_future(Duration::from_millis(1000)).await;
            assert!(!shows_album("One")(&app.ensure_window()) && !backup::list(&library_path).is_empty());
            app.window.take().unwrap().adw_window.destroy();
        });
    }

    /// The window has been closed, but Apertiph is still running. The next request gets a new window.
    #[test]
    fn window_app_a_closed_window_is_not_used_again() {
        in_a_window(async move |application| {
            let app = start_app(application);
            let closed_window = app.ensure_window();
            closed_window.adw_window.close();
            glib::timeout_future(Duration::from_millis(500)).await;
            app.send_request(Request::PresentWindow).await.unwrap();
            assert!(app.ensure_window().adw_window != closed_window.adw_window);
            assert!(
                app.ensure_window().adw_window.is_visible()
                    && app.ensure_window().adw_window.application().is_some()
            );
            app.window.take().unwrap().adw_window.destroy();
        });
    }
}
