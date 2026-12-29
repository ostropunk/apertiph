//! Tests with real keys, as a compositor sends them, in Apertiph's own window: what a key held down repeats,
//! and what menus and questions do with it. They need a Wayland session of their own: tests/grid.sh gives
//! them one, if cage is installed, and tests/keyboard.py presses the keys. (GTK's other backends handle
//! repeats in another way.)

use super::*;
use crate::testutil::{TempDir, find_widget, in_a_window};
use crate::window::Window;

/// Long enough for Apertiph to have done what a key asked for.
const SETTLE_TIME: Duration = Duration::from_millis(700);

/// Apertiph's window with twenty pictures, and a keyboard to press keys on.
pub struct KeyTest {
    pub window: Rc<Window>,
    pub paths: Vec<PathBuf>,
}

/// A keyboard that stays connected during the whole test. Without it, a keyboard would come and go with each
/// call of keyboard.py, and the window would lose the focus each time.
struct ConnectedKeyboard(gio::Subprocess);

impl ConnectedKeyboard {
    fn new() -> ConnectedKeyboard {
        // (Else, if the test fails, this program would keep the test's output open.)
        let silent_flags = gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE;
        ConnectedKeyboard(run_keyboard("-s 170000", silent_flags))
    }
}

impl Drop for ConnectedKeyboard {
    fn drop(&mut self) {
        self.0.force_exit();
    }
}

/// Starts tests/keyboard.py with `args`, which say what keys to press.
fn run_keyboard(args: &str, flags: gio::SubprocessFlags) -> gio::Subprocess {
    let script = std::env::var("APERTIPH_TEST_KEYS").unwrap();
    let args: Vec<&std::ffi::OsStr> =
        [script.as_str()].into_iter().chain(args.split_whitespace()).map(AsRef::as_ref).collect();
    gio::Subprocess::newv(&args, flags).unwrap()
}

/// Runs `test` in a window with twenty pictures in a new folder. Skips it if there is no keyboard for tests.
pub fn with_keyboard(test: impl AsyncFnOnce(KeyTest) + 'static) {
    if std::env::var_os("APERTIPH_TEST_KEYS").is_none() {
        eprintln!("no keyboard for tests (tests/grid.sh has one, with cage): skipped");
        return;
    }
    let temp_dir = TempDir::new("keys");
    let folder = temp_dir.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let paths: Vec<PathBuf> = (0..20).map(|i| folder.join(format!("p{i:02}.png"))).collect();
        for path in &paths {
            image::RgbImage::new(30, 20).save(path).unwrap();
        }
        let conn = library::open(&apertiph_core::library::default_path()).unwrap();
        library::add_root(&conn, &folder).unwrap();
        crate::keys::bind_window_keys(app);
        let window = Window::new(app);
        window.library_page.set_sort(library::Sort { by: library::SortBy::Name, is_reversed: false });
        window.present();
        let _keyboard = ConnectedKeyboard::new();
        for _ in 0..100 {
            glib::timeout_future(Duration::from_millis(100)).await;
            if window.library_page.pictures_in_sight().contains(&paths[5]) && window.adw_window.is_active() {
                break;
            }
        }
        assert!(window.library_page.pictures_in_sight().contains(&paths[5]), "the pictures are on screen");
        assert!(window.adw_window.is_active(), "the window has the keyboard");
        glib::timeout_future(SETTLE_TIME).await;
        let key_test = KeyTest { window, paths };
        let window = key_test.window.adw_window.clone();
        test(key_test).await;
        window.destroy();
    });
}

impl KeyTest {
    fn library_page(&self) -> &Rc<LibraryPage> {
        &self.window.library_page
    }

    /// Presses keys (`args` for tests/keyboard.py), and waits until Apertiph has dealt with them.
    pub async fn send_keys(&self, args: &str) {
        run_keyboard(args, gio::SubprocessFlags::NONE).wait_check_future().await.unwrap();
        glib::timeout_future(SETTLE_TIME).await;
    }

