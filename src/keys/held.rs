//! Keys held down: which presses are only repeats, and what those may not do. A repeat neither
//! presses a button nor changes a picture, and a question or a menu isn't answered by a press that
//! began before it came up.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::canvas::Canvas;

/// The repeats of a key held down come closer to each other than this, and the first to the press.
/// (The longest wait that GNOME's settings let one choose is 2 s.)
const MOST_BETWEEN_REPEATS: Duration = Duration::from_secs(3);

/// A menu that comes up may take the keyboard from its window, which has it back within this. (It
/// matters only for keyboards whose events have no time: see `HeldKeys::lost_the_keyboard`.)
const MENU_TAKES: Duration = Duration::from_millis(200);

/// The name of the controllers that hear the keys.
const HEARS_KEYS: &str = "snaps-held-keys";

/// A key that is down, as far as is known: its release may go unheard.
struct Down {
    /// The number of its press.
    number: u64,
    /// The time its press had.
    time: u32,
    /// When it was last heard. None: it may have been let go of since (in another window).
    heard_at: Option<Instant>,
    /// It was pressed with the focus on the viewer's picture.
    is_on_picture: bool,
}

/// What is known of a press of a key, or of a repeat of it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Press {
    /// Counts the presses; a repeat has its press's.
    number: u64,
    is_repeat: bool,
    is_on_picture: bool,
}

/// Where the keys had come to when something came up: the number of the latest press, and the time of
/// the latest event of any key.
#[derive(Clone, Copy, Default)]
struct Moment {
    number: u64,
    time: u32,
}

#[derive(Default)]
struct HeldKeys {
    /// By the keys' codes.
    down: HashMap<u32, Down>,
    latest: Moment,
    /// What runs now was asked for by a repeat.
    is_repeating: bool,
}

thread_local!(static HELD: RefCell<HeldKeys> = RefCell::default());

impl HeldKeys {
    /// A key is pressed, or repeats. One that is down already repeats, whatever the event's time.
    ///
    /// The time only tells for sure: on Wayland GTK gives its own repeats the time of the latest event
    /// of any key, be it a release (`seat->keyboard_time`). Elsewhere they have times of their own.
    fn pressed(&mut self, code: u32, time: u32, now: Instant, is_on_picture: bool) -> Press {
        let is_made_by_gtk = time != 0 && time == self.latest.time;
        self.latest.time = time;
        if let Some(down) = self.down.get_mut(&code) {
            let is_recent = down.heard_at.is_some_and(|at| now.duration_since(at) < MOST_BETWEEN_REPEATS);
            if is_made_by_gtk || is_recent {
                down.heard_at = Some(now);
                return Press { number: down.number, is_repeat: true, is_on_picture: down.is_on_picture };
            }
        }
        self.latest.number += 1;
        let number = self.latest.number;
        self.down.insert(code, Down { number, time, heard_at: Some(now), is_on_picture });
        Press { number, is_repeat: false, is_on_picture }
    }

    fn released(&mut self, code: u32, time: u32) {
        self.latest.time = time;
        self.down.remove(&code);
    }

    /// Another had the keyboard for a while, and the releases then went unheard: only what is surely a
    /// repeat is one from here on. Without times nothing is sure, so then a menu that takes the
    /// keyboard for a moment doesn't count.
    fn lost_the_keyboard(&mut self, was_long: bool) {
        for down in self.down.values_mut().filter(|down| was_long || down.time != 0) {
            down.heard_at = None;
        }
    }
}

/// Whether what runs now was asked for by the repeat of a key held down.
pub fn is_repeating() -> bool {
    HELD.with_borrow(|held| held.is_repeating)
}

/// Stops the repeats that would do more than was asked: of Delete, and of what presses a button (the
/// default answer in a question, and whatever has the focus once it closes). The menus and dialogs in
/// `window` have their keys to themselves, so they are listened to each on its own.
pub fn stop_repeats(window: &adw::ApplicationWindow) {
    hear_keys(window, None);
    window.connect_visible_dialog_notify(|w| {
        if let Some(dialog) = w.visible_dialog() {
            hear_keys_in_new(dialog.upcast_ref());
        }
    });
    window.connect_focus_widget_notify(|w| {
        let mut widget = GtkWindowExt::focus(w);
        while let Some(w) = widget {
            if w.is::<gtk::Popover>() || w.is::<adw::Dialog>() {
                hear_keys_in_new(&w);
            }
            widget = w.parent();
        }
    });
    let left_at = Cell::new(Instant::now());
    window.connect_is_active_notify(move |w| {
        if !w.is_active() {
            left_at.set(Instant::now());
        } else {
            let was_long = left_at.get().elapsed() > MENU_TAKES;
            HELD.with_borrow_mut(|held| held.lost_the_keyboard(was_long));
        }
    });
}

