//! The user's own stylesheet, `~/.config/apertiph/style.css`, on top of the theme: a bar or theme
//! switcher can recolour Apertiph by writing it. Read at the start and again whenever it changes.
//! It may be a link (a bar's theme, a dotfiles manager): then a change of the file it points to
//! counts too.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::{gdk, gio, glib, prelude::*};

pub fn stylesheet_path() -> PathBuf {
    glib::user_config_dir().join("apertiph").join("style.css")
}

fn load_stylesheet(provider: &gtk::CssProvider) {
    match std::fs::read_to_string(stylesheet_path()) {
        Ok(css) => provider.load_from_string(&css),
        Err(_) => provider.load_from_string(""),
    }
}

/// Calls `on_change` when `file` changes. Watches its folder, `folder`, not the file itself, so that it also
/// notices a file that is made later, or that an editor replaces when it saves.
fn watch_file_in_folder(
    folder: &Path,
    file: PathBuf,
    on_change: impl Fn() + 'static,
) -> Option<gio::FileMonitor> {
    let monitor = gio::File::for_path(folder)
        .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        .inspect_err(|e| glib::g_debug!("apertiph", "not watching {}: {e}", folder.display()))
        .ok()?;
    monitor.connect_changed(move |_, changed_file, other_file, _| {
        let is_watched_file = |candidate: Option<&gio::File>| {
            candidate.and_then(|candidate| candidate.path()).is_some_and(|path| path == file)
        };
        if is_watched_file(Some(changed_file)) || is_watched_file(other_file) {
            on_change();
        }
    });
    Some(monitor)
}

/// If `style.css` is a link: the file that it leads to in the end, and the folder of that file (the folder
/// first).
fn link_target() -> Option<(PathBuf, PathBuf)> {
    let link = stylesheet_path();
    link.symlink_metadata().ok().filter(|metadata| metadata.file_type().is_symlink())?;
    let target = std::fs::canonicalize(&link).ok()?;
    Some((target.parent()?.to_path_buf(), target))
}

/// Loads the user's stylesheet for the whole display, and loads it again when it changes. Call once, at the
/// start.
pub fn watch_stylesheet() {
    let Some(display) = gdk::Display::default() else { return };
    let provider = gtk::CssProvider::new();
    provider.connect_parsing_error(|_, section, error| {
        glib::g_warning!(
            "apertiph",
            "{}: {}: {}",
            stylesheet_path().display(),
            section.to_str(),
            error.message()
        );
    });
    load_stylesheet(&provider);
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_USER);

    // If the stylesheet is a link, the file it leads to has a monitor of its own, made again when the link
    // changes.
    let target_monitor: Rc<RefCell<Option<gio::FileMonitor>>> = Rc::default();
    let watch_link_target = {
        let (provider, target_monitor) = (provider.clone(), target_monitor.clone());
        move || {
            let provider = provider.clone();
            *target_monitor.borrow_mut() = link_target().and_then(|(folder, file)| {
                watch_file_in_folder(&folder, file, move || load_stylesheet(&provider))
            });
        }
    };
    watch_link_target();
    let folder = glib::user_config_dir().join("apertiph");
    let _ = std::fs::create_dir_all(&folder);
    let folder_monitor = watch_file_in_folder(&folder, stylesheet_path(), move || {
        load_stylesheet(&provider);
        watch_link_target();
    });
    // Kept for as long as Apertiph runs.
    std::mem::forget(folder_monitor);
    std::mem::forget(target_monitor);
}
