//! Real keys, as a compositor sends them, in Apertiph's own window: what a held one repeats, and what the
//! menus and questions do with it. Needs a Wayland session of its own: tests/grid.sh gives it one, if
//! cage is installed, and tests/keyboard.py presses the keys. (GTK's other backends send the repeats otherwise.)

use super::*;
use crate::testutil::{TempDir, find, in_a_window};
use crate::window::Window;

const A_MOMENT: Duration = Duration::from_millis(700);

/// Apertiph with twenty pictures, and somebody at the keyboard.
pub struct AtTheKeys {
    pub window: Rc<Window>,
    pub paths: Vec<PathBuf>,
}

/// A keyboard that is there all the time: it comes and goes with each press else, and with it the
/// window's focus.
struct Keyboard(gio::Subprocess);

impl Keyboard {
    fn new() -> Keyboard {
        // (It would keep the test's output open, if that fails.)
        let silent = gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE;
        Keyboard(keyboard("-s 170000", silent))
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        self.0.force_exit();
    }
}

/// tests/keyboard.py, pressing what `args` say.
fn keyboard(args: &str, flags: gio::SubprocessFlags) -> gio::Subprocess {
    let script = std::env::var("APERTIPH_TEST_KEYS").unwrap();
    let args: Vec<&std::ffi::OsStr> =
        [script.as_str()].into_iter().chain(args.split_whitespace()).map(AsRef::as_ref).collect();
    gio::Subprocess::newv(&args, flags).unwrap()
}

/// Runs `test` with the pictures of a new folder; without a keyboard for it, not at all.
pub fn at_the_keys(test: impl AsyncFnOnce(AtTheKeys) + 'static) {
    if std::env::var_os("APERTIPH_TEST_KEYS").is_none() {
        eprintln!("no keyboard for tests (tests/grid.sh has one, with cage): skipped");
        return;
    }
    let folder = TempDir::new("keys");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let paths: Vec<PathBuf> = (0..20).map(|i| path.join(format!("p{i:02}.png"))).collect();
        for p in &paths {
            image::RgbImage::new(30, 20).save(p).unwrap();
        }
        let conn = library::open(&apertiph_core::library::default_path()).unwrap();
        library::add_root(&conn, &path).unwrap();
        crate::keys::bind_window_keys(app);
        let window = Window::new(app);
        window.library.set_sort(library::Sort { by: library::SortBy::Name, reverse: false });
        window.present();
        let _keyboard = Keyboard::new();
        for _ in 0..100 {
            glib::timeout_future(Duration::from_millis(100)).await;
            if window.library.pictures_in_sight().contains(&paths[5]) && window.window.is_active() {
                break;
            }
        }
        assert!(window.library.pictures_in_sight().contains(&paths[5]), "the pictures are on screen");
        assert!(window.window.is_active(), "the window has the keyboard");
        glib::timeout_future(A_MOMENT).await;
        let keys = AtTheKeys { window, paths };
        let window = keys.window.window.clone();
        test(keys).await;
        window.destroy();
    });
}

impl AtTheKeys {
    fn view(&self) -> &Rc<LibraryView> {
        &self.window.library
    }

    /// Presses what `args` say, and waits for what comes of it.
    pub async fn keys(&self, args: &str) {
        keyboard(args, gio::SubprocessFlags::NONE).wait_check_future().await.unwrap();
        glib::timeout_future(A_MOMENT).await;
    }

    pub async fn press(&self, key: &str) {
        self.keys(&format!("-k {key}")).await;
    }

    pub async fn hold(&self, key: &str) {
        self.keys(&format!("-P {key} -s 1800 -p {key}")).await;
    }

    pub async fn choose(&self, i: usize) {
        let place = self.view().place_in_grid(&self.paths[i]).unwrap();
        self.view().grid.grab_focus();
        self.view().grid.scroll_to(place, gtk::ListScrollFlags::FOCUS | gtk::ListScrollFlags::SELECT, None);
        glib::timeout_future(A_MOMENT).await;
    }

