//! Keys held down: which presses are only repeats, and what a repeat may not do. A repeat neither presses a
//! button nor changes a picture. A press that began before a question or a menu came up does nothing in it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::canvas::Canvas;

/// The longest time between two repeats of a key held down, and between the press and the first repeat.
/// (GNOME's settings let the user choose a wait of up to 2 s before the first.)
const MAX_TIME_BETWEEN_REPEATS: Duration = Duration::from_secs(3);

/// A menu that comes up may take the keyboard from its window. The window has it back within this time;
/// if it takes longer, something else had the keyboard. (This matters only for keyboards whose events have no
/// time: see `HeldKeys::note_lost_keyboard`.)
const MAX_TIME_LOST_TO_MENU: Duration = Duration::from_millis(200);

/// The name of the event controllers that this file adds, to know them by.
const KEY_CONTROLLER_NAME: &str = "apertiph-held-keys";

/// A key that is down, as far as is known: if it is let go of in another window, that isn't heard here.
struct HeldKey {
    /// Which press it was: presses are numbered from 1, in order.
    press_number: u64,
    /// The time in the event of its press (0 if the keyboard gives none).
    press_time: u32,
    /// When its press or its last repeat came. None if it may have been let go of since, in another window.
    last_heard_at: Option<Instant>,
    /// It was pressed with the focus on the viewer's picture.
    is_on_picture: bool,
}

/// What is known of a press of a key, or of a repeat of it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct KeyPress {
    /// Which press it is; a repeat has the number of its press.
    press_number: u64,
    is_repeat: bool,
    is_on_picture: bool,
}

/// The number of the latest press, and the time of the latest event of any key. Kept from when a menu or a
/// dialog comes up, to tell presses from before that.
#[derive(Clone, Copy, Default)]
struct LatestKeyEvent {
    press_number: u64,
    event_time: u32,
}

#[derive(Default)]
struct HeldKeys {
    /// By the keys' codes.
    by_key_code: HashMap<u32, HeldKey>,
    latest_event: LatestKeyEvent,
    /// Whether the code that runs now was started by a repeat of a key held down.
    is_from_key_repeat: bool,
}

thread_local!(static HELD_KEYS: RefCell<HeldKeys> = RefCell::default());

impl HeldKeys {
    /// Notes that a key was pressed, or that it repeats, and says which. It is a repeat if the key is down
    /// and was heard a moment ago, whatever time the event has.
    ///
    /// It is a repeat for certain if the key is down and the event has the time of the latest event of any
    /// key: GTK on Wayland gives that time to the repeats it makes itself, also if the latest event was a
    /// release (`seat->keyboard_time`). Elsewhere repeats have times of their own.
    fn note_press(&mut self, key_code: u32, event_time: u32, now: Instant, is_on_picture: bool) -> KeyPress {
        let has_time_of_latest_event = event_time != 0 && event_time == self.latest_event.event_time;
        self.latest_event.event_time = event_time;
        if let Some(held_key) = self.by_key_code.get_mut(&key_code) {
            let is_recent = held_key
                .last_heard_at
                .is_some_and(|last_heard_at| now.duration_since(last_heard_at) < MAX_TIME_BETWEEN_REPEATS);
            if has_time_of_latest_event || is_recent {
                held_key.last_heard_at = Some(now);
                return KeyPress {
                    press_number: held_key.press_number,
                    is_repeat: true,
                    is_on_picture: held_key.is_on_picture,
                };
            }
        }
        self.latest_event.press_number += 1;
        let press_number = self.latest_event.press_number;
        self.by_key_code.insert(
            key_code,
            HeldKey { press_number, press_time: event_time, last_heard_at: Some(now), is_on_picture },
        );
        KeyPress { press_number, is_repeat: false, is_on_picture }
    }

    fn note_release(&mut self, key_code: u32, event_time: u32) {
        self.latest_event.event_time = event_time;
        self.by_key_code.remove(&key_code);
    }

