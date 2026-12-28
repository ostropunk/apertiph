//! Apertiph: a picture viewer that can also organise. Here: the command line is checked, then the
//! application runs (`app`). How the code is laid out: docs/specs.md, "The code".

#[macro_use]
mod lang;
mod app;
mod canvas;
mod colour_profile;
mod contract;
mod decode;
mod editor;
mod edits;
mod fitted;
mod folder;
mod from_snaps;
mod fsx;
mod grid;
mod heif;
mod info;
mod keys;
mod library;
mod names;
mod organise;
mod places;
mod raw;
mod scanner;
mod settings;
mod sidecars;
#[cfg(test)]
mod testutil;
mod thumbs;
mod turn;
mod turn_log;
mod ui;
mod viewer;
mod window;
mod xmp;
mod zoom;

use std::path::PathBuf;

use gtk::glib;

use crate::contract::cli;

pub const APP_ID: &str = "io.github.ostropunk.Apertiph";

fn main() -> glib::ExitCode {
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
        from_snaps::tell_failure(&e, with_window);
        return glib::ExitCode::FAILURE;
    }
    app::run(&args)
}