    pub fn question(&self) -> Option<adw::AlertDialog> {
        self.window.window.visible_dialog().and_downcast()
    }

    fn open_menu(&self) -> Option<gtk::Widget> {
        let is_menu = |w: &gtk::Widget| w.is::<gtk::PopoverMenu>() && w.is_mapped();
        find(self.window.window.upcast_ref(), &is_menu)
    }

    pub fn focus(&self) -> Option<gtk::Widget> {
        gtk::prelude::GtkWindowExt::focus(&self.window.window)
    }

    /// Presses Down in a menu until the focus is on what says `label`.
    async fn go_down_to(&self, label: &str) {
        let says_it = |w: &gtk::Widget| w.downcast_ref::<gtk::Label>().is_some_and(|l| l.label() == label);
        for _ in 0..25 {
            if self
                .focus()
                .is_some_and(|f| f.is_focus() && !f.is::<gtk::Popover>() && find(&f, &says_it).is_some())
            {
                return;
            }
            self.keys("-k Down").await;
        }
        panic!("no “{label}” in the menu");
    }

    /// The numbers of the pictures whose files are gone.
    fn gone(&self) -> Vec<usize> {
        (0..self.paths.len()).filter(|&i| !self.paths[i].exists()).collect()
    }

    /// The pictures that were rotated: as high as they were wide.
    fn rotated(&self) -> Vec<usize> {
        let is_high = |p: &PathBuf| image::image_dimensions(p).is_ok_and(|(w, h)| w < h);
        (0..self.paths.len()).filter(|&i| is_high(&self.paths[i])).collect()
    }
}

/// A question is answered by a key pressed in it, once: not by one held since before.
#[test]
fn keys_held_down_answer_no_question() {
    at_the_keys(async |k| {
        // Delete held asks once. Return held then answers, and does nothing after that.
        k.choose(1).await;
        k.hold("Delete").await;
        assert!(k.question().is_some() && k.gone().is_empty());
        k.hold("Return").await;
        assert!(k.question().is_none() && !k.window.viewer.showing());
        assert_eq!(k.gone(), [1]);
        assert_eq!(k.view().selected_paths(), [k.paths[2].clone()]);

        // From the ☰ menu, with Return held: the question stays unanswered.
        k.view().menu_button.grab_focus();
        k.press("Return").await;
        assert!(k.open_menu().is_some());
        k.go_down_to(&tn!("menu.trash", 1)).await;
        k.hold("Return").await;
        assert!(k.question().is_some(), "the question is still there");
        assert_eq!((k.gone(), k.rotated()), (vec![1], vec![]));
        k.press("Return").await;
        assert!(k.question().is_none());
        assert_eq!((k.gone(), k.rotated()), (vec![1, 2], vec![]));
    });
}

/// After a menu is closed, or a key let go of where nobody heard it, the keys work as before.
#[test]
fn keys_let_go_of_unheard_work_again() {
    at_the_keys(async |k| {
        for key in ["Return", "space"] {
            k.view().menu_button.grab_focus();
            for _ in 0..3 {
                k.press(key).await;
                assert!(k.open_menu().is_some(), "{key} opens the menu");
                k.press("Escape").await;
                assert!(k.open_menu().is_none());
            }
            // Held, it opens the menu and does nothing in it.
            k.hold(key).await;
            assert!(k.open_menu().is_some() && k.rotated().is_empty());
            k.press("Escape").await;
        }
        k.hold("F10").await;
        assert!(k.open_menu().is_some(), "it doesn't open and close");
        k.press("Escape").await;

        // Pressed here, and let go of in another window.
        k.choose(4).await;
        let other = gtk::Window::new();
        let o = other.clone();
        glib::timeout_add_local_once(Duration::from_millis(300), move || o.present());
        k.keys("-P Delete -s 1200 -p Delete").await;
        assert!(!k.window.window.is_active(), "the other window has the keys");
        other.destroy();
        k.question().expect("the question of that press").force_close();
        // (Before it is too long ago to be a repeat.)
        glib::timeout_future(Duration::from_millis(300)).await;
        k.press("Delete").await;
        assert!(k.question().is_some());
        k.press("Return").await;
        assert_eq!(k.gone(), [4]);
    });
}

