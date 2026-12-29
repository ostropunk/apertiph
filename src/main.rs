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

use apertiph_core::{cli, from_snaps};

pub const APP_ID: &str = "io.github.ostropunk.Apertiph";

fn main() -> glib::ExitCode {
    apertiph_core::start();
    let args: Vec<String> = std::env::args().collect();
    // D-Bus starts Apertiph with this flag (see the .service file). It is GApplication's, so our own command
    // line parser must not see it.
    let is_service = args.iter().any(|arg| arg == "--gapplication-service");
    // Copy what the user had in Snaps before anything is read: also the language of the answers below.
    let snaps_copy_result = from_snaps::copy_from_snaps(&glib::user_config_dir(), &glib::user_data_dir());
    let mut wants_window = true;
    if !is_service {
        // Mistakes, --help and --version answered here, in this terminal, before any window.
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let request = cli::parse(&args, &cwd);
        wants_window = request.as_ref().is_ok_and(cli::Request::opens_window);
        if let Err(e) = request {
            use std::io::IsTerminal;
            let exit_code = e.exit_code();
            let is_terminal = if exit_code == 0 {
                std::io::stdout().is_terminal()
            } else {
                std::io::stderr().is_terminal()
            };
            let text = if is_terminal { e.render().ansi().to_string() } else { e.render().to_string() };
            if exit_code == 0 {
                print!("{text}")
            } else {
                eprint!("{text}")
            }
            return glib::ExitCode::from(exit_code as u8);
        }
    }
    if let Err(e) = snaps_copy_result {
        app::show_snaps_copy_failure(&e, wants_window);
        return glib::ExitCode::FAILURE;
    }
    // A command needs a screen only if Apertiph has to ask something. If another Apertiph is running, it gets
    // the command instead.
    if !wants_window && !without_screen::is_another_running() && gtk::init().is_err() {
        return without_screen::run(&args);
    }
    app::run(&args)
}