    /// Another window or a menu had the keyboard for a while, so keys may have been let go of unheard. From
    /// here on, a press of such a key counts as a repeat only if its time shows for certain that it is one.
    /// Events without times can't show that, so for those a short absence (a menu that came up) changes
    /// nothing.
    fn note_lost_keyboard(&mut self, was_long: bool) {
        for held_key in self.by_key_code.values_mut().filter(|held_key| was_long || held_key.press_time != 0)
        {
            held_key.last_heard_at = None;
        }
    }
}

/// Whether the code that runs now was started by a repeat of a key held down.
pub fn is_from_key_repeat() -> bool {
    HELD_KEYS.with_borrow(|held_keys| held_keys.is_from_key_repeat)
}

/// Blocks the repeats that would do more than the user asked for: those of Delete, and of the keys that press
/// a button (the default answer in a question, or whatever has the focus once the question closes). Menus
/// and dialogs in `window` get their keys without the window seeing them, so each has a controller of its own.
pub fn block_unwanted_repeats(window: &adw::ApplicationWindow) {
    watch_keys(window, None);
    window.connect_visible_dialog_notify(|window| {
        if let Some(dialog) = window.visible_dialog() {
            watch_keys_in_popup(dialog.upcast_ref());
        }
    });
    window.connect_focus_widget_notify(|window| {
        let mut next_widget = GtkWindowExt::focus(window);
        while let Some(widget) = next_widget {
            if widget.is::<gtk::Popover>() || widget.is::<adw::Dialog>() {
                watch_keys_in_popup(&widget);
            }
            next_widget = widget.parent();
        }
    });
    let inactive_since = Cell::new(Instant::now());
    window.connect_is_active_notify(move |window| {
        if !window.is_active() {
            inactive_since.set(Instant::now());
        } else {
            let was_long = inactive_since.get().elapsed() > MAX_TIME_LOST_TO_MENU;
            HELD_KEYS.with_borrow_mut(|held_keys| held_keys.note_lost_keyboard(was_long));
        }
    });
}

/// Watches the keys of a menu or a dialog that has come up, if it isn't watched already. A press from before
/// it came up does nothing in it. (No event is counted twice: GTK gives it only to the menu or the dialog that
/// has the focus, not also to what that one is in.)
fn watch_keys_in_popup(widget: &gtk::Widget) {
    let controllers = widget.observe_controllers();
    let is_key_controller = |object: glib::Object| {
        object
            .downcast::<gtk::EventController>()
            .is_ok_and(|controller| controller.name().as_deref() == Some(KEY_CONTROLLER_NAME))
    };
    if controllers.iter::<glib::Object>().flatten().any(is_key_controller) {
        return;
    }
    let latest_event = || HELD_KEYS.with_borrow(|held_keys| held_keys.latest_event);
    let latest_event_when_shown = Rc::new(Cell::new(latest_event()));
    watch_keys(widget, Some(latest_event_when_shown.clone()));
    // (Some menus come up time and again.)
    widget.connect_map(move |_| latest_event_when_shown.set(latest_event()));
}

/// Watches the keys of `widget` before anything in it gets them. `latest_event_when_shown`: the latest key
/// event when `widget` came up; None for the window itself.
fn watch_keys(widget: &impl IsA<gtk::Widget>, latest_event_when_shown: Option<Rc<Cell<LatestKeyEvent>>>) {
    let controller = gtk::EventControllerLegacy::new();
    controller.set_name(Some(KEY_CONTROLLER_NAME));
    controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    controller.connect_event(move |controller, event| {
        let Some(key_event) = event.downcast_ref::<gdk::KeyEvent>() else {
            return glib::Propagation::Proceed;
        };
        if event.event_type() == gdk::EventType::KeyRelease {
            HELD_KEYS.with_borrow_mut(|held_keys| held_keys.note_release(key_event.keycode(), event.time()));
            return glib::Propagation::Proceed;
        }
        let focus = controller.widget().and_then(|widget| widget.root()).and_then(|root| root.focus());
        let is_focus_on_picture = focus.as_ref().is_some_and(|widget| widget.is::<Canvas>());
        let is_typing = focus.is_some_and(|widget| widget.is::<gtk::Text>() || widget.is::<gtk::TextView>());
        HELD_KEYS.with_borrow_mut(|held_keys| {
            let press =
                held_keys.note_press(key_event.keycode(), event.time(), Instant::now(), is_focus_on_picture);
            let is_from_before_shown = latest_event_when_shown.as_ref().is_some_and(|latest_event| {
                was_pressed_before_shown(press, event.time(), latest_event.get())
            });
            // Space goes on through the pictures, as Page Down does.
            let is_stepping_through_pictures =
                key_event.keyval() == gdk::Key::space && press.is_on_picture && is_focus_on_picture;
            let is_unwanted_repeat = press.is_repeat
                && acts_once_per_press(key_event.keyval())
                && !is_typing
                && !is_stepping_through_pictures;
            if is_from_before_shown || is_unwanted_repeat {
                return glib::Propagation::Stop;
            }
            if press.is_repeat {
                held_keys.is_from_key_repeat = true;
                // Set back as soon as GTK is done with this event, before the next one.
                glib::idle_add_local_full(glib::Priority::HIGH, || {
                    HELD_KEYS.with_borrow_mut(|held_keys| held_keys.is_from_key_repeat = false);
                    glib::ControlFlow::Break
                });
            }
            glib::Propagation::Proceed
        })
    });
    widget.add_controller(controller);
}

