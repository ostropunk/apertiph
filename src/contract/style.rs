//! The user's own stylesheet, `~/.config/apertiph/style.css`, on top of the theme: a bar or theme
//! switcher can recolour Apertiph by writing it. Read at the start and again whenever it changes.
//! It may be a link (a bar's theme, a dotfiles manager): then a change of the file it points to
//! counts too.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::{gdk, gio, glib, prelude::*};

pub fn path() -> PathBuf {
    glib::user_config_dir().join("apertiph").join("style.css")
}

fn load(provider: &gtk::CssProvider) {
    match std::fs::read_to_string(path()) {
        Ok(css) => provider.load_from_string(&css),
        Err(_) => provider.load_from_string(""),
    }
}

/// Watches the folder `dir` for changes to `file` (the folder, not the file: an editor that saves
/// by renaming, or a file made later, is seen too).
fn watch_folder(dir: &Path, file: PathBuf, changed: impl Fn() + 'static) -> Option<gio::FileMonitor> {
    let monitor = gio::File::for_path(dir)
        .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        .inspect_err(|e| glib::g_debug!("apertiph", "not watching {}: {e}", dir.display()))
        .ok()?;
    monitor.connect_changed(move |_, f, other, _| {
        let ours = |f: Option<&gio::File>| f.and_then(|f| f.path()).is_some_and(|p| p == file);
        if ours(Some(f)) || ours(other) {
            changed();
        }
    });
    Some(monitor)
}

/// Where the link points, if `style.css` is one: the folder of the file it ends at, and the file.
fn link_target() -> Option<(PathBuf, PathBuf)> {
    let p = path();
    p.symlink_metadata().ok().filter(|m| m.file_type().is_symlink())?;
    let target = std::fs::canonicalize(&p).ok()?;
    Some((target.parent()?.to_path_buf(), target))
}

/// Loads it for the whole display and keeps it up to date. Call once, at the start.
pub fn watch() {
    let Some(display) = gdk::Display::default() else { return };
    let provider = gtk::CssProvider::new();
    provider.connect_parsing_error(|_, section, error| {
        glib::g_warning!("apertiph", "{}: {}: {}", path().display(), section.to_str(), error.message());
    });
    load(&provider);
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_USER);

    // The file a link points to: watched apart, and watched anew when the link changes.
    let target: Rc<RefCell<Option<gio::FileMonitor>>> = Rc::default();
    let follow = {
        let (provider, target) = (provider.clone(), target.clone());
        move || {
            let p = provider.clone();
            *target.borrow_mut() =
                link_target().and_then(|(dir, file)| watch_folder(&dir, file, move || load(&p)));
        }
    };
    follow();
    let folder = glib::user_config_dir().join("apertiph");
    let _ = std::fs::create_dir_all(&folder);
    let own = watch_folder(&folder, path(), move || {
        load(&provider);
        follow();
    });
    // Kept for as long as Apertiph runs.
    std::mem::forget(own);
    std::mem::forget(target);
}