    pub async fn press(&self, key: &str) {
        self.send_keys(&format!("-k {key}")).await;
    }

    pub async fn hold(&self, key: &str) {
        self.send_keys(&format!("-P {key} -s 1800 -p {key}")).await;
    }

    pub async fn choose(&self, index: usize) {
        let position = self.library_page().position_in_grid(&self.paths[index]).unwrap();
        self.library_page().grid.grab_focus();
        self.library_page().grid.scroll_to(
            position,
            gtk::ListScrollFlags::FOCUS | gtk::ListScrollFlags::SELECT,
            None,
        );
        glib::timeout_future(SETTLE_TIME).await;
    }

    pub fn visible_question(&self) -> Option<adw::AlertDialog> {
        self.window.adw_window.visible_dialog().and_downcast()
    }

    fn visible_menu(&self) -> Option<gtk::Widget> {
        let is_menu = |widget: &gtk::Widget| widget.is::<gtk::PopoverMenu>() && widget.is_mapped();
        find_widget(self.window.adw_window.upcast_ref(), &is_menu)
    }

    pub fn focused_widget(&self) -> Option<gtk::Widget> {
        gtk::prelude::GtkWindowExt::focus(&self.window.adw_window)
    }

    /// Presses Down in a menu until the focus is on the item `label`.
    async fn move_down_to(&self, label: &str) {
        let has_label = |widget: &gtk::Widget| {
            widget.downcast_ref::<gtk::Label>().is_some_and(|label_widget| label_widget.label() == label)
        };
        for _ in 0..25 {
            if self.focused_widget().is_some_and(|widget| {
                widget.is_focus()
                    && !widget.is::<gtk::Popover>()
                    && find_widget(&widget, &has_label).is_some()
            }) {
                return;
            }
            self.send_keys("-k Down").await;
        }
        panic!("no “{label}” in the menu");
    }

    /// The indices of the pictures whose files are gone.
    fn missing_indices(&self) -> Vec<usize> {
        (0..self.paths.len()).filter(|&i| !self.paths[i].exists()).collect()
    }

    /// The indices of the pictures that were turned: they are higher than wide now.
    fn turned_indices(&self) -> Vec<usize> {
        let is_tall =
            |path: &PathBuf| image::image_dimensions(path).is_ok_and(|(width, height)| width < height);
        (0..self.paths.len()).filter(|&i| is_tall(&self.paths[i])).collect()
    }
}

/// A question is answered by a key pressed in it, once: not by one held since before.
#[test]
fn keys_held_down_answer_no_question() {
    with_keyboard(async |key_test| {
        // Delete held asks once. Return held then answers, and does nothing after that.
        key_test.choose(1).await;
        key_test.hold("Delete").await;
        assert!(key_test.visible_question().is_some() && key_test.missing_indices().is_empty());
        key_test.hold("Return").await;
        assert!(key_test.visible_question().is_none() && !key_test.window.viewer.is_page_showing());
        assert_eq!(key_test.missing_indices(), [1]);
        assert_eq!(key_test.library_page().chosen_paths(), [key_test.paths[2].clone()]);

        // From the ☰ menu, with Return held: the question stays unanswered.
        key_test.library_page().menu_button.grab_focus();
        key_test.press("Return").await;
        assert!(key_test.visible_menu().is_some());
        key_test.move_down_to(&tn!("menu.trash", 1)).await;
        key_test.hold("Return").await;
        assert!(key_test.visible_question().is_some(), "the question is still there");
        assert_eq!((key_test.missing_indices(), key_test.turned_indices()), (vec![1], vec![]));
        key_test.press("Return").await;
        assert!(key_test.visible_question().is_none());
        assert_eq!((key_test.missing_indices(), key_test.turned_indices()), (vec![1, 2], vec![]));
    });
}

