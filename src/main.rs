//! Apertiph: a picture viewer that can also organise. Here: the command line is checked, then the
//! application runs (`app`). How the code is laid out: docs/specs.md, "The code".

#[macro_use]
extern crate apertiph_core;

mod app;
mod canvas;
mod contract;
mod editor;
mod fitted;
mod grid;
mod keys;
#[cfg(test)]
mod lang_tests;
mod organise;
#[cfg(test)]
mod testutil;
mod ui;
mod viewer;
mod window;
mod without_screen;

use std::path::PathBuf;

use gtk::glib;

use apertiph_core::{cli, from_snaps, lang};

pub const APP_ID: &str = "io.github.ostropunk.Apertiph";

fn main() -> glib::ExitCode {
    lang::use_system_locale();
    let args: Vec<String> = std::env::args().collect();
    // Started by D-Bus (the .service file): GApplication's own flag, no command line of ours.
    let service = args.iter().any(|a| a == "--gapplication-service");
    // Before anything is read, also the language of the answers below.
    let brought = from_snaps::bring_over(&glib::user_config_dir(), &glib::user_data_dir());
    let mut with_window = true;
    if !service {
        // Mistakes, --help and --version answered here, in this terminal, before any window.
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let request = cli::parse(&args, &cwd);
        with_window = request.as_ref().is_ok_and(cli::Request::opens_window);
        if let Err(e) = request {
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
    if let Err(e) = brought {
        app::tell_failure(&e, with_window);
        return glib::ExitCode::FAILURE;
    }
    // A command needs a screen only if Apertiph has to ask something. (Another that is running gets it.)
    if !with_window && !without_screen::is_another_running() && gtk::init().is_err() {
        return without_screen::run(&args);
    }
    app::run(&args)
}