/// What changes a picture is done once, however long its key is held; what only shows goes on.
#[test]
fn keys_held_down_change_pictures_once() {
    at_the_keys(async |k| {
        let (view, paths) = (k.view().clone(), k.paths.clone());
        let marks = move |i: usize| library::marks(&view.conn, &paths[i]).unwrap().unwrap();
        let changes: Rc<RefCell<Vec<String>>> = Rc::default();
        let c = changes.clone();
        k.window.organiser.connect_changed(move |change| {
            c.borrow_mut().push(match change {
                Change::Marks => "marks".into(),
                Change::Turned { by, .. } => format!("turned {by}"),
                _ => "other".into(),
            });
        });
        // In the grid.
        k.choose(3).await;
        k.keys("-P ctrl -P d -s 1800 -p d -p ctrl").await;
        assert_eq!(changes.take(), ["marks"]);
        assert!(marks(3).favourite);
        k.keys("-P ctrl -k 4 -p ctrl").await;
        k.hold("r").await;
        assert_eq!(k.rotated(), [3]);
        assert_eq!(changes.take(), ["marks", "turned 1"]);
        k.keys("-P ctrl -P z -s 1800 -p z -p ctrl").await;
        assert_eq!((k.rotated(), marks(3).rating), (vec![], 4), "one step back");

        // In the viewer: Space and Page Down go on, a rotation is one.
        k.press("Return").await;
        assert_eq!(k.window.viewer.current().as_ref(), Some(&k.paths[3]));
        changes.take();
        // (Four turns are none: twice, for not as long.)
        for ms in [1000, 1500] {
            k.keys(&format!("-P r -s {ms} -p r")).await;
            glib::timeout_future(A_MOMENT).await;
            assert_eq!(changes.take(), ["turned 1"]);
        }
        let shown = || k.window.viewer.current().and_then(|c| k.paths.iter().position(|p| *p == c)).unwrap();
        k.keys("-P space -s 1000 -p space").await;
        assert!(shown() > 5, "Space held goes on: {}", shown());
        let before = shown();
        k.keys("-P Page_Up -s 800 -p Page_Up").await;
        assert!(shown() < before - 2, "Page Up held goes on: {}", shown());

        // In a slideshow Space pauses.
        k.press("F5").await;
        assert!(k.window.viewer.slideshow_running());
        let is_pause = |w: &gtk::Widget| {
            w.downcast_ref::<gtk::Button>().and_then(|b| b.icon_name()).as_deref()
                == Some("media-playback-pause-symbolic")
        };
        let pause = find(k.window.window.upcast_ref(), &is_pause).and_downcast::<gtk::Button>().unwrap();
        let icons = Rc::new(Cell::new(0));
        let i = icons.clone();
        pause.connect_icon_name_notify(move |_| i.set(i.get() + 1));
        k.hold("space").await;
        assert_eq!(icons.get(), 1, "paused, and not going on and off");
    });
}

