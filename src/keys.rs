//! Every key Snaps answers to, in one table. The keys of actions (`win.…`, `viewer.…`, `pic.…`)
//! are bound from it, and the shortcuts window (`?`) lists it; keys handled in code (arrows,
//! Escape, the grid's own) are only listed. A new key goes here, and in the README's tables.

use adw::prelude::*;

pub struct Key {
    /// The shortcuts window's section.
    pub section: &'static str,
    /// What it does, as the shortcuts window says it ("": bound, not listed).
    pub what: &'static str,
    /// The action it triggers, or "" for a key handled in code.
    pub action: &'static str,
    /// The keys bound to the action (GTK accelerator syntax).
    pub keys: &'static [&'static str],
    /// The keys the shortcuts window shows, space-separated.
    pub shown: &'static str,
}

const fn key(
    section: &'static str,
    what: &'static str,
    action: &'static str,
    keys: &'static [&'static str],
    shown: &'static str,
) -> Key {
    Key { section, what, action, keys, shown }
}

/// Listed only: handled in code.
const fn listed(section: &'static str, what: &'static str, shown: &'static str) -> Key {
    Key { section, what, action: "", keys: &[], shown }
}

/// Bound only: one of a group the window lists as one line.
const fn bound(action: &'static str, keys: &'static [&'static str]) -> Key {
    Key { section: "", what: "", action, keys, shown: "" }
}

const MOVING: &str = "Moving";
const ZOOM: &str = "Zoom";
const LIBRARY: &str = "Library";
const ORGANISING: &str = "Organising";
const WINDOW: &str = "Window";

#[rustfmt::skip]
pub const KEYS: &[Key] = &[
    // The arrows step through pictures, or move a zoomed one (viewer::connect_input).
    key(MOVING, "Next picture", "viewer.next", &["space", "Page_Down"], "Right space Page_Down"),
    key(MOVING, "Previous picture", "viewer.previous", &["BackSpace", "Page_Up"], "Left BackSpace Page_Up"),
    key(MOVING, "First picture", "viewer.first", &["Home"], "Home"),
    key(MOVING, "Last picture", "viewer.last", &["End"], "End"),

    key(ZOOM, "Zoom in", "viewer.zoom-in", &["plus", "equal", "KP_Add", "<Ctrl>plus", "<Ctrl>equal"], "plus"),
    key(ZOOM, "Zoom out", "viewer.zoom-out", &["minus", "KP_Subtract", "<Ctrl>minus"], "minus"),
    key(ZOOM, "Fit to window", "viewer.zoom-fit", &["0", "KP_0"], "0"),
    key(ZOOM, "Show at 100%", "viewer.zoom-original", &["1", "KP_1"], "1"),
    listed(ZOOM, "Move a zoomed picture", "Left Right Up Down"),

    listed(LIBRARY, "Tabs: Library, Albums, Folders, Dates", "<Alt>1 <Alt>4"),
    bound("library.tab-library", &["<Alt>1"]),
    bound("library.tab-albums", &["<Alt>2"]),
    bound("library.tab-folders", &["<Alt>3"]),
    bound("library.tab-dates", &["<Alt>4"]),
    listed(LIBRARY, "Open the picture", "Return"),
    listed(LIBRARY, "Sidebar: open a folder, or into it", "Right plus"),
    listed(LIBRARY, "Sidebar: close a folder, or up to the one it's in", "Left minus"),
    listed(LIBRARY, "Back to the library", "Escape <Alt>Left"),
    listed(LIBRARY, "Choose more pictures", "<Ctrl>space <Shift>Right"),
    listed(LIBRARY, "Choose all", "<Ctrl>a"),
    listed(LIBRARY, "To the sidebar and the header bar", "Tab <Shift>Tab"),

    listed(ORGANISING, "Picture menu (where the pointer or focus is)", "Menu <Shift>F10"),
    listed(ORGANISING, "Rate 1 to 5 stars", "<Ctrl>1 <Ctrl>5"),
    bound("pic.rate-1", &["<Ctrl>1"]),
    bound("pic.rate-2", &["<Ctrl>2"]),
    bound("pic.rate-3", &["<Ctrl>3"]),
    bound("pic.rate-4", &["<Ctrl>4"]),
    bound("pic.rate-5", &["<Ctrl>5"]),
    key(ORGANISING, "No rating", "pic.rate-0", &["<Ctrl>0"], "<Ctrl>0"),
    key(ORGANISING, "Favourite", "pic.favourite", &["<Ctrl>d"], "<Ctrl>d"),
    key(ORGANISING, "Tags", "pic.tags", &["<Ctrl>t"], "<Ctrl>t"),
    key(ORGANISING, "Add to album", "pic.add-to-album", &["<Ctrl>l"], "<Ctrl>l"),
    key(ORGANISING, "Rotate right (the file)", "pic.turn-right", &["r"], "r"),
    key(ORGANISING, "Rotate left (the file)", "pic.turn-left", &["<Shift>r"], "<Shift>r"),
    key(ORGANISING, "Undo", "pic.undo", &["<Ctrl>z"], "<Ctrl>z"),
    key(ORGANISING, "Rename", "pic.rename", &["F2"], "F2"),
    key(ORGANISING, "Copy to folder", "pic.copy-to", &["<Ctrl><Shift>c"], "<Ctrl><Shift>c"),
    key(ORGANISING, "Move to folder", "pic.move-to", &["<Ctrl><Shift>m"], "<Ctrl><Shift>m"),
    key(ORGANISING, "Move to trash", "pic.trash", &["Delete"], "Delete"),
    key(ORGANISING, "Send to (the phone, the clipboard …)", "pic.send-to", &["<Ctrl><Shift>s"], "<Ctrl><Shift>s"),

    listed(WINDOW, "The menu (☰)", "F10"),
    key(WINDOW, "Open picture", "win.open", &["<Ctrl>o"], "<Ctrl>o"),
    key(WINDOW, "Open folder", "win.open-folder", &["<Ctrl><Shift>o"], "<Ctrl><Shift>o"),
    key(WINDOW, "Full screen", "viewer.fullscreen", &["F11", "f"], "f"),
    key(WINDOW, "Information", "viewer.info", &["i", "<Alt>Return"], "i"),
    key(WINDOW, "Slideshow (again: stop)", "win.slideshow", &["F5"], "F5"),
    // Space pauses only while a slideshow runs (viewer::connect_input).
    listed(WINDOW, "Pause the slideshow", "space"),
    key(WINDOW, "Keyboard shortcuts", "win.shortcuts", &["question", "<Ctrl>question"], "question"),
    key(WINDOW, "Close", "win.close", &["<Ctrl>w", "q"], "q"),
];

/// The window's keys (`win.…`) go to the application: GTK reaches window actions that way.
pub fn bind_window_keys(app: &adw::Application) {
    for k in KEYS.iter().filter(|k| k.action.starts_with("win.")) {
        app.set_accels_for_action(k.action, k.keys);
    }
}

/// The keys of actions starting with `prefix` (`"viewer."`, `"pic."`), for a page: they work
/// while the focus is in it.
pub fn page_keys(prefix: &str) -> gtk::ShortcutController {
    let c = gtk::ShortcutController::new();
    for k in KEYS.iter().filter(|k| k.action.starts_with(prefix)) {
        for key in k.keys {
            if let Some(trigger) = gtk::ShortcutTrigger::parse_string(key) {
                c.add_shortcut(gtk::Shortcut::new(Some(trigger), Some(gtk::NamedAction::new(k.action))));
            }
        }
    }
    c
}

/// The shortcuts window: the table, section by section.
pub fn shortcuts_dialog() -> adw::ShortcutsDialog {
    let dialog = adw::ShortcutsDialog::new();
    let mut sections: Vec<&str> = vec![];
    for k in KEYS {
        if !k.section.is_empty() && !sections.contains(&k.section) {
            sections.push(k.section);
        }
    }
    for title in sections {
        let section = adw::ShortcutsSection::new(Some(title));
        for k in KEYS.iter().filter(|k| k.section == title && !k.what.is_empty()) {
            section.add(adw::ShortcutsItem::new(k.what, k.shown));
        }
        dialog.add(section);
    }
    dialog
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_parses_and_is_bound_once() {
        let mut seen: Vec<(&str, &str)> = vec![];
        for k in KEYS {
            for key in k.keys {
                // (Whether GTK reads them needs a display: the VM tests press them.)
                assert!(!key.is_empty() && !key.contains(' '), "“{key}”: one key each");
                let scope = k.action.split('.').next().unwrap();
                assert!(!seen.contains(&(scope, key)), "{key} is bound twice in {scope}");
                seen.push((scope, key));
            }
            assert!(k.what.is_empty() || !k.shown.is_empty(), "{}: nothing shown", k.what);
        }
    }
}
