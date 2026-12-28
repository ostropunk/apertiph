//! Every key Apertiph answers to, in one table. The keys of actions (`win.…`, `viewer.…`, `pic.…`)
//! are bound from it, and the shortcuts window (`?`) lists it; keys handled in code (arrows,
//! Escape, the grid's own) are only listed. A new key goes here, and in the README's tables.

mod held;

pub use held::{is_repeating, stop_repeats};

use adw::prelude::*;

pub struct Key {
    /// The shortcuts window's section (the key of its text).
    pub section: &'static str,
    /// What it does, the key of its text in the shortcuts window ("": bound, not listed).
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

const MOVING: &str = "keys.section.moving";
const ZOOM: &str = "keys.section.zoom";
const LIBRARY: &str = "keys.section.library";
const ORGANISING: &str = "keys.section.organising";
const EDITING: &str = "keys.section.editing";
const WINDOW: &str = "keys.section.window";

#[rustfmt::skip]
pub const KEYS: &[Key] = &[
    // The arrows step through pictures, or move a zoomed one (viewer::connect_input).
    key(MOVING, "keys.next_picture", "viewer.next", &["space", "Page_Down"], "Right space Page_Down"),
    key(MOVING, "keys.previous_picture", "viewer.previous", &["BackSpace", "Page_Up"], "Left BackSpace Page_Up"),
    key(MOVING, "keys.first_picture", "viewer.first", &["Home"], "Home"),
    key(MOVING, "keys.last_picture", "viewer.last", &["End"], "End"),

    key(ZOOM, "keys.zoom_in", "viewer.zoom-in", &["plus", "equal", "KP_Add", "<Ctrl>plus", "<Ctrl>equal"], "plus"),
    key(ZOOM, "keys.zoom_out", "viewer.zoom-out", &["minus", "KP_Subtract", "<Ctrl>minus"], "minus"),
    key(ZOOM, "keys.fit_to_window", "viewer.zoom-fit", &["0", "KP_0"], "0"),
    key(ZOOM, "keys.show_at_100", "viewer.zoom-original", &["1", "KP_1"], "1"),
    listed(ZOOM, "keys.move_a_zoomed_picture", "Left Right Up Down"),

    listed(LIBRARY, "keys.tabs_library_albums_folders_dates", "<Alt>1 <Alt>4"),
    bound("library.tab-library", &["<Alt>1"]),
    bound("library.tab-albums", &["<Alt>2"]),
    bound("library.tab-folders", &["<Alt>3"]),
    bound("library.tab-dates", &["<Alt>4"]),
    listed(LIBRARY, "keys.open_the_picture", "Return"),
    listed(LIBRARY, "keys.sidebar_open_a_folder_or_into_it", "Right plus"),
    listed(LIBRARY, "keys.sidebar_close_a_folder_or_up_to_the_one", "Left minus"),
    listed(LIBRARY, "keys.back_to_the_library", "Escape <Alt>Left"),
    listed(LIBRARY, "keys.choose_more_pictures", "<Ctrl>space <Shift>Right"),
    listed(LIBRARY, "keys.choose_all", "<Ctrl>a"),
    listed(LIBRARY, "keys.to_the_sidebar_and_the_header_bar", "Tab <Shift>Tab"),

    listed(ORGANISING, "keys.picture_menu", "Menu <Shift>F10"),
    listed(ORGANISING, "keys.rate_1_to_5_stars", "<Ctrl>1 <Ctrl>5"),
    bound("pic.rate-1", &["<Ctrl>1"]),
    bound("pic.rate-2", &["<Ctrl>2"]),
    bound("pic.rate-3", &["<Ctrl>3"]),
    bound("pic.rate-4", &["<Ctrl>4"]),
    bound("pic.rate-5", &["<Ctrl>5"]),
    key(ORGANISING, "keys.no_rating", "pic.rate-0", &["<Ctrl>0"], "<Ctrl>0"),
    key(ORGANISING, "keys.favourite", "pic.favourite", &["<Ctrl>d"], "<Ctrl>d"),
    key(ORGANISING, "keys.tags", "pic.tags", &["<Ctrl>t"], "<Ctrl>t"),
    key(ORGANISING, "keys.add_to_album", "pic.add-to-album", &["<Ctrl>l"], "<Ctrl>l"),
    key(ORGANISING, "keys.rotate_right", "pic.turn-right", &["r"], "r"),
    key(ORGANISING, "keys.rotate_left", "pic.turn-left", &["<Shift>r"], "<Shift>r"),
    key(ORGANISING, "keys.edit", "pic.edit", &["e"], "e"),
    key(ORGANISING, "keys.undo", "pic.undo", &["<Ctrl>z"], "<Ctrl>z"),
    key(ORGANISING, "keys.rename", "pic.rename", &["F2"], "F2"),
    key(ORGANISING, "keys.copy_to_folder", "pic.copy-to", &["<Ctrl><Shift>c"], "<Ctrl><Shift>c"),
    key(ORGANISING, "keys.move_to_folder", "pic.move-to", &["<Ctrl><Shift>m"], "<Ctrl><Shift>m"),
    key(ORGANISING, "keys.move_to_trash", "pic.trash", &["Delete"], "Delete"),
    key(ORGANISING, "keys.send_to", "pic.send-to", &["<Ctrl><Shift>s"], "<Ctrl><Shift>s"),

    key(EDITING, "keys.edit_select", "edit.select", &["s"], "s"),
    key(EDITING, "keys.edit_text", "edit.text", &["t"], "t"),
    key(EDITING, "keys.edit_hide", "edit.hide", &["h"], "h"),
    key(EDITING, "keys.edit_draw", "edit.draw", &["d"], "d"),
    key(EDITING, "keys.edit_arrow", "edit.arrow", &["a"], "a"),
    key(EDITING, "keys.edit_shape", "edit.shape", &["b"], "b"),
    key(EDITING, "keys.edit_crop", "edit.crop", &["c"], "c"),
    key(EDITING, "keys.edit_put", "edit.put", &["Return", "KP_Enter"], "Return"),
    key(EDITING, "keys.edit_next", "edit.next", &["space"], "space"),
    // In code (editor::input): Ctrl moves and sizes by one pixel.
    listed(EDITING, "keys.edit_move", "Left Right Up Down"),
    listed(EDITING, "keys.edit_size", "<Shift>Right <Shift>Down"),
    key(EDITING, "keys.edit_delete", "edit.delete", &["Delete", "BackSpace"], "Delete"),
    key(EDITING, "keys.undo", "edit.undo", &["<Ctrl>z"], "<Ctrl>z"),
    key(EDITING, "keys.edit_redo", "edit.redo", &["<Ctrl><Shift>z", "<Ctrl>y"], "<Ctrl><Shift>z"),
    key(EDITING, "keys.edit_save_copy", "edit.save-copy", &["<Ctrl>s"], "<Ctrl>s"),
    key(EDITING, "keys.edit_done", "edit.done", &["<Ctrl>Return"], "<Ctrl>Return"),
    listed(EDITING, "keys.edit_leave", "Escape"),

    listed(WINDOW, "keys.the_menu", "F10"),
    key(WINDOW, "keys.open_picture", "win.open", &["<Ctrl>o"], "<Ctrl>o"),
    key(WINDOW, "keys.open_folder", "win.open-folder", &["<Ctrl><Shift>o"], "<Ctrl><Shift>o"),
    key(WINDOW, "keys.full_screen", "viewer.fullscreen", &["F11", "f"], "f"),
    key(WINDOW, "keys.information", "viewer.info", &["i", "<Alt>Return"], "i"),
    key(WINDOW, "keys.slideshow", "win.slideshow", &["F5"], "F5"),
    // Space pauses only while a slideshow runs (viewer::connect_input).
    listed(WINDOW, "keys.pause_the_slideshow", "space"),
    key(WINDOW, "keys.pause_the_animation", "viewer.play-animation", &["p"], "p"),
    key(WINDOW, "keys.keyboard_shortcuts", "win.shortcuts", &["question", "<Ctrl>question"], "question"),
    key(WINDOW, "keys.close", "win.close", &["<Ctrl>w", "q"], "q"),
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

/// Which way an arrow key points.
pub fn arrow(key: gtk::gdk::Key) -> Option<(f64, f64)> {
    use gtk::gdk::Key;
    Some(match key {
        Key::Left | Key::KP_Left => (-1.0, 0.0),
        Key::Right | Key::KP_Right => (1.0, 0.0),
        Key::Up | Key::KP_Up => (0.0, -1.0),
        Key::Down | Key::KP_Down => (0.0, 1.0),
        _ => return None,
    })
}

/// The keys of the pages' actions while a toast has the focus (its button): it isn't in the page,
/// so `page_keys` doesn't hear them. `to_page` brings the focus back to the page `nav` shows, and
/// the key does there what it always does.
pub fn toast_keys(nav: &adw::NavigationView, to_page: impl Fn() + 'static) -> gtk::EventControllerKey {
    use gtk::glib::Propagation::{Proceed, Stop};
    let c = gtk::EventControllerKey::new();
    let shortcuts: Vec<(gtk::ShortcutTrigger, &str)> = KEYS
        .iter()
        .flat_map(|k| {
            k.keys.iter().filter_map(|key| Some((gtk::ShortcutTrigger::parse_string(key)?, k.action)))
        })
        .collect();
    let nav = nav.downgrade();
    c.connect_key_pressed(move |c, _, _, _| {
        let Some(nav) = nav.upgrade() else { return Proceed };
        let (Some(event), Some(page)) = (c.current_event(), nav.visible_page()) else { return Proceed };
        // From the page itself: it has had the key already.
        if nav.root().and_then(|r| r.focus()).is_some_and(|f| f.is_ancestor(&nav)) {
            return Proceed;
        }
        // A page's actions are in the groups `pic` and its tag.
        let of_page = |action: &str| {
            action
                .split_once('.')
                .is_some_and(|(group, _)| group == "pic" || page.tag().is_some_and(|t| t == group))
        };
        let is_pressed = |t: &gtk::ShortcutTrigger| t.trigger(&event, false) == gtk::gdk::KeyMatch::Exact;
        let Some((_, action)) = shortcuts.iter().find(|(t, action)| of_page(action) && is_pressed(t)) else {
            return Proceed;
        };
        to_page();
        if WidgetExt::activate_action(&page, action, None).is_ok() { Stop } else { Proceed }
    });
    c
}

/// The shortcuts window: the table, section by section.
pub fn shortcuts_dialog() -> adw::ShortcutsDialog {
    keycap_font();
    let dialog = adw::ShortcutsDialog::new();
    dialog.add_css_class("apertiph-keys");
    let mut sections: Vec<&str> = vec![];
    for k in KEYS {
        if !k.section.is_empty() && !sections.contains(&k.section) {
            sections.push(k.section);
        }
    }
    for title in sections {
        let section = adw::ShortcutsSection::new(Some(&t!(title)));
        for k in KEYS.iter().filter(|k| k.section == title && !k.what.is_empty()) {
            section.add(adw::ShortcutsItem::new(&t!(k.what), k.shown));
        }
        dialog.add(section);
    }
    dialog
}

/// Keycaps in a font whose ← → and ␣ are full size: a monospace UI font may draw them tiny
/// (Hurmit's are a dot). Adwaita Sans comes with libadwaita; the user's stylesheet still wins.
fn keycap_font() {
    thread_local!(static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    let Some(display) = gtk::gdk::Display::default() else { return };
    if DONE.replace(true) {
        return;
    }
    let provider = gtk::CssProvider::new();
    provider.load_from_string(".apertiph-keys .keycap { font-family: \"Adwaita Sans\", sans-serif; }");
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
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
