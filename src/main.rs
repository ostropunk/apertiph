mod bring;
mod canvas;
mod cli;
mod dbus;
mod decode;
mod folder;
mod grid;
mod info;
mod library;
mod organise;
mod scanner;
mod settings;
mod style;
#[cfg(test)]
mod testutil;
mod thumbs;
mod viewer;
mod window;
mod zoom;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::bring::Outcome;
use crate::cli::Request;
use crate::window::{Reply, Window};

pub const APP_ID: &str = "io.github.ostropunk.Snaps";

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
            if let Some(a) = weak.upgrade() {
                if let Some(e) = a.exported.borrow().as_ref() {
                    e.set_current(&p.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
                }
            }
        });
        *self.window.borrow_mut() = Some(w.clone());
        w
    }

    /// Carries out a request. Putting pictures into an album needs no window, unless Snaps has
    /// to ask what to do with pictures from outside the library.
    fn handle(self: &Rc<Self>, request: Request, reply: Reply) {
        let Request::AddToAlbum(args) = &request else {
            self.window().handle(request, reply);
            return;
        };
        if let Some(w) = self.window.borrow().clone() {
            w.handle(request, reply);
            return;
        }
        let guard = self.app.hold();
        let plan = args.plan();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let p = plan.clone();
            let r = gio::spawn_blocking(move || {
                let mut conn =
                    library::open(&library::default_path()).map_err(|e| format!("The library: {e}"))?;
                bring::run(&mut conn, &p)
            })
            .await
            .unwrap_or_else(|_| Err("Snaps stumbled".into()));
            match r {
                Ok(Outcome::Done { album, added, .. }) => {
                    reply(Ok((bring::done_text(&album, added, plan.files.len()), added)))
                }
                Ok(Outcome::Ask { .. }) => {
                    if let Some(a) = weak.upgrade() {
                        let w = a.window();
                        w.present();
                        w.organiser.bring_in(plan, Some(reply));
                    }
                }
                Err(e) => reply(Err(e)),
            }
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
                        cl.printerr_literal(&format!("snaps: {e}\n"));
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

fn main() -> glib::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    // Started by D-Bus (the .service file): GApplication's own flag, no command line of ours.
    let service = args.iter().any(|a| a == "--gapplication-service");
    if !service {
        // Mistakes, --help and --version answered here, in this terminal, before any window.
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        if let Err(e) = cli::parse(&args, &cwd) {
            use std::io::IsTerminal;
            let code = e.exit_code();
            let tty =
                if code == 0 { std::io::stdout().is_terminal() } else { std::io::stderr().is_terminal() };
            let text = if tty { e.render().ansi().to_string() } else { e.render().to_string() };
            if code == 0 {
                print!("{text}")
            } else {
                eprint!("{text}")
            }
            return glib::ExitCode::from(code as u8);
        }
    }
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
            viewer::set_accels(app);
            style::watch();
        });
        let exported = dbus::export(move |req, reply| {
            if let Some(a) = weak.upgrade() {
                a.handle(req, reply);
            }
        });
        *state.exported.borrow_mut() = exported;
    }
    {
        let weak = Rc::downgrade(&state);
        app.connect_activate(move |_| {
            if let Some(a) = weak.upgrade() {
                a.window().present();
            }
        });
    }
    {
        let weak = Rc::downgrade(&state);
        app.connect_command_line(move |_, cmdline| match weak.upgrade() {
            Some(a) => a.command_line(cmdline),
            None => glib::ExitCode::FAILURE,
        });
    }
    let code = app.run_with_args(&args);
    if state.status.get() != 0 { glib::ExitCode::from(state.status.get() as u8) } else { code }
}