/// After a menu is closed, or a key let go of where nobody heard it, the keys work as before.
#[test]
fn keys_let_go_of_unheard_work_again() {
    with_keyboard(async |key_test| {
        for key in ["Return", "space"] {
            key_test.library_page().menu_button.grab_focus();
            for _ in 0..3 {
                key_test.press(key).await;
                assert!(key_test.visible_menu().is_some(), "{key} opens the menu");
                key_test.press("Escape").await;
                assert!(key_test.visible_menu().is_none());
            }
            // Held, it opens the menu and does nothing in it.
            key_test.hold(key).await;
            assert!(key_test.visible_menu().is_some() && key_test.turned_indices().is_empty());
            key_test.press("Escape").await;
        }
        key_test.hold("F10").await;
        assert!(key_test.visible_menu().is_some(), "it doesn't open and close");
        key_test.press("Escape").await;

        // Pressed here, and let go of in another window.
        key_test.choose(4).await;
        let other_window = gtk::Window::new();
        let window_to_present = other_window.clone();
        glib::timeout_add_local_once(Duration::from_millis(300), move || window_to_present.present());
        key_test.send_keys("-P Delete -s 1200 -p Delete").await;
        assert!(!key_test.window.adw_window.is_active(), "the other window has the keys");
        other_window.destroy();
        key_test.visible_question().expect("the question of that press").force_close();
        // (Before it is too long ago to be a repeat.)
        glib::timeout_future(Duration::from_millis(300)).await;
        key_test.press("Delete").await;
        assert!(key_test.visible_question().is_some());
        key_test.press("Return").await;
        assert_eq!(key_test.missing_indices(), [4]);
    });
}

/// What changes a picture is done once, however long its key is held; what only shows goes on.
#[test]
fn keys_held_down_change_pictures_once() {
    with_keyboard(async |key_test| {
        let (library_page, paths) = (key_test.library_page().clone(), key_test.paths.clone());
        let marks =
            move |index: usize| library::marks_of(&library_page.conn, &paths[index]).unwrap().unwrap();
        let change_names: Rc<RefCell<Vec<String>>> = Rc::default();
        let names_in_handler = change_names.clone();
        key_test.window.organiser.connect_changed(move |change| {
            names_in_handler.borrow_mut().push(match change {
                Change::Marks => "marks".into(),
                Change::Turned { quarter_turns, .. } => format!("turned {quarter_turns}"),
                _ => "other".into(),
            });
        });
        // In the grid.
        key_test.choose(3).await;
        key_test.send_keys("-P ctrl -P d -s 1800 -p d -p ctrl").await;
        assert_eq!(change_names.take(), ["marks"]);
        assert!(marks(3).is_favourite);
        key_test.send_keys("-P ctrl -k 4 -p ctrl").await;
        key_test.hold("r").await;
        assert_eq!(key_test.turned_indices(), [3]);
        assert_eq!(change_names.take(), ["marks", "turned 1"]);
        key_test.send_keys("-P ctrl -P z -s 1800 -p z -p ctrl").await;
        assert_eq!((key_test.turned_indices(), marks(3).rating), (vec![], 4), "one step back");

        // In the viewer: Space and Page Down go on, a rotation is one.
        key_test.press("Return").await;
        assert_eq!(key_test.window.viewer.current_path().as_ref(), Some(&key_test.paths[3]));
        change_names.take();
        // (Four turns look like none, so the key is held for two different times.)
        for held_ms in [1000, 1500] {
            key_test.send_keys(&format!("-P r -s {held_ms} -p r")).await;
            glib::timeout_future(SETTLE_TIME).await;
            assert_eq!(change_names.take(), ["turned 1"]);
        }
        let shown_index = || {
            key_test
                .window
                .viewer
                .current_path()
                .and_then(|shown_path| key_test.paths.iter().position(|path| *path == shown_path))
                .unwrap()
        };
        key_test.send_keys("-P space -s 1000 -p space").await;
        assert!(shown_index() > 5, "Space held goes on: {}", shown_index());
        let index_before = shown_index();
        key_test.send_keys("-P Page_Up -s 800 -p Page_Up").await;
        assert!(shown_index() < index_before - 2, "Page Up held goes on: {}", shown_index());

        // In a slideshow Space pauses.
        key_test.press("F5").await;
        assert!(key_test.window.viewer.is_slideshow_on());
        let is_pause = |widget: &gtk::Widget| {
            widget.downcast_ref::<gtk::Button>().and_then(|button| button.icon_name()).as_deref()
                == Some("media-playback-pause-symbolic")
        };
        let pause_button = find_widget(key_test.window.adw_window.upcast_ref(), &is_pause)
            .and_downcast::<gtk::Button>()
            .unwrap();
        let icon_changes = Rc::new(Cell::new(0));
        let count_in_handler = icon_changes.clone();
        pause_button.connect_icon_name_notify(move |_| count_in_handler.set(count_in_handler.get() + 1));
        key_test.hold("space").await;
        assert_eq!(icon_changes.get(), 1, "paused, and not going on and off");
    });
}