/// Whether a press began before a menu or a dialog came up. Its number tells. Its time (`event_time`) tells
/// too, if a repeat was taken for a new press: GTK's repeats on Wayland have the time of the latest event of
/// any key, so as long as no other event has come, that is the time kept when the menu came up. (That a time
/// is earlier says nothing: an on-screen keyboard may have a clock of its own.)
fn was_pressed_before_shown(
    press: KeyPress,
    event_time: u32,
    latest_event_when_shown: LatestKeyEvent,
) -> bool {
    press.press_number <= latest_event_when_shown.press_number
        || event_time != 0 && event_time == latest_event_when_shown.event_time
}

/// Whether a key does what it does only once, however long it is held.
fn acts_once_per_press(key: gdk::Key) -> bool {
    use gdk::Key;
    matches!(
        key,
        Key::Delete
            | Key::KP_Delete
            | Key::Return
            | Key::KP_Enter
            | Key::ISO_Enter
            | Key::space
            | Key::KP_Space
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_that_is_down_repeats_whatever_its_time() {
        let mut held_keys = HeldKeys::default();
        let start = Instant::now();
        let after_ms = |ms: u64| start + Duration::from_millis(ms);
        let first_press = held_keys.note_press(119, 1000, after_ms(0), false);
        assert!(!first_press.is_repeat);
        // At the time of the press, and at times of their own.
        for (event_time, ms) in [(1000, 600), (1000, 640), (1640, 680), (1680, 720)] {
            assert_eq!(
                held_keys.note_press(119, event_time, after_ms(ms), false),
                KeyPress { is_repeat: true, ..first_press }
            );
        }
        let other_press = held_keys.note_press(36, 1700, after_ms(700), false);
        assert!(!other_press.is_repeat && other_press.press_number > first_press.press_number);
        held_keys.note_release(119, 1750);
        assert!(!held_keys.note_press(119, 1800, after_ms(800), false).is_repeat);
    }

    /// GTK on Wayland: the repeats of the key held have the time of the latest event of any key.
    #[test]
    fn a_repeat_is_known_by_the_time_of_the_latest_event() {
        let mut held_keys = HeldKeys::default();
        let start = Instant::now();
        let after_ms = |ms: u64| start + Duration::from_millis(ms);
        held_keys.note_press(38, 1000, after_ms(0), false);
        let enter_press = held_keys.note_press(36, 1050, after_ms(50), false);
        assert_eq!(
            held_keys.note_press(36, 1050, after_ms(650), false),
            KeyPress { is_repeat: true, ..enter_press }
        );
        held_keys.note_release(38, 1700);
        // Apertiph was busy for longer than `MAX_TIME_BETWEEN_REPEATS`.
        assert_eq!(
            held_keys.note_press(36, 1700, after_ms(6000), false),
            KeyPress { is_repeat: true, ..enter_press }
        );
        // The same after another window had the keyboard, but not a press at another time.
        held_keys.note_lost_keyboard(true);
        assert!(held_keys.note_press(36, 1700, after_ms(6100), false).is_repeat);
        held_keys.note_lost_keyboard(true);
        assert!(!held_keys.note_press(36, 1050, after_ms(6200), false).is_repeat);
    }

    /// Events without a time: if a menu comes up while its key is still held, the key's next event is still a
    /// repeat. (For events with a time: `no_order_of_keys_makes_one_stop_working`.)
    #[test]
    fn a_key_without_a_time_is_known_after_a_moment_away() {
        let start = Instant::now();
        for was_long in [true, false] {
            let mut held_keys = HeldKeys::default();
            held_keys.note_press(36, 0, start, false);
            held_keys.note_lost_keyboard(was_long);
            let press = held_keys.note_press(36, 0, start + Duration::from_millis(600), false);
            assert_eq!(press.is_repeat, !was_long);
        }
    }

    #[test]
    fn a_press_from_before_a_question_is_told_from_one_in_it() {
        let mut held_keys = HeldKeys::default();
        let start = Instant::now();
        let press_before = held_keys.note_press(36, 1000, start, false);
        let latest_event_when_shown = held_keys.latest_event;
        assert!(was_pressed_before_shown(press_before, 1000, latest_event_when_shown));
        let repeated_press = held_keys.note_press(36, 1600, start, false);
        assert!(was_pressed_before_shown(repeated_press, 1600, latest_event_when_shown), "by its number");
        // A repeat that is taken for a new press: its time tells that it is from before.
        held_keys.by_key_code.clear();
        let misread_repeat = held_keys.note_press(36, 1000, start, false);
        assert!(
            !misread_repeat.is_repeat
                && was_pressed_before_shown(misread_repeat, 1000, latest_event_when_shown)
        );
        held_keys.note_release(36, 1900);
        let new_press = held_keys.note_press(36, 2000, start, false);
        assert!(!was_pressed_before_shown(new_press, 2000, latest_event_when_shown));
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum TestEvent {
        Press(u32),
        Release(u32),
        Wait,
        LostKeyboard { was_long: bool },
    }

    /// Two keys, in every order: a press right after the key's release is a new one, and so is one after
    /// another window had the keyboard for long; a press of a key heard a moment ago is a repeat.
    #[test]
    fn no_order_of_keys_makes_one_stop_working() {
        use TestEvent::*;
        let lost_keyboard_events = [true, false].map(|was_long| LostKeyboard { was_long });
        let events =
            [&[Press(1), Press(2), Release(1), Release(2), Wait][..], &lost_keyboard_events].concat();
        let run_events = |sequence: &[TestEvent]| {
            let mut held_keys = HeldKeys::default();
            // (Each event has a time of its own, as with X11.)
            let (mut now, mut event_time) = (Instant::now(), 1000);
            let mut last_events: [Option<TestEvent>; 2] = [None; 2];
            for event in sequence {
                event_time += 1;
                match *event {
                    Press(key) => {
                        let press = held_keys.note_press(key, event_time, now, false);
                        let is_repeat = last_events[key as usize - 1] == Some(Press(key));
                        assert_eq!(press.is_repeat, is_repeat, "{sequence:?}");
                    }
                    Release(key) => held_keys.note_release(key, event_time),
                    Wait => now += MAX_TIME_BETWEEN_REPEATS,
                    LostKeyboard { was_long } => held_keys.note_lost_keyboard(was_long),
                }
                match *event {
                    Press(key) | Release(key) => last_events[key as usize - 1] = Some(*event),
                    _ => last_events = [Some(*event); 2],
                }
            }
            [1, 2].map(|key| {
                let held_key = held_keys.by_key_code.get(&key);
                let is_recent =
                    |last_heard_at: Instant| now.duration_since(last_heard_at) < MAX_TIME_BETWEEN_REPEATS;
                (
                    held_key.map(|held_key| held_key.last_heard_at.map(is_recent)),
                    last_events[key as usize - 1] == Some(Press(key)),
                )
            })
        };
        let reached_states = crate::testutil::explore_states(&events, run_events);
        eprintln!("{} states", reached_states.len());
    }
}