/// What comes up while a key is held isn't moved about in by that key.
#[test]
fn keys_from_before_do_nothing_in_what_comes_up() {
    at_the_keys(async |k| {
        let while_held = async |key: &str, come_up: &dyn Fn()| {
            let held = format!("-P {key} -s 3500 -p {key}");
            let pressing = keyboard(&held, gio::SubprocessFlags::NONE);
            glib::timeout_future(Duration::from_millis(1000)).await;
            come_up();
            glib::timeout_future(Duration::from_millis(1000)).await;
            let first = k.focus();
            glib::timeout_future(Duration::from_millis(700)).await;
            assert_eq!(k.focus(), first, "{key}");
            pressing.wait_check_future().await.unwrap();
            glib::timeout_future(A_MOMENT).await;
        };
        k.choose(3).await;
        let view = k.view().clone();
        while_held("Tab", &move || view.page.activate_action("pic.trash", None).unwrap()).await;
        let asked = k.focus();
        k.press("Tab").await;
        assert_ne!(k.focus(), asked, "a new press does");
        k.press("Escape").await;
        // The same menu, time and again.
        for _ in 0..2 {
            let view = k.view().clone();
            while_held("Down", &move || view.menu_button.popup()).await;
            assert!(k.open_menu().is_some());
            let first = k.focus();
            k.press("Down").await;
            assert_ne!(k.focus(), first, "a new press does");
            k.press("Escape").await;
        }
    });
}

/// In a field to write in, a key held down writes and rubs out as everywhere.
#[test]
fn keys_held_down_write_in_a_field() {
    at_the_keys(async |k| {
        k.choose(3).await;
        k.press("F2").await;
        let text = || k.focus().and_downcast::<gtk::Text>().expect("a field with the focus").text();
        k.press("End").await;
        let before = text().len();
        k.keys("-P a -s 1000 -p a").await;
        let written = text().len();
        assert!(written > before + 3, "{}", text());
        k.keys("-P BackSpace -s 1000 -p BackSpace").await;
        assert!(text().len() < written - 3, "{}", text());
        k.keys("-P space -s 1000 -p space").await;
        assert!(text().ends_with("   "), "{}", text());
        k.press("Escape").await;
    });
}

/// The Menu key and Shift+F10 choose the picture with the focus, and the menu's actions are for it.
#[test]
fn keys_that_open_a_menu_choose_its_picture() {
    at_the_keys(async |k| {
        let view = k.view();
        for (i, key) in ["-k Menu", "-P shift -k F10 -p shift"].into_iter().enumerate() {
            let focused = 5 + i as u32;
            view.grid_sel.unselect_all();
            view.grid.grab_focus();
            view.grid.scroll_to(focused, gtk::ListScrollFlags::FOCUS, None);
            glib::timeout_future(A_MOMENT).await;
            assert!(view.selected_paths().is_empty());
            k.keys(key).await;
            assert!(k.open_menu().is_some(), "{key}");
            let path = k.paths[focused as usize].clone();
            assert_eq!(view.selected_paths(), std::slice::from_ref(&path), "{key}");
            k.press("Escape").await;
            assert_eq!(view.focused_path(), Some(path.clone()));
            assert_eq!(view.target_paths(), Ok(vec![path]));
        }
    });
}

/// Keys pressed straight after the Menu key are for the menu, also while Apertiph is busy: the grid and the
/// viewer stay at the picture that the menu was opened for.
#[test]
fn keys_straight_after_the_menu_key_are_for_the_menu() {
    at_the_keys(async |k| {
        let stays_open = async |name: &str| {
            k.keys("-k Menu -k Right -k Down").await;
            assert!(k.open_menu().is_some(), "{name}");
            assert_eq!(k.view().selected_paths(), [k.paths[1].clone()], "{name}");
            assert!(k.focus().is_some_and(|f| f.ancestor(gtk::PopoverMenu::static_type()).is_some()));
            k.press("Escape").await;
            assert!(k.open_menu().is_none(), "{name}");
        };
        k.choose(1).await;
        stays_open("in the grid").await;
        // (As when the pictures come in.)
        let busy = glib::timeout_add_local(Duration::from_millis(1), || {
            std::thread::sleep(Duration::from_millis(25));
            glib::ControlFlow::Continue
        });
        for _ in 0..3 {
            stays_open("busy").await;
        }
        busy.remove();
        k.press("Return").await;
        let viewer = &k.window.viewer;
        assert_eq!(viewer.current().as_ref(), Some(&k.paths[1]));
        stays_open("in the viewer").await;
        assert_eq!(viewer.current().as_ref(), Some(&k.paths[1]));

        // Another picture comes while the menu is open (`apertiph next`): the menu isn't for that one.
        k.press("Menu").await;
        assert!(k.open_menu().is_some());
        viewer.page.activate_action("viewer.next", None).unwrap();
        glib::timeout_future(A_MOMENT).await;
        assert_eq!(viewer.current().as_ref(), Some(&k.paths[2]));
        assert!(k.open_menu().is_none());
        k.press("Right").await;
        assert_eq!(viewer.current().as_ref(), Some(&k.paths[3]), "the keys go on in the viewer");
    });
}