/// A menu or a question that comes up while a key is held: that key doesn't move the focus in it.
#[test]
fn keys_from_before_do_nothing_in_what_comes_up() {
    with_keyboard(async |key_test| {
        let show_while_held = async |key: &str, show_widget: &dyn Fn()| {
            let key_args = format!("-P {key} -s 3500 -p {key}");
            let key_process = run_keyboard(&key_args, gio::SubprocessFlags::NONE);
            glib::timeout_future(Duration::from_millis(1000)).await;
            show_widget();
            glib::timeout_future(Duration::from_millis(1000)).await;
            let focus_before = key_test.focused_widget();
            glib::timeout_future(Duration::from_millis(700)).await;
            assert_eq!(key_test.focused_widget(), focus_before, "{key}");
            key_process.wait_check_future().await.unwrap();
            glib::timeout_future(SETTLE_TIME).await;
        };
        key_test.choose(3).await;
        let library_page = key_test.library_page().clone();
        show_while_held("Tab", &move || library_page.page.activate_action("pic.trash", None).unwrap()).await;
        let focus_in_question = key_test.focused_widget();
        key_test.press("Tab").await;
        assert_ne!(key_test.focused_widget(), focus_in_question, "a new press does");
        key_test.press("Escape").await;
        // The same menu, time and again.
        for _ in 0..2 {
            let library_page = key_test.library_page().clone();
            show_while_held("Down", &move || library_page.menu_button.popup()).await;
            assert!(key_test.visible_menu().is_some());
            let focus_before = key_test.focused_widget();
            key_test.press("Down").await;
            assert_ne!(key_test.focused_widget(), focus_before, "a new press does");
            key_test.press("Escape").await;
        }
    });
}

/// In a field to write in, a key held down writes and rubs out as everywhere.
#[test]
fn keys_held_down_write_in_a_field() {
    with_keyboard(async |key_test| {
        key_test.choose(3).await;
        key_test.press("F2").await;
        let field_text =
            || key_test.focused_widget().and_downcast::<gtk::Text>().expect("a field with the focus").text();
        key_test.press("End").await;
        let length_before = field_text().len();
        key_test.send_keys("-P a -s 1000 -p a").await;
        let length_written = field_text().len();
        assert!(length_written > length_before + 3, "{}", field_text());
        key_test.send_keys("-P BackSpace -s 1000 -p BackSpace").await;
        assert!(field_text().len() < length_written - 3, "{}", field_text());
        key_test.send_keys("-P space -s 1000 -p space").await;
        assert!(field_text().ends_with("   "), "{}", field_text());
        key_test.press("Escape").await;
    });
}

