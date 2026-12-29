//! Every key that Apertiph answers to, in one table. The keys of actions (`win.…`, `viewer.…`, `pic.…`,
//! `library.…`, `edit.…`) are bound from it, and the shortcuts window (`?`) lists it. Keys handled in code
//! (arrows, Escape, the grid's own) are only listed. A new key goes here, and in the README's tables.

mod repeats;

pub use repeats::{block_unwanted_repeats, is_from_key_repeat};

use adw::prelude::*;

pub struct KeyTableEntry {
    /// The section of the shortcuts window it is in: the language key of the section's title.
    pub section_text_key: &'static str,
    /// What it does: the language key of its text in the shortcuts window. "" for one that is bound but not
    /// listed.
    pub action_text_key: &'static str,
    /// The action it triggers, or "" for a key handled in code.
    pub action: &'static str,
    /// The keys bound to the action (GTK accelerator syntax).
    pub accelerators: &'static [&'static str],
    /// The keys the shortcuts window shows, space-separated.
    pub shown_keys: &'static str,
}

/// Bound to an action, and listed in the shortcuts window.
const fn bound_and_listed(
    section_text_key: &'static str,
    action_text_key: &'static str,
    action: &'static str,
    accelerators: &'static [&'static str],
    shown_keys: &'static str,
) -> KeyTableEntry {
    KeyTableEntry { section_text_key, action_text_key, action, accelerators, shown_keys }
}

/// Listed only: handled in code.
const fn listed_only(
    section_text_key: &'static str,
    action_text_key: &'static str,
    shown_keys: &'static str,
) -> KeyTableEntry {
    KeyTableEntry { section_text_key, action_text_key, action: "", accelerators: &[], shown_keys }
}