/// Undo pressed in its message: the message goes, and the keys go on in the grid.
#[test]
fn keys_go_on_after_a_message() {
    at_the_keys(async |k| {
        k.choose(3).await;
        k.press("Delete").await;
        k.press("Return").await;
        assert_eq!(k.gone(), [3]);
        let is_undo = |w: &gtk::Widget| {
            let button = w.downcast_ref::<gtk::Button>().filter(|b| b.is_mapped());
            button.is_some_and(|b| b.label().as_deref() == Some(&t!("undo.undo")))
        };
        find(k.window.window.upcast_ref(), &is_undo).expect("a button Undo").grab_focus();
        glib::timeout_future(A_MOMENT).await;
        k.hold("Return").await;
        assert!(k.gone().is_empty() && !k.window.viewer.showing());
        k.keys("-P ctrl -k 3 -p ctrl").await;
        assert_eq!(library::marks(&k.view().conn, &k.paths[3]).unwrap().unwrap().rating, 3);
        k.press("Right").await;
        assert_eq!(k.view().selected_paths(), [k.paths[4].clone()]);
        // Another message takes that one's place: the focus is back at once, not when it has faded.
        k.keys("-P ctrl -k 2 -p ctrl").await;
        find(k.window.window.upcast_ref(), &is_undo).expect("a button Undo").grab_focus();
        glib::timeout_future(A_MOMENT).await;
        k.window.organiser.tell(&t!("marks.choose_first"));
        glib::timeout_future(Duration::from_millis(100)).await;
        assert!(k.focus().is_some_and(|f| f.is_ancestor(&k.view().page)));
    });
}

/// Delete, Return and Undo, one straight after the other: in the viewer, and then in the grid.
#[test]
fn keys_delete_and_undo_in_both_pages() {
    at_the_keys(async |k| {
        for is_in_viewer in [true, false] {
            k.choose(9).await;
            if is_in_viewer {
                k.press("Return").await;
                assert_eq!(k.window.viewer.current().as_ref(), Some(&k.paths[9]));
            }
            k.keys("-k Delete -s 400 -k Return").await;
            assert!(k.question().is_none(), "in the viewer: {is_in_viewer}");
            assert_eq!(k.gone(), [9]);
            k.keys("-P ctrl -k z -p ctrl").await;
            assert!(k.gone().is_empty());
            if is_in_viewer {
                k.press("Escape").await;
                assert!(!k.window.viewer.showing());
            }
            assert!(k.focus().is_some_and(|f| f.is_ancestor(&k.view().grid)));
        }
    });
}

/// Another key let go of while Return is held (GTK's repeats have the time of that then), and Apertiph
/// busy for longer than repeats take: the question still isn't answered.
#[test]
fn keys_held_down_are_known_after_another_is_let_go_of() {
    at_the_keys(async |k| {
        k.view().menu_button.grab_focus();
        k.choose(2).await;
        k.press("Menu").await;
        k.go_down_to(&tn!("menu.trash", 1)).await;
        let held = "-P a -s 50 -P Return -s 500 -p a -s 6000 -p Return";
        let pressing = keyboard(held, gio::SubprocessFlags::NONE);
        glib::timeout_future(Duration::from_millis(1200)).await;
        assert!(k.question().is_some());
        std::thread::sleep(Duration::from_secs(4));
        glib::timeout_future(A_MOMENT).await;
        assert!(k.question().is_some() && k.gone().is_empty());
        pressing.force_exit();
    });
}