/// The Menu key and Shift+F10 choose the picture with the focus, and the menu's actions are for it.
#[test]
fn keys_that_open_a_menu_choose_its_picture() {
    with_keyboard(async |key_test| {
        let library_page = key_test.library_page();
        for (i, key) in ["-k Menu", "-P shift -k F10 -p shift"].into_iter().enumerate() {
            let focused_index = 5 + i as u32;
            library_page.grid_selection.unselect_all();
            library_page.grid.grab_focus();
            library_page.grid.scroll_to(focused_index, gtk::ListScrollFlags::FOCUS, None);
            glib::timeout_future(SETTLE_TIME).await;
            assert!(library_page.chosen_paths().is_empty());
            key_test.send_keys(key).await;
            assert!(key_test.visible_menu().is_some(), "{key}");
            let path = key_test.paths[focused_index as usize].clone();
            assert_eq!(library_page.chosen_paths(), std::slice::from_ref(&path), "{key}");
            key_test.press("Escape").await;
            assert_eq!(library_page.focused_path(), Some(path.clone()));
            assert_eq!(library_page.paths_for_action(), Ok(vec![path]));
        }
    });
}

/// Keys pressed straight after the Menu key are for the menu, also while Apertiph is busy: the grid and the
/// viewer stay at the picture that the menu was opened for.
#[test]
fn keys_straight_after_the_menu_key_are_for_the_menu() {
    with_keyboard(async |key_test| {
        let assert_menu_stays_open = async |description: &str| {
            key_test.send_keys("-k Menu -k Right -k Down").await;
            assert!(key_test.visible_menu().is_some(), "{description}");
            assert_eq!(key_test.library_page().chosen_paths(), [key_test.paths[1].clone()], "{description}");
            assert!(
                key_test
                    .focused_widget()
                    .is_some_and(|widget| widget.ancestor(gtk::PopoverMenu::static_type()).is_some())
            );
            key_test.press("Escape").await;
            assert!(key_test.visible_menu().is_none(), "{description}");
        };
        key_test.choose(1).await;
        assert_menu_stays_open("in the grid").await;
        // (As when the pictures come in.)
        let busy_timer = glib::timeout_add_local(Duration::from_millis(1), || {
            std::thread::sleep(Duration::from_millis(25));
            glib::ControlFlow::Continue
        });
        for _ in 0..3 {
            assert_menu_stays_open("busy").await;
        }
        busy_timer.remove();
        key_test.press("Return").await;
        let viewer = &key_test.window.viewer;
        assert_eq!(viewer.current_path().as_ref(), Some(&key_test.paths[1]));
        assert_menu_stays_open("in the viewer").await;
        assert_eq!(viewer.current_path().as_ref(), Some(&key_test.paths[1]));

        // Another picture comes while the menu is open (`apertiph next`): the menu isn't for that one.
        key_test.press("Menu").await;
        assert!(key_test.visible_menu().is_some());
        viewer.page.activate_action("viewer.next", None).unwrap();
        glib::timeout_future(SETTLE_TIME).await;
        assert_eq!(viewer.current_path().as_ref(), Some(&key_test.paths[2]));
        assert!(key_test.visible_menu().is_none());
        key_test.press("Right").await;
        assert_eq!(viewer.current_path().as_ref(), Some(&key_test.paths[3]), "the keys go on in the viewer");
    });
}

