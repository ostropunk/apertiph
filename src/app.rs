//! The application: one Snaps per session, the requests it gets (from its own command line, a
//! second `snaps`, or D-Bus), and the window, made when something needs it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::contract::cli::{self, Request};
use crate::contract::{dbus, style};
use crate::library::bring::Outcome;
use crate::window::{Reply, Window};
use crate::{APP_ID, keys, organise};

/// One Snaps per session: a second `snaps` hands its command line to the first and waits for
/// its answer (and exit status). The window is made when something needs it.
struct App {
    app: adw::Application,
    window: RefCell<Option<Rc<Window>>>,
    exported: RefCell<Option<dbus::Exported>>,
    /// The exit status of a command line run in this process (GApplication's own is 0 once the
    /// main loop ran).
    status: Cell<i32>,
}

impl App {
    fn window(self: &Rc<Self>) -> Rc<Window> {
        if let Some(w) = self.window.borrow().as_ref() {
            return w.clone();
        }
        let w = Window::new(&self.app);
        let weak = Rc::downgrade(self);
        w.viewer.connect_current(move |p| {
            let Some(a) = weak.upgrade() else { return };
            if let Some(e) = a.exported.borrow().as_ref() {
                e.set_current(&p.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
            }
        });
        *self.window.borrow_mut() = Some(w.clone());
        w
    }

    /// Carries out a request. Putting pictures into an album needs no window, unless Snaps has
    /// to ask what to do with pictures from outside the library.
    fn handle(self: &Rc<Self>, request: Request, reply: Reply) {
        // No album named: it's asked in the window.
        let args = match &request {
            Request::Export(_) | Request::Import(_) => return self.transfer(request, reply),
            Request::AddToAlbum(args) if !args.album.is_empty() => args.clone(),
            _ => return self.window().handle(request, reply),
        };
        if let Some(w) = self.window.borrow().clone() {
            w.handle(request, reply);
            return;
        }
        // No window: none is made unless Snaps has to ask.
        let guard = self.app.hold();
        let plan = args.plan();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let outcome = organise::run_off_thread(plan.clone()).await;
            match (&outcome, weak.upgrade()) {
                (Ok(Outcome::Ask { .. }), Some(a)) => {
                    let w = a.window();
                    w.present();
                    w.organiser.settle(plan, outcome, Some(reply));
                }
                _ => reply(organise::answer(&plan, outcome)),
            }
            drop(guard);
        });
    }

    /// Export or import, without a window; an open window catches up after an import.
    fn transfer(self: &Rc<Self>, request: Request, reply: Reply) {
        use crate::library::transfer;
        let guard = self.app.hold();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let importing = matches!(request, Request::Import(_));
            let r = gio::spawn_blocking(move || match request {
                Request::Export(to) => {
                    transfer::in_default_library(|c| transfer::export(c, &to)).map(|e| e.text(&to))
                }
                Request::Import(from) => {
                    transfer::in_default_library(|c| transfer::import(c, &from)).map(|i| i.text())
                }
                _ => unreachable!(),
            })
            .await
            .unwrap_or_else(|_| Ok(t!("error.stumbled")));
            if importing && r.is_ok() {
                if let Some(w) = weak.upgrade().and_then(|a| a.window.borrow().clone()) {
                    w.organiser.marks_changed();
                }
            }
            reply(r.map(|t| (t, 0)).map_err(|e| e.to_string()));
            drop(guard);
        });
    }

    /// A command line, from this process or a second `snaps`.
    fn command_line(self: &Rc<Self>, cmdline: &gio::ApplicationCommandLine) -> glib::ExitCode {
        let args: Vec<String> =
            cmdline.arguments().iter().map(|a| a.to_string_lossy().into_owned()).collect();
        let cwd = cmdline.cwd().unwrap_or_else(|| PathBuf::from("/"));
        let request = match cli::parse(&args, &cwd) {
            Ok(r) => r,
            Err(e) => {
                // (Only the first `snaps` checks its command line: this one was checked there.)
                let (text, code) = (e.render().to_string(), e.exit_code());
                if code == 0 {
                    cmdline.print_literal(&text)
                } else {
                    cmdline.printerr_literal(&text)
                }
                self.status.set(code);
                return glib::ExitCode::from(code as u8);
            }
        };
        // The answer may come at once or later (after a question): `answered` says which.
        let answered: Rc<Cell<Option<i32>>> = Rc::default();
        let (cl, ans, weak) = (cmdline.clone(), answered.clone(), Rc::downgrade(self));
        self.handle(
            request,
            Box::new(move |r| {
                let code = match r {
                    Ok((text, _)) => {
                        if !text.is_empty() {
                            cl.print_literal(&format!("{text}\n"));
                        }
                        0
                    }
                    Err(e) => {
                        cl.printerr_literal(&t!("cli.error_line", error = e));
                        1
                    }
                };
                cl.set_exit_code(glib::ExitCode::from(code as u8));
                cl.done();
                ans.set(Some(code));
                if let Some(a) = weak.upgrade() {
                    a.status.set(code);
                }
            }),
        );
        glib::ExitCode::from(answered.get().unwrap_or(0) as u8)
    }
}

/// Runs Snaps with this command line (already checked).
pub fn run(args: &[String]) -> glib::ExitCode {
    gio::resources_register_include!("snaps.gresource").expect("the built-in icons");
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let state = Rc::new(App {
        app: app.clone(),
        window: RefCell::default(),
        exported: RefCell::default(),
        status: Cell::new(0),
    });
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
    if state.status.get() != 0 { glib::ExitCode::from(state.status.get() as u8) } else { code }
}