/// Another window has the keyboard for a moment, and the key is let go of there.
#[test]
fn keys_let_go_of_on_a_short_trip_work_again() {
    at_the_keys(async |k| {
        let turns = Rc::new(Cell::new(0));
        let t = turns.clone();
        k.window.organiser.connect_changed(move |change| {
            if let Change::Turned { .. } = change {
                t.set(t.get() + 1);
            }
        });
        k.choose(3).await;
        let pressing = keyboard("-P r -s 9000", gio::SubprocessFlags::NONE);
        glib::timeout_future(A_MOMENT).await;
        let other = gtk::Window::new();
        other.present();
        while k.window.window.is_active() {
            glib::timeout_future(Duration::from_millis(5)).await;
        }
        let left = Instant::now();
        pressing.force_exit();
        glib::timeout_future(Duration::from_millis(50)).await;
        other.destroy();
        while !k.window.window.is_active() {
            glib::timeout_future(Duration::from_millis(5)).await;
        }
        assert!(left.elapsed() < Duration::from_millis(200), "{:?}", left.elapsed());
        assert_eq!(turns.get(), 1);
        k.press("r").await;
        assert_eq!(turns.get(), 2);
    });
}

/// A list that opens in a dialog, and a menu in a menu: each press counts once, whoever hears it.
#[test]
fn keys_count_once_in_what_is_open_in_another() {
    at_the_keys(async |k| {
        let popover = |parent: &gtk::Widget| {
            let button = gtk::Button::new();
            let popover = gtk::Popover::builder().child(&button).autohide(false).build();
            popover.set_parent(parent);
            popover.popup();
            (popover, button)
        };
        let (outer, first) = popover(k.view().page.upcast_ref());
        let (inner, button) = popover(first.upcast_ref());
        button.grab_focus();
        glib::timeout_future(A_MOMENT).await;
        let clicks = Rc::new(Cell::new(0));
        let c = clicks.clone();
        button.connect_clicked(move |_| c.set(c.get() + 1));
        k.press("Return").await;
        assert_eq!(clicks.get(), 1);
        inner.unparent();
        outer.unparent();
        k.choose(3).await;
        k.view().page.activate_action("pic.export", None).unwrap();
        glib::timeout_future(A_MOMENT).await;
        let is_row = |w: &gtk::Widget| w.is::<adw::ComboRow>() && w.is_mapped();
        let row = find(k.window.window.upcast_ref(), &is_row).and_downcast::<adw::ComboRow>().unwrap();
        let before = row.selected();
        row.grab_focus();
        k.press("Return").await;
        k.press("Down").await;
        k.press("Return").await;
        assert_ne!(row.selected(), before);
    });
}

/// A quick hand: after the answer, each key is for what is chosen then, or for nothing.
#[test]
fn keys_right_after_an_answer_go_on_from_the_next_picture() {
    at_the_keys(async |k| {
        // From one key every 10 ms, and from a disk that takes its time to one that takes too long.
        for (ms, disk) in [(10, 0), (30, 0), (30, 60), (50, 60), (90, 0), (90, 120), (30, 600)] {
            crate::organise::TRASH_TAKES.store(disk, std::sync::atomic::Ordering::Relaxed);
            k.choose(2).await;
            let tap = |key: &str| format!("-k {key} -s {ms} ");
            let keys: String = ["Delete", "Return", "Right", "Delete", "Return"].map(tap).concat();
            k.keys(&keys).await;
            glib::timeout_future(A_MOMENT).await;
            // (The keys may be too quick for the second question, or there before its button.)
            let gone = k.gone();
            assert!(disk > 300 || gone == [2, 4] || gone == [2] && ms < 50, "{ms}, {disk}: {gone:?}");
            if k.question().is_some() {
                k.press("Escape").await;
            }
            for _ in gone {
                k.keys("-P ctrl -k z -p ctrl").await;
            }
            assert!(k.gone().is_empty());
        }
    });
}