/// Undo pressed in its message: the message goes, and the keys go on in the grid.
#[test]
fn keys_go_on_after_a_message() {
    with_keyboard(async |key_test| {
        key_test.choose(3).await;
        key_test.press("Delete").await;
        key_test.press("Return").await;
        assert_eq!(key_test.missing_indices(), [3]);
        let is_undo = |widget: &gtk::Widget| {
            let button = widget.downcast_ref::<gtk::Button>().filter(|button| button.is_mapped());
            button.is_some_and(|button| button.label().as_deref() == Some(&t!("undo.undo")))
        };
        find_widget(key_test.window.adw_window.upcast_ref(), &is_undo).expect("a button Undo").grab_focus();
        glib::timeout_future(SETTLE_TIME).await;
        key_test.hold("Return").await;
        assert!(key_test.missing_indices().is_empty() && !key_test.window.viewer.is_page_showing());
        key_test.send_keys("-P ctrl -k 3 -p ctrl").await;
        assert_eq!(
            library::marks_of(&key_test.library_page().conn, &key_test.paths[3]).unwrap().unwrap().rating,
            3
        );
        key_test.press("Right").await;
        assert_eq!(key_test.library_page().chosen_paths(), [key_test.paths[4].clone()]);
        // Another message takes that one's place: the focus is back at once, not when it has faded.
        key_test.send_keys("-P ctrl -k 2 -p ctrl").await;
        find_widget(key_test.window.adw_window.upcast_ref(), &is_undo).expect("a button Undo").grab_focus();
        glib::timeout_future(SETTLE_TIME).await;
        key_test.window.organiser.tell_user(&t!("marks.choose_first"));
        glib::timeout_future(Duration::from_millis(100)).await;
        assert!(
            key_test.focused_widget().is_some_and(|widget| widget.is_ancestor(&key_test.library_page().page))
        );
    });
}

/// Delete, Return and Undo, one straight after the other: in the viewer, and then in the grid.
#[test]
fn keys_delete_and_undo_in_both_pages() {
    with_keyboard(async |key_test| {
        for is_in_viewer in [true, false] {
            key_test.choose(9).await;
            if is_in_viewer {
                key_test.press("Return").await;
                assert_eq!(key_test.window.viewer.current_path().as_ref(), Some(&key_test.paths[9]));
            }
            key_test.send_keys("-k Delete -s 400 -k Return").await;
            assert!(key_test.visible_question().is_none(), "in the viewer: {is_in_viewer}");
            assert_eq!(key_test.missing_indices(), [9]);
            key_test.send_keys("-P ctrl -k z -p ctrl").await;
            assert!(key_test.missing_indices().is_empty());
            if is_in_viewer {
                key_test.press("Escape").await;
                assert!(!key_test.window.viewer.is_page_showing());
            }
            assert!(
                key_test
                    .focused_widget()
                    .is_some_and(|widget| widget.is_ancestor(&key_test.library_page().grid))
            );
        }
    });
}

/// Another key let go of while Return is held (GTK's repeats have the time of that then), and Apertiph
/// busy for longer than repeats take: the question still isn't answered.
#[test]
fn keys_held_down_are_known_after_another_is_let_go_of() {
    with_keyboard(async |key_test| {
        key_test.library_page().menu_button.grab_focus();
        key_test.choose(2).await;
        key_test.press("Menu").await;
        key_test.move_down_to(&tn!("menu.trash", 1)).await;
        let key_args = "-P a -s 50 -P Return -s 500 -p a -s 6000 -p Return";
        let key_process = run_keyboard(key_args, gio::SubprocessFlags::NONE);
        glib::timeout_future(Duration::from_millis(1200)).await;
        assert!(key_test.visible_question().is_some());
        std::thread::sleep(Duration::from_secs(4));
        glib::timeout_future(SETTLE_TIME).await;
        assert!(key_test.visible_question().is_some() && key_test.missing_indices().is_empty());
        key_process.force_exit();
    });
}

/// Another window has the keyboard for a moment, and the key is let go of there.
#[test]
fn keys_let_go_of_while_another_window_has_the_keyboard_work_again() {
    with_keyboard(async |key_test| {
        let turn_count = Rc::new(Cell::new(0));
        let count_in_handler = turn_count.clone();
        key_test.window.organiser.connect_changed(move |change| {
            if let Change::Turned { .. } = change {
                count_in_handler.set(count_in_handler.get() + 1);
            }
        });
        key_test.choose(3).await;
        let key_process = run_keyboard("-P r -s 9000", gio::SubprocessFlags::NONE);
        glib::timeout_future(SETTLE_TIME).await;
        let other_window = gtk::Window::new();
        other_window.present();
        while key_test.window.adw_window.is_active() {
            glib::timeout_future(Duration::from_millis(5)).await;
        }
        let lost_keyboard_at = Instant::now();
        key_process.force_exit();
        glib::timeout_future(Duration::from_millis(50)).await;
        other_window.destroy();
        while !key_test.window.adw_window.is_active() {
            glib::timeout_future(Duration::from_millis(5)).await;
        }
        assert!(lost_keyboard_at.elapsed() < Duration::from_millis(200), "{:?}", lost_keyboard_at.elapsed());
        assert_eq!(turn_count.get(), 1);
        key_test.press("r").await;
        assert_eq!(turn_count.get(), 2);
    });
}

