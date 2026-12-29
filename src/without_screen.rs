//! Runs commands where there is no screen, as over ssh or in a timer. The core carries them out, and GTK
//! isn't started. This still counts as the one Apertiph of the session, so no window can open the library
//! while a backup replaces it.

use apertiph_core::commands;
use gtk::gio::prelude::*;
use gtk::{gio, glib};

use crate::APP_ID;
use crate::app::{parse_request, print_answer};

/// Whether an Apertiph is running in this session, which then gets the command. (GApplication would find
/// out too, but only after GTK was tried, which takes much longer than this question.)
pub fn is_another_running() -> bool {
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else { return false };
    let answer = bus.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        Some(&(APP_ID,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
    );
    answer.ok().and_then(|answer| answer.get::<(bool,)>()).is_some_and(|(is_running,)| is_running)
}

/// Runs this command line (already checked), and those of others that come meanwhile.
pub fn run(args: &[String]) -> glib::ExitCode {
    let app = gio::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    app.connect_command_line(|_, cmdline| {
        let exit_code = parse_request(cmdline).map_or_else(
            |exit_code| exit_code,
            |request| print_answer(cmdline, commands::run_request(request)),
        );
        glib::ExitCode::from(exit_code)
    });
    app.run_with_args(args)
}
