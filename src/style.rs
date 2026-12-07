//! The user's own stylesheet, `~/.config/snaps/style.css`, on top of the theme: a bar or theme
//! switcher can recolour Snaps by writing it. Read at the start and again whenever it changes.

use gtk::{gdk, gio, glib, prelude::*};

pub fn path() -> std::path::PathBuf {
    glib::user_config_dir().join("snaps").join("style.css")
}

fn load(provider: &gtk::CssProvider) {
    match std::fs::read_to_string(path()) {
        Ok(css) => provider.load_from_string(&css),
        Err(_) => provider.load_from_string(""),
    }
}

/// Loads it for the whole display and keeps it up to date. Call once, at the start.
pub fn watch() {
    let Some(display) = gdk::Display::default() else { return };
    let provider = gtk::CssProvider::new();
    provider.connect_parsing_error(|_, section, error| {
        glib::g_warning!("snaps", "{}: {}: {}", path().display(), section.to_str(), error.message());
    });
    load(&provider);
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_USER);
    // The folder, not the file: an editor that saves by renaming, or a file made later, is seen too.
    let folder = glib::user_config_dir().join("snaps");
    let _ = std::fs::create_dir_all(&folder);
    let dir = gio::File::for_path(&folder);
    match dir.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
        Ok(monitor) => {
            monitor.connect_changed(move |_, file, other, _| {
                let ours = |f: Option<&gio::File>| f.and_then(|f| f.path()).is_some_and(|p| p == path());
                if ours(Some(file)) || ours(other) {
                    load(&provider);
                }
            });
            // Kept for as long as Snaps runs.
            std::mem::forget(monitor);
        }
        Err(e) => glib::g_debug!("snaps", "not watching the stylesheet: {e}"),
    }
}