/// Hears the keys of a menu or a dialog that has come up, if that isn't done yet. No press from before
/// it came up does anything in it. (Each event is heard by one only: GTK gives it to the menu or the
/// dialog that has the focus, not also to what that is in.)
fn hear_keys_in_new(widget: &gtk::Widget) {
    let controllers = widget.observe_controllers();
    let is_ours = |c: glib::Object| {
        c.downcast::<gtk::EventController>().is_ok_and(|c| c.name().as_deref() == Some(HEARS_KEYS))
    };
    if controllers.iter::<glib::Object>().flatten().any(is_ours) {
        return;
    }
    let latest = || HELD.with_borrow(|held| held.latest);
    let came_up = Rc::new(Cell::new(latest()));
    hear_keys(widget, Some(came_up.clone()));
    // (Some menus come up time and again.)
    widget.connect_map(move |_| came_up.set(latest()));
}

/// Hears the keys of `widget` before anything in it does. `came_up`: the latest press
/// when it came up.
fn hear_keys(widget: &impl IsA<gtk::Widget>, came_up: Option<Rc<Cell<Moment>>>) {
    let c = gtk::EventControllerLegacy::new();
    c.set_name(Some(HEARS_KEYS));
    c.set_propagation_phase(gtk::PropagationPhase::Capture);
    c.connect_event(move |c, event| {
        let Some(key) = event.downcast_ref::<gdk::KeyEvent>() else { return glib::Propagation::Proceed };
        if event.event_type() == gdk::EventType::KeyRelease {
            HELD.with_borrow_mut(|held| held.released(key.keycode(), event.time()));
            return glib::Propagation::Proceed;
        }
        let focus = c.widget().and_then(|w| w.root()).and_then(|r| r.focus());
        let is_on_picture = focus.as_ref().is_some_and(|f| f.is::<Canvas>());
        let is_typing = focus.is_some_and(|f| f.is::<gtk::Text>() || f.is::<gtk::TextView>());
        HELD.with_borrow_mut(|held| {
            let press = held.pressed(key.keycode(), event.time(), Instant::now(), is_on_picture);
            let is_from_before =
                came_up.as_ref().is_some_and(|m| is_from_before(press, event.time(), m.get()));
            // Space goes on through the pictures, as Page Down does.
            let is_stepping = key.keyval() == gdk::Key::space && press.is_on_picture && is_on_picture;
            let is_too_much = press.is_repeat && is_once(key.keyval()) && !is_typing && !is_stepping;
            if is_from_before || is_too_much {
                return glib::Propagation::Stop;
            }
            if press.is_repeat {
                held.is_repeating = true;
                // Until GTK is done with this event: before the next, and whatever else happens.
                glib::idle_add_local_full(glib::Priority::HIGH, || {
                    HELD.with_borrow_mut(|held| held.is_repeating = false);
                    glib::ControlFlow::Break
                });
            }
            glib::Propagation::Proceed
        })
    });
    widget.add_controller(c);
}

/// Whether a press (its event at `time`) began before something came up: by its number, or by its
/// time, should a repeat have been taken for a new press. On Wayland GTK's repeats have the time of
/// the latest event of any key, so with none since, that is the time from when it came up. (An earlier
/// time says nothing: a keyboard on the screen may have a clock of its own.)
fn is_from_before(press: Press, time: u32, came_up: Moment) -> bool {
    press.number <= came_up.number || time != 0 && time == came_up.time
}