/// A list that opens in a dialog, and a menu in a menu: each press counts once, whoever hears it.
#[test]
fn keys_count_once_in_what_is_open_in_another() {
    with_keyboard(async |key_test| {
        let open_popover = |parent: &gtk::Widget| {
            let button = gtk::Button::new();
            let popover = gtk::Popover::builder().child(&button).autohide(false).build();
            popover.set_parent(parent);
            popover.popup();
            (popover, button)
        };
        let (outer_popover, outer_button) = open_popover(key_test.library_page().page.upcast_ref());
        let (inner_popover, inner_button) = open_popover(outer_button.upcast_ref());
        inner_button.grab_focus();
        glib::timeout_future(SETTLE_TIME).await;
        let click_count = Rc::new(Cell::new(0));
        let count_in_handler = click_count.clone();
        inner_button.connect_clicked(move |_| count_in_handler.set(count_in_handler.get() + 1));
        key_test.press("Return").await;
        assert_eq!(click_count.get(), 1);
        inner_popover.unparent();
        outer_popover.unparent();
        key_test.choose(3).await;
        key_test.library_page().page.activate_action("pic.export", None).unwrap();
        glib::timeout_future(SETTLE_TIME).await;
        let is_row = |widget: &gtk::Widget| widget.is::<adw::ComboRow>() && widget.is_mapped();
        let row = find_widget(key_test.window.adw_window.upcast_ref(), &is_row)
            .and_downcast::<adw::ComboRow>()
            .unwrap();
        let selected_before = row.selected();
        row.grab_focus();
        key_test.press("Return").await;
        key_test.press("Down").await;
        key_test.press("Return").await;
        assert_ne!(row.selected(), selected_before);
    });
}

/// Keys pressed quickly, right after the answer to a question: each is for what is chosen by then, or for
/// nothing.
#[test]
fn keys_right_after_an_answer_go_on_from_the_next_picture() {
    with_keyboard(async |key_test| {
        // From one key every 10 ms to one every 90 ms, and from a trash that is quick to one that takes 600 ms.
        for (key_gap_ms, trash_delay_ms) in
            [(10, 0), (30, 0), (30, 60), (50, 60), (90, 0), (90, 120), (30, 600)]
        {
            crate::organise::TEST_TRASH_DELAY_MS.store(trash_delay_ms, std::sync::atomic::Ordering::Relaxed);
            key_test.choose(2).await;
            let tap_args = |key: &str| format!("-k {key} -s {key_gap_ms} ");
            let key_args: String = ["Delete", "Return", "Right", "Delete", "Return"].map(tap_args).concat();
            key_test.send_keys(&key_args).await;
            glib::timeout_future(SETTLE_TIME).await;
            // (The keys may be too quick for the second question, or there before its button.)
            let missing_indices = key_test.missing_indices();
            assert!(
                trash_delay_ms > 300
                    || missing_indices == [2, 4]
                    || missing_indices == [2] && key_gap_ms < 50,
                "{key_gap_ms}, {trash_delay_ms}: {missing_indices:?}"
            );
            if key_test.visible_question().is_some() {
                key_test.press("Escape").await;
            }
            for _ in missing_indices {
                key_test.send_keys("-P ctrl -k z -p ctrl").await;
            }
            assert!(key_test.missing_indices().is_empty());
        }
    });
}