/// Bound only: one of a group that the shortcuts window lists as one line (as Ctrl+1 to Ctrl+5).
const fn bound_only(action: &'static str, accelerators: &'static [&'static str]) -> KeyTableEntry {
    KeyTableEntry { section_text_key: "", action_text_key: "", action, accelerators, shown_keys: "" }
}

const MOVING_SECTION: &str = "keys.section.moving";
const ZOOM_SECTION: &str = "keys.section.zoom";
const LIBRARY_SECTION: &str = "keys.section.library";
const ORGANISING_SECTION: &str = "keys.section.organising";
const EDITING_SECTION: &str = "keys.section.editing";
const WINDOW_SECTION: &str = "keys.section.window";

#[rustfmt::skip]
pub const KEY_TABLE: &[KeyTableEntry] = &[
    // Right and Left are listed here, but handled in code (viewer::connect_input): they step through the
    // pictures, or move a zoomed one.
    bound_and_listed(MOVING_SECTION, "keys.next_picture", "viewer.next", &["space", "Page_Down"], "Right space Page_Down"),
    bound_and_listed(MOVING_SECTION, "keys.previous_picture", "viewer.previous", &["BackSpace", "Page_Up"], "Left BackSpace Page_Up"),
    bound_and_listed(MOVING_SECTION, "keys.first_picture", "viewer.first", &["Home"], "Home"),
    bound_and_listed(MOVING_SECTION, "keys.last_picture", "viewer.last", &["End"], "End"),

    bound_and_listed(ZOOM_SECTION, "keys.zoom_in", "viewer.zoom-in", &["plus", "equal", "KP_Add", "<Ctrl>plus", "<Ctrl>equal"], "plus"),
    bound_and_listed(ZOOM_SECTION, "keys.zoom_out", "viewer.zoom-out", &["minus", "KP_Subtract", "<Ctrl>minus"], "minus"),
    bound_and_listed(ZOOM_SECTION, "keys.fit_to_window", "viewer.zoom-fit", &["0", "KP_0"], "0"),
    bound_and_listed(ZOOM_SECTION, "keys.show_at_100", "viewer.zoom-original", &["1", "KP_1"], "1"),
    listed_only(ZOOM_SECTION, "keys.move_a_zoomed_picture", "Left Right Up Down"),

    listed_only(LIBRARY_SECTION, "keys.tabs_library_albums_folders_dates", "<Alt>1 <Alt>4"),
    bound_only("library.tab-library", &["<Alt>1"]),
    bound_only("library.tab-albums", &["<Alt>2"]),
    bound_only("library.tab-folders", &["<Alt>3"]),
    bound_only("library.tab-dates", &["<Alt>4"]),
    listed_only(LIBRARY_SECTION, "keys.open_the_picture", "Return"),
    listed_only(LIBRARY_SECTION, "keys.sidebar_open_a_folder_or_into_it", "Right plus"),
    listed_only(LIBRARY_SECTION, "keys.sidebar_close_a_folder_or_up_to_the_one", "Left minus"),
    listed_only(LIBRARY_SECTION, "keys.back_to_the_library", "Escape <Alt>Left"),
    listed_only(LIBRARY_SECTION, "keys.choose_more_pictures", "<Ctrl>space <Shift>Right"),
    listed_only(LIBRARY_SECTION, "keys.choose_all", "<Ctrl>a"),
    listed_only(LIBRARY_SECTION, "keys.to_the_sidebar_and_the_header_bar", "Tab <Shift>Tab"),

    listed_only(ORGANISING_SECTION, "keys.picture_menu", "Menu <Shift>F10"),
    listed_only(ORGANISING_SECTION, "keys.rate_1_to_5_stars", "<Ctrl>1 <Ctrl>5"),
    bound_only("pic.rate-1", &["<Ctrl>1"]),
    bound_only("pic.rate-2", &["<Ctrl>2"]),
    bound_only("pic.rate-3", &["<Ctrl>3"]),
    bound_only("pic.rate-4", &["<Ctrl>4"]),
    bound_only("pic.rate-5", &["<Ctrl>5"]),
    bound_and_listed(ORGANISING_SECTION, "keys.no_rating", "pic.rate-0", &["<Ctrl>0"], "<Ctrl>0"),
    bound_and_listed(ORGANISING_SECTION, "keys.favourite", "pic.favourite", &["<Ctrl>d"], "<Ctrl>d"),
    bound_and_listed(ORGANISING_SECTION, "keys.tags", "pic.tags", &["<Ctrl>t"], "<Ctrl>t"),
    bound_and_listed(ORGANISING_SECTION, "keys.add_to_album", "pic.add-to-album", &["<Ctrl>l"], "<Ctrl>l"),
    bound_and_listed(ORGANISING_SECTION, "keys.rotate_right", "pic.turn-right", &["r"], "r"),
    bound_and_listed(ORGANISING_SECTION, "keys.rotate_left", "pic.turn-left", &["<Shift>r"], "<Shift>r"),
    bound_and_listed(ORGANISING_SECTION, "keys.edit", "pic.edit", &["e"], "e"),
    bound_and_listed(ORGANISING_SECTION, "keys.undo", "pic.undo", &["<Ctrl>z"], "<Ctrl>z"),
    bound_and_listed(ORGANISING_SECTION, "keys.rename", "pic.rename", &["F2"], "F2"),
    bound_and_listed(ORGANISING_SECTION, "keys.copy_to_folder", "pic.copy-to", &["<Ctrl><Shift>c"], "<Ctrl><Shift>c"),
    bound_and_listed(ORGANISING_SECTION, "keys.move_to_folder", "pic.move-to", &["<Ctrl><Shift>m"], "<Ctrl><Shift>m"),
    bound_and_listed(ORGANISING_SECTION, "keys.move_to_trash", "pic.trash", &["Delete"], "Delete"),
    bound_and_listed(ORGANISING_SECTION, "keys.send_to", "pic.send-to", &["<Ctrl><Shift>s"], "<Ctrl><Shift>s"),

    bound_and_listed(EDITING_SECTION, "keys.edit_select", "edit.select", &["s"], "s"),
    bound_and_listed(EDITING_SECTION, "keys.edit_text", "edit.text", &["t"], "t"),
    bound_and_listed(EDITING_SECTION, "keys.edit_hide", "edit.hide", &["h"], "h"),
    bound_and_listed(EDITING_SECTION, "keys.edit_draw", "edit.draw", &["d"], "d"),
    bound_and_listed(EDITING_SECTION, "keys.edit_arrow", "edit.arrow", &["a"], "a"),
    bound_and_listed(EDITING_SECTION, "keys.edit_shape", "edit.shape", &["b"], "b"),
    bound_and_listed(EDITING_SECTION, "keys.edit_crop", "edit.crop", &["c"], "c"),
    bound_and_listed(EDITING_SECTION, "keys.edit_put", "edit.put", &["Return", "KP_Enter"], "Return"),
    bound_and_listed(EDITING_SECTION, "keys.edit_next", "edit.next", &["space"], "space"),
    // In code (editor::input): Ctrl moves and sizes by one pixel.
    listed_only(EDITING_SECTION, "keys.edit_move", "Left Right Up Down"),
    listed_only(EDITING_SECTION, "keys.edit_size", "<Shift>Right <Shift>Down"),
    bound_and_listed(EDITING_SECTION, "keys.edit_delete", "edit.delete", &["Delete", "BackSpace"], "Delete"),
    bound_and_listed(EDITING_SECTION, "keys.undo", "edit.undo", &["<Ctrl>z"], "<Ctrl>z"),
    bound_and_listed(EDITING_SECTION, "keys.edit_redo", "edit.redo", &["<Ctrl><Shift>z", "<Ctrl>y"], "<Ctrl><Shift>z"),
    bound_and_listed(EDITING_SECTION, "keys.edit_save_copy", "edit.save-copy", &["<Ctrl>s"], "<Ctrl>s"),
    bound_and_listed(EDITING_SECTION, "keys.edit_done", "edit.done", &["<Ctrl>Return"], "<Ctrl>Return"),
    listed_only(EDITING_SECTION, "keys.edit_leave", "Escape"),

    listed_only(WINDOW_SECTION, "keys.the_menu", "F10"),
    bound_and_listed(WINDOW_SECTION, "keys.open_picture", "win.open", &["<Ctrl>o"], "<Ctrl>o"),
    bound_and_listed(WINDOW_SECTION, "keys.open_folder", "win.open-folder", &["<Ctrl><Shift>o"], "<Ctrl><Shift>o"),
    bound_and_listed(WINDOW_SECTION, "keys.full_screen", "viewer.fullscreen", &["F11", "f"], "f"),
    bound_and_listed(WINDOW_SECTION, "keys.information", "viewer.info", &["i", "<Alt>Return"], "i"),
    bound_and_listed(WINDOW_SECTION, "keys.slideshow", "win.slideshow", &["F5"], "F5"),
    // Space pauses only while a slideshow runs (viewer::connect_input).
    listed_only(WINDOW_SECTION, "keys.pause_the_slideshow", "space"),
    bound_and_listed(WINDOW_SECTION, "keys.pause_the_animation", "viewer.play-animation", &["p"], "p"),
    bound_and_listed(WINDOW_SECTION, "keys.keyboard_shortcuts", "win.shortcuts", &["question", "<Ctrl>question"], "question"),
    bound_and_listed(WINDOW_SECTION, "keys.close", "win.close", &["<Ctrl>w", "q"], "q"),
];

/// The window's keys (`win.…`) go to the application: GTK reaches window actions that way.
pub fn bind_window_keys(app: &adw::Application) {
    for entry in KEY_TABLE.iter().filter(|entry| entry.action.starts_with("win.")) {
        app.set_accels_for_action(entry.action, entry.accelerators);
    }
}

/// A controller for a page, with the keys of the actions whose names start with `action_prefix`
/// (`"viewer."`, `"pic."`). The keys work while the focus is in the page.
pub fn page_key_controller(action_prefix: &str) -> gtk::ShortcutController {
    let controller = gtk::ShortcutController::new();
    for entry in KEY_TABLE.iter().filter(|entry| entry.action.starts_with(action_prefix)) {
        for accelerator in entry.accelerators {
            if let Some(trigger) = gtk::ShortcutTrigger::parse_string(accelerator) {
                controller.add_shortcut(gtk::Shortcut::new(
                    Some(trigger),
                    Some(gtk::NamedAction::new(entry.action)),
                ));
            }
        }
    }
    controller
}

/// Which way an arrow key points.
pub fn arrow_direction(key: gtk::gdk::Key) -> Option<(f64, f64)> {
    use gtk::gdk::Key;
    Some(match key {
        Key::Left | Key::KP_Left => (-1.0, 0.0),
        Key::Right | Key::KP_Right => (1.0, 0.0),
        Key::Up | Key::KP_Up => (0.0, -1.0),
        Key::Down | Key::KP_Down => (0.0, 1.0),
        _ => return None,
    })
}

/// A controller for the keys of the pages' actions while a toast's button has the focus. The toast isn't in
/// the page, so the page's own controller (`page_key_controller`) doesn't get those keys. `focus_page` brings
/// the focus back to the page that `navigation_view` shows, and the key does there what it always does.
pub fn toast_key_controller(
    navigation_view: &adw::NavigationView,
    focus_page: impl Fn() + 'static,
) -> gtk::EventControllerKey {
    use gtk::glib::Propagation::{Proceed, Stop};
    let controller = gtk::EventControllerKey::new();
    let triggers_and_actions: Vec<(gtk::ShortcutTrigger, &str)> = KEY_TABLE
        .iter()
        .flat_map(|entry| {
            entry.accelerators.iter().filter_map(|accelerator| {
                Some((gtk::ShortcutTrigger::parse_string(accelerator)?, entry.action))
            })
        })
        .collect();
    let navigation_view = navigation_view.downgrade();
    controller.connect_key_pressed(move |controller, _, _, _| {
        let Some(navigation_view) = navigation_view.upgrade() else { return Proceed };
        let (Some(event), Some(page)) = (controller.current_event(), navigation_view.visible_page()) else {
            return Proceed;
        };
        // The focus is in the page: it has had the key already.
        if navigation_view
            .root()
            .and_then(|root| root.focus())
            .is_some_and(|focus| focus.is_ancestor(&navigation_view))
        {
            return Proceed;
        }
        // A page's actions are in two groups: `pic`, and the one named as the page's tag.
        let is_page_action = |action: &str| {
            action.split_once('.').is_some_and(|(group, _)| {
                group == "pic" || page.tag().is_some_and(|page_tag| page_tag == group)
            })
        };
        let is_pressed =
            |trigger: &gtk::ShortcutTrigger| trigger.trigger(&event, false) == gtk::gdk::KeyMatch::Exact;
        let Some((_, action)) = triggers_and_actions
            .iter()
            .find(|(trigger, action)| is_page_action(action) && is_pressed(trigger))
        else {
            return Proceed;
        };
        focus_page();
        if WidgetExt::activate_action(&page, action, None).is_ok() { Stop } else { Proceed }
    });
    controller
}

/// The shortcuts window: the table, section by section.
pub fn shortcuts_dialog() -> adw::ShortcutsDialog {
    load_keycap_font();
    let dialog = adw::ShortcutsDialog::new();
    dialog.add_css_class("apertiph-keys");
    let mut sections: Vec<&str> = vec![];
    for entry in KEY_TABLE {
        if !entry.section_text_key.is_empty() && !sections.contains(&entry.section_text_key) {
            sections.push(entry.section_text_key);
        }
    }
    for section_text_key in sections {
        let section = adw::ShortcutsSection::new(Some(&t!(section_text_key)));
        for entry in KEY_TABLE
            .iter()
            .filter(|entry| entry.section_text_key == section_text_key && !entry.action_text_key.is_empty())
        {
            section.add(adw::ShortcutsItem::new(&t!(entry.action_text_key), entry.shown_keys));
        }
        dialog.add(section);
    }
    dialog
}

/// Keycaps in a font whose ← → and ␣ are full size: a monospace UI font may draw them tiny
/// (Hurmit's are a dot). Adwaita Sans comes with libadwaita; the user's stylesheet still wins.
fn load_keycap_font() {
    thread_local!(static IS_LOADED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    let Some(display) = gtk::gdk::Display::default() else { return };
    if IS_LOADED.replace(true) {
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
    fn every_key_is_a_single_one_and_bound_once() {
        let mut bound_accelerators: Vec<(&str, &str)> = vec![];
        for entry in KEY_TABLE {
            for accelerator in entry.accelerators {
                // (Whether GTK can read them can't be tested without a display: the VM tests press them.)
                assert!(
                    !accelerator.is_empty() && !accelerator.contains(' '),
                    "“{accelerator}”: one key each"
                );
                let action_group = entry.action.split('.').next().unwrap();
                assert!(
                    !bound_accelerators.contains(&(action_group, accelerator)),
                    "{accelerator} is bound twice in {action_group}"
                );
                bound_accelerators.push((action_group, accelerator));
            }
            assert!(
                entry.action_text_key.is_empty() || !entry.shown_keys.is_empty(),
                "{}: nothing shown",
                entry.action_text_key
            );
        }
    }
}