/// The keys that do something once, however long they are held.
fn is_once(key: gdk::Key) -> bool {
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
        let mut held = HeldKeys::default();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let first = held.pressed(119, 1000, at(0), false);
        assert!(!first.is_repeat);
        // At the time of the press, and at times of their own.
        for (time, ms) in [(1000, 600), (1000, 640), (1640, 680), (1680, 720)] {
            assert_eq!(held.pressed(119, time, at(ms), false), Press { is_repeat: true, ..first });
        }
        let other = held.pressed(36, 1700, at(700), false);
        assert!(!other.is_repeat && other.number > first.number);
        held.released(119, 1750);
        assert!(!held.pressed(119, 1800, at(800), false).is_repeat);
    }

    /// GTK on Wayland: the repeats of the key held have the time of the latest event of any key.
    #[test]
    fn a_repeat_is_known_by_the_time_of_the_latest_event() {
        let mut held = HeldKeys::default();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        held.pressed(38, 1000, at(0), false);
        let enter = held.pressed(36, 1050, at(50), false);
        assert_eq!(held.pressed(36, 1050, at(650), false), Press { is_repeat: true, ..enter });
        held.released(38, 1700);
        // Snaps was busy for longer than repeats take.
        assert_eq!(held.pressed(36, 1700, at(6000), false), Press { is_repeat: true, ..enter });
        // The same after another window had the keyboard, but not a press at another time.
        held.lost_the_keyboard(true);
        assert!(held.pressed(36, 1700, at(6100), false).is_repeat);
        held.lost_the_keyboard(true);
        assert!(!held.pressed(36, 1050, at(6200), false).is_repeat);
    }

    #[test]
    fn a_key_whose_release_went_unheard_isnt_dead() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        // Nothing more came of it for longer than repeats take.
        let mut held = HeldKeys::default();
        held.pressed(119, 1000, at(0), false);
        assert!(!held.pressed(119, 6000, at(5000), false).is_repeat);
        // Another window had the keyboard, also for a moment only.
        for was_long in [true, false] {
            let mut held = HeldKeys::default();
            held.pressed(27, 1000, at(0), false);
            held.lost_the_keyboard(was_long);
            assert!(!held.pressed(27, 1600, at(600), false).is_repeat, "{was_long}");
        }
        // Events without a time: a menu that comes up, with its key still held, makes no new press.
        for was_long in [true, false] {
            let mut held = HeldKeys::default();
            held.pressed(36, 0, at(0), false);
            held.lost_the_keyboard(was_long);
            assert_eq!(held.pressed(36, 0, at(600), false).is_repeat, !was_long);
        }
    }

    #[test]
    fn a_press_from_before_a_question_is_told_from_one_in_it() {
        let mut held = HeldKeys::default();
        let start = Instant::now();
        let before = held.pressed(36, 1000, start, false);
        let came_up = held.latest;
        assert!(is_from_before(before, 1000, came_up));
        let repeat = held.pressed(36, 1600, start, false);
        assert!(is_from_before(repeat, 1600, came_up), "by its number");
        // Taken for a new press: its time tells.
        held.down.clear();
        let taken_for_new = held.pressed(36, 1000, start, false);
        assert!(!taken_for_new.is_repeat && is_from_before(taken_for_new, 1000, came_up));
        held.released(36, 1900);
        let new = held.pressed(36, 2000, start, false);
        assert!(!is_from_before(new, 2000, came_up));
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Event {
        Press(u32),
        Release(u32),
        Wait,
        Lost { was_long: bool },
    }

    /// Two keys, in every order: a press right after the key's release is a new one, and so is one after
    /// another window had the keyboard for long; a press of a key heard a moment ago is a repeat.
    #[test]
    fn no_order_of_keys_makes_a_dead_one() {
        use Event::*;
        let lost = [true, false].map(|was_long| Lost { was_long });
        let events = [&[Press(1), Press(2), Release(1), Release(2), Wait][..], &lost].concat();
        let run = |way: &[Event]| {
            let mut held = HeldKeys::default();
            // (Each event has a time of its own, as with X11.)
            let (mut now, mut time) = (Instant::now(), 1000);
            let mut last: [Option<Event>; 2] = [None; 2];
            for event in way {
                time += 1;
                match *event {
                    Press(key) => {
                        let press = held.pressed(key, time, now, false);
                        let is_repeat = last[key as usize - 1] == Some(Press(key));
                        assert_eq!(press.is_repeat, is_repeat, "{way:?}");
                    }
                    Release(key) => held.released(key, time),
                    Wait => now += MOST_BETWEEN_REPEATS,
                    Lost { was_long } => held.lost_the_keyboard(was_long),
                }
                match *event {
                    Press(key) | Release(key) => last[key as usize - 1] = Some(*event),
                    _ => last = [Some(*event); 2],
                }
            }
            [1, 2].map(|key| {
                let down = held.down.get(&key);
                let is_recent = |at: Instant| now.duration_since(at) < MOST_BETWEEN_REPEATS;
                (down.map(|d| d.heard_at.map(is_recent)), last[key as usize - 1] == Some(Press(key)))
            })
        };
        let ways = crate::testutil::explore(&events, run);
        eprintln!("{} states", ways.len());
    }
}
