//! The edit page in a window of its own (see `testutil::in_a_window`).

use super::*;
use crate::testutil::{TempDir, in_a_window};

/// The edit page, with a picture of `picture_size` in the library open.
pub async fn open_editor(
    app: &adw::Application,
    folder: &Path,
    picture_size: (u32, u32),
) -> (Rc<Editor>, PathBuf) {
    let picture_path = folder.join("p.png");
    image::RgbImage::from_fn(picture_size.0, picture_size.1, |x, y| image::Rgb([x as u8, y as u8, 90]))
        .save(&picture_path)
        .unwrap();
    let conn = Rc::new(library::open(&library::default_path()).unwrap());
    library::add_root(&conn, folder).unwrap();
    library::scan(&mut library::open(&library::default_path()).unwrap(), true).unwrap();
    let (toasts, navigation_view) = (adw::ToastOverlay::new(), adw::NavigationView::new());
    toasts.set_child(Some(&navigation_view));
    let window = adw::ApplicationWindow::builder().application(app).content(&toasts).build();
    let organiser = Organiser::new(
        conn.clone(),
        library::Writer::start(&library::TABLES, library::default_path()),
        &window,
        &toasts,
    );
    let editor = Editor::new(&window, &navigation_view, conn, organiser);
    // As window.rs does.
    let weak = Rc::downgrade(&editor);
    navigation_view.connect_popped(move |_, _| {
        if let Some(editor) = weak.upgrade() {
            editor.release_picture();
        }
    });
    navigation_view
        .add(&adw::NavigationPage::builder().title(t!("library.pictures")).child(&adw::Bin::new()).build());
    window.set_default_size(900, 700);
    window.present();
    editor.open_and_wait(&picture_path).await;
    (editor, picture_path)
}

/// What the edit page has of picture A must not touch picture B, opened after it.
#[test]
fn window_edit_nothing_goes_on_to_the_next_picture() {
    let folder = TempDir::new("edit-next");
    let folder_path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let smaller_picture = folder_path.join("smaller.png");
        image::RgbImage::new(100, 80).save(&smaller_picture).unwrap();
        let same_size_picture = folder_path.join("same.png");
        image::RgbImage::new(600, 400).save(&same_size_picture).unwrap();
        let (editor, first_picture) = open_editor(app, &folder_path, (600, 400)).await;
        let choose_option = |option: &str, choice: &str| {
            editor.page.activate_action(&format!("edit.{option}"), Some(&choice.to_variant())).unwrap();
        };
        // Picture A: an area is hidden, the crop gets a shape (and may be moved by the keys last), and a
        // drag is under way.
        let leave_mid_drag = |is_by_keys: bool| {
            choose_option("tool", "hide");
            choose_option("cover", "solid");
            editor.drag((400.0, 300.0), (500.0, 350.0), false);
            choose_option("tool", "crop");
            editor.drag((300.0, 200.0), (590.0, 390.0), false);
            choose_option("crop-shape", "4:3");
            if is_by_keys {
                editor.nudge_crop(1.0, 0.0, false);
            }
            assert_eq!(
                (editor.is_last_step_nudge.get(), editor.crop_before_shape.get().is_some()),
                (is_by_keys, !is_by_keys)
            );
            let (left, top, scale) = editor.widgets.canvas.placement().unwrap();
            let canvas_point = |x: f64, y: f64| (left + x * scale, top + y * scale);
            let (x, y) = canvas_point(400.0, 300.0);
            *editor.drag_action.borrow_mut() = editor.start_drag(x, y, false);
            editor.is_dragging.set(true);
            assert!(editor.drag_action.borrow().is_some());
            crate::ui::ANNOUNCED.take();
            editor.finish_editing();
        };
        for (next_picture, is_by_keys) in [
            (&same_size_picture, false),
            (&same_size_picture, true),
            (&smaller_picture, false),
            (&smaller_picture, true),
        ] {
            leave_mid_drag(is_by_keys);
            editor.open_and_wait(next_picture).await;
            let (w, h) = editor.picture_size().unwrap();
            let assert_untouched = || {
                assert_eq!(editor.current_edits().unwrap(), Edits::new((w, h)), "{w}");
                assert!(!editor.open_picture.borrow().as_ref().unwrap().history.can_undo());
            };
            assert_untouched();
            assert!(editor.drag_action.borrow().is_none() && !editor.is_dragging.get(), "no drag goes on");
            assert!(editor.chosen_index.get().is_none() && editor.text_being_written.borrow().is_none());
            assert!(!editor.is_last_step_nudge.get() && editor.crop_before_shape.get().is_none());
            let options = editor.tool_options.get();
            assert_eq!((options.tool, options.crop_shape), (Tool::Hide, CropShape::Free));
            assert!(options.is_cover_solid, "how it looks stays");
            assert_eq!(editor.spoken_description(), t!("edit.spoken_none"));
            let announcements = crate::ui::ANNOUNCED.take();
            assert!(
                !announcements.iter().any(|announcement| announcement.contains('×')),
                "nothing about the picture before: {announcements:?}"
            );
            // A shape is cut from its own middle.
            choose_option("tool", "crop");
            choose_option("crop-shape", "1:1");
            assert_eq!(
                editor.current_edits().unwrap().visible_area(),
                PixelRect { x: (w - h) / 2, y: 0, w: h, h }
            );
            editor.step_history(History::undo);
            // Its first move by the keys is a step of its own.
            choose_option("tool", "crop");
            editor.nudge_crop(-10.0, 0.0, true);
            assert!(editor.open_picture.borrow().as_ref().unwrap().history.can_undo(), "{w}: can be undone");
            editor.step_history(History::undo);
            assert_untouched();
            editor.finish_editing();
            // Picture A again, for the next round.
            editor.open_and_wait(&first_picture).await;
        }
    });
}

/// Edits know their file again after Apertiph turned it, and after nothing else.
#[test]
fn window_edit_kept_edits_follow_a_turn_but_not_a_change() {
    let folder = TempDir::new("turn-edited");
    let folder_path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        // The middle of a file this large isn't in its short fingerprint.
        let (editor, _) = open_editor(app, &folder_path, (300, 200)).await;
        let organiser = &editor.organiser;
        let path = folder_path.join("large.bmp");
        let mut image = image::RgbImage::from_pixel(300, 200, image::Rgb([90, 60, 30]));
        image.save(&path).unwrap();
        library::scan(&mut library::open(&library::default_path()).unwrap(), true).unwrap();
        let is_outdated_when_reopened = async |editor: &Rc<Editor>| {
            editor.navigation_view.pop();
            editor.open_and_wait(&path).await;
            editor.open_picture.borrow().as_ref().unwrap().are_library_edits_outdated
        };
        let turn_file = async || {
            organiser.turn_files(vec![path.clone()], 1, None);
            let (turned_sender, turned_receiver) = async_channel::bounded(1);
            organiser.when_not_busy(&path, move || turned_sender.try_send(()).unwrap());
            turned_receiver.recv().await.unwrap();
        };

        // Edits kept by the edit page.
        editor.navigation_view.pop();
        editor.open_and_wait(&path).await;
        editor.place_in_middle();
        editor.finish_editing();
        turn_file().await;
        assert!(!is_outdated_when_reopened(&editor).await, "turned by Apertiph");
        let saved_edits = || library::edits_of(&editor.conn, &path).unwrap().unwrap();
        assert!(saved_edits().were_made_on(&library::whole_file_fingerprint(&path)));
        // Edits with the short fingerprint, from before Apertiph looked at the whole file: these turn with
        // the file too.
        let short_fingerprint = library::fingerprint_now(&path);
        library::set_edits(
            &editor.conn,
            &path,
            Some(&SavedEdits { fingerprint: short_fingerprint, ..saved_edits() }),
        )
        .unwrap();
        turn_file().await;
        assert!(!is_outdated_when_reopened(&editor).await, "older edits, turned");

        image = image::open(&path).unwrap().into_rgb8();
        let old_short_fingerprint = library::fingerprint_now(&path);
        image.put_pixel(150, 100, image::Rgb([200, 200, 0]));
        image.save(&path).unwrap();
        assert_eq!(library::fingerprint_now(&path), old_short_fingerprint);
        assert!(is_outdated_when_reopened(&editor).await, "changed in the middle");
        turn_file().await;
        assert!(is_outdated_when_reopened(&editor).await, "and turned after that");
    });
}

/// Save a Copy of a picture with more colours than sRGB: right without a profile.
#[test]
fn window_edit_copy_of_wide_colours_looks_right() {
    use crate::testutil::{are_colours_near, make_wide_colour_pictures};
    let folder = TempDir::new("edit-colours");
    let folder_path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let outside_folder = TempDir::new("edit-colours-outside");
        let (editor, _) = open_editor(app, &folder_path, (300, 200)).await;
        for wide_picture in make_wide_colour_pictures(outside_folder.path()) {
            editor.navigation_view.pop();
            editor.open_and_wait(&wide_picture).await;
            let copy_path = wide_picture.with_extension("copy.png");
            {
                let borrowed = editor.open_picture.borrow();
                let open_picture = borrowed.as_ref().unwrap();
                save_with_edits(
                    (*open_picture.original_image).clone(),
                    open_picture.colour_profile.clone(),
                    open_picture.history.current(),
                    &copy_path,
                )
                .unwrap();
            }
            let red = image::open(&copy_path).unwrap().into_rgba8().get_pixel(5, 5).0;
            assert!(are_colours_near(red, [255, 0, 0, 255], 8), "{wide_picture:?}: {red:?}");
        }
    });
}

/// In little room the bars take more lines, also with large text: nothing is cut off, and the window
/// needn't grow.
#[test]
fn window_edit_page_fits_in_little_room() {
    let folder = TempDir::new("edit-room");
    let folder_path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let outside_folder = TempDir::new("edit-room-outside");
        let outside_picture = outside_folder.path().join("o.png");
        image::RgbImage::new(300, 200).save(&outside_picture).unwrap();
        for text_size in [1, 2] {
            gtk::Settings::default().unwrap().set_gtk_xft_dpi(text_size * 96 * 1024);
            let (editor, _) = open_editor(app, &folder_path, (300, 200)).await;
            editor.window.set_default_size(440, 700);
            for is_in_library in [true, false] {
                if !is_in_library {
                    editor.navigation_view.pop();
                    editor.open_and_wait(&outside_picture).await;
                    editor.place_in_middle(); // something hidden: there is a copy to save
                }
                // (Some frames, of a second each.)
                glib::timeout_future(Duration::from_millis(4000)).await;
                assert_eq!(editor.window.width(), 440, "the window is as wide as it was asked to be");
                let breakpoint_bin = editor.page.child().and_downcast::<adw::BreakpointBin>().unwrap();
                for (tool, _) in tools::TOOLS {
                    editor.page.activate_action(&format!("edit.{tool}"), None).unwrap();
                    let (min_width, ..) =
                        breakpoint_bin.child().unwrap().measure(gtk::Orientation::Horizontal, -1);
                    assert!(min_width <= 440, "{text_size} {tool}: {min_width}");
                }
                // One of each button shows, not one in each row, and each can have the focus.
                let shown_buttons = |action: &str| {
                    let mut buttons = vec![];
                    visit_all_widgets(editor.page.upcast_ref(), &mut |widget| {
                        let action_name =
                            widget.downcast_ref::<gtk::Button>().and_then(|button| button.action_name());
                        if widget.is_mapped() && action_name.as_deref() == Some(action) {
                            buttons.push(widget.clone());
                        }
                    });
                    buttons
                };
                let finish_action = if is_in_library { "edit.done" } else { "edit.save-copy" };
                for action in ["edit.leave", finish_action] {
                    let buttons = shown_buttons(action);
                    assert_eq!(buttons.len(), 1, "{text_size} {action}");
                    assert!(buttons[0].grab_focus());
                    let bounds = buttons[0].compute_bounds(&editor.window).unwrap();
                    assert!(bounds.x() >= 0.0 && bounds.x() + bounds.width() <= 440.0, "{action}");
                }
            }
            // With room again, the focus isn't left on a button that is gone.
            editor.window.set_default_size(1200, 700);
            glib::timeout_future(Duration::from_millis(4000)).await;
            let focused_widget = gtk::prelude::GtkWindowExt::focus(&editor.window);
            assert!(focused_widget.is_some_and(|widget| widget.is_mapped()), "{text_size}");
            editor.window.destroy();
        }
    });
}

/// The window gets narrower and wider under a tiling desktop: the focus stays on what it was on, never
/// goes from Cancel to a button that keeps the changes.
#[test]
fn window_edit_focus_stays_when_the_line_changes() {
    let folder = TempDir::new("edit-focus");
    let folder_path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let outside_folder = TempDir::new("edit-focus-outside");
        let outside_picture = outside_folder.path().join("o.png");
        image::RgbImage::new(300, 200).save(&outside_picture).unwrap();
        gtk::Settings::default().unwrap().set_gtk_xft_dpi(2 * 96 * 1024);
        let (editor, _) = open_editor(app, &folder_path, (300, 200)).await;
        let focused_widget = || gtk::prelude::GtkWindowExt::focus(&editor.window).expect("a focus");
        let focused_action =
            || focused_widget().downcast_ref::<gtk::Button>().and_then(|button| button.action_name());
        let find_button = |action: &str| {
            let mut found_button = None;
            visit_all_widgets(editor.page.upcast_ref(), &mut |widget| {
                let action_name =
                    widget.downcast_ref::<gtk::Button>().and_then(|button| button.action_name());
                if widget.is_mapped() && action_name.as_deref() == Some(action) {
                    found_button = Some(widget.clone());
                }
            });
            found_button.expect("the button")
        };
        // (Some frames, of a second each.)
        let resize = async |width: i32| {
            editor.window.set_default_size(width, 700);
            glib::timeout_future(Duration::from_millis(3000)).await;
            assert_eq!(editor.window.width(), width);
        };
        for finish_action in ["edit.done", "edit.save-copy"] {
            if finish_action == "edit.save-copy" {
                editor.navigation_view.pop();
                editor.open_and_wait(&outside_picture).await;
                editor.place_in_middle();
            }
            for action_name in ["edit.leave", finish_action] {
                resize(1020).await;
                assert!(find_button(action_name).grab_focus());
                for width in [440, 1020] {
                    let focus_before = focused_widget();
                    resize(width).await;
                    assert_eq!(focused_action().as_deref(), Some(action_name), "{width}");
                    assert!(
                        focused_widget().is_mapped() && focused_widget() != focus_before,
                        "the one in the other line"
                    );
                }
            }
            // On something else, it stays there.
            editor.widgets.canvas.grab_focus();
            resize(440).await;
            assert!(editor.widgets.canvas.is_focus());
        }

        // While something is written, it goes on, or ends as when the focus leaves it.
        resize(1020).await;
        let (baseline_start, text) = (Point::new(150.0, 100.0), "ab".to_string());
        editor.open_text_field(
            None,
            Item::Text { baseline_start, text, font_size: 20.0, colour: Colour::BLUE, quarter_turns: 0 },
        );
        resize(440).await;
        assert!(focused_widget().is_mapped() && focused_action().is_none(), "{:?}", focused_widget());
        editor.finish_text();
        editor.step_history(History::undo);

        // Nothing to save any more: the header has room for the rest again, and the button is gone.
        gtk::Settings::default().unwrap().set_gtk_xft_dpi(96 * 1024);
        resize(470).await;
        assert!(find_button("edit.leave").grab_focus());
        editor.step_history(History::undo);
        glib::timeout_future(Duration::from_millis(3000)).await;
        assert!(!editor.actions.is_action_enabled("save-copy"));
        assert_eq!(focused_action().as_deref(), Some("edit.leave"));
        editor.step_history(History::redo);
        glib::timeout_future(Duration::from_millis(3000)).await;
        assert_eq!(focused_action().as_deref(), Some("edit.leave"));
        for width in [470, 1020] {
            resize(width).await;
            assert!(find_button("edit.save-copy").grab_focus());
            editor.step_history(History::undo);
            glib::timeout_future(Duration::from_millis(3000)).await;
            assert!(editor.widgets.canvas.is_focus(), "{width}");
            editor.step_history(History::redo);
        }
    });
}

/// Every widget in `widget`, and itself.
fn visit_all_widgets(widget: &gtk::Widget, visit: &mut dyn FnMut(&gtk::Widget)) {
    visit(widget);
    let mut next_child = widget.first_child();
    while let Some(child_widget) = next_child {
        visit_all_widgets(&child_widget, visit);
        next_child = child_widget.next_sibling();
    }
}

impl Editor {
    /// Opens a picture and waits until it shows.
    async fn open_and_wait(self: &Rc<Self>, path: &Path) {
        // The one before may still be on its way out.
        self.organiser.wait_until_idle().await;
        for _ in 0..500 {
            if !self.is_page_showing() && self.open_picture.borrow().is_none() {
                self.open(path.to_path_buf());
            }
            if self.widgets.canvas.width() > 100
                && self.widgets.canvas.placement().is_some()
                && self.current_edits().is_some()
            {
                break;
            }
            glib::timeout_future(Duration::from_millis(20)).await;
        }
        let shown_path = self.open_picture.borrow().as_ref().map(|open_picture| open_picture.path.clone());
        assert_eq!(shown_path.as_deref(), Some(path), "the picture is open");
    }

    /// Drags from one point of the picture to another, as the pointer or a finger does.
    fn drag(self: &Rc<Self>, from: (f64, f64), to: (f64, f64), is_touch: bool) {
        let (left, top, scale) = self.widgets.canvas.placement().unwrap();
        let mut drag = self.start_drag(left + from.0 * scale, top + from.1 * scale, is_touch).unwrap();
        let motion = input::DragMotion {
            position: Point::new(to.0, to.1),
            offset: (to.0 - from.0, to.1 - from.1),
            scale,
            is_constrained: false,
        };
        self.preview_drag(&mut drag, &motion);
        self.end_drag(drag, &motion);
    }
}

#[test]
fn window_edit_crop_is_dragged() {
    let folder = TempDir::new("edit-crop");
    let folder_path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let (editor, _) = open_editor(app, &folder_path, (600, 400)).await;
        let choose_option = |option: &str, choice: &str| {
            editor.page.activate_action(&format!("edit.{option}"), Some(&choice.to_variant())).unwrap();
        };
        let visible_area = || editor.current_edits().unwrap().visible_area();
        choose_option("tool", "crop");
        // The whole picture shows: a drag from inside it makes a new crop. After that, a drag from the
        // crop's corner sizes it.
        editor.drag((100.0, 100.0), (400.0, 300.0), false);
        assert_eq!(visible_area(), PixelRect { x: 100, y: 100, w: 300, h: 200 });
        editor.drag((400.0, 300.0), (500.0, 350.0), false);
        assert_eq!(visible_area(), PixelRect { x: 100, y: 100, w: 400, h: 250 });
        editor.drag((300.0, 200.0), (900.0, 190.0), false);
        assert_eq!(visible_area(), PixelRect { x: 200, y: 90, w: 400, h: 250 });
        // A finger that is 20 of the screen's pixels off takes the corner too, a pointer doesn't.
        let finger_offset = 20.0 / editor.widgets.canvas.placement().unwrap().2;
        editor.drag(
            (200.0 + finger_offset, 90.0 + finger_offset),
            (100.0 + finger_offset, 40.0 + finger_offset),
            true,
        );
        assert_eq!(visible_area(), PixelRect { x: 100, y: 40, w: 500, h: 300 });
        editor.drag(
            (100.0 + finger_offset, 40.0 + finger_offset),
            (90.0 + finger_offset, 40.0 + finger_offset),
            false,
        );
        assert_eq!(visible_area(), PixelRect { x: 90, y: 40, w: 500, h: 300 }, "moved");
        // The shapes are cut from what was dragged, not from each other.
        choose_option("crop-shape", "1:1");
        assert_eq!(visible_area(), PixelRect { x: 190, y: 40, w: 300, h: 300 });
        choose_option("crop-shape", "16:9");
        assert_eq!(visible_area(), PixelRect { x: 90, y: 49, w: 500, h: 281 });
        // A drag from outside the crop makes a new one, upright if the drag goes more up than sideways.
        choose_option("crop-shape", "3:2");
        editor.drag((10.0, 390.0), (30.0, 330.0), false);
        assert_eq!(visible_area(), PixelRect { x: 10, y: 330, w: 40, h: 60 });
        // Hiding an area outside the crop doesn't change the crop.
        choose_option("tool", "hide");
        editor.drag((300.0, 100.0), (400.0, 200.0), false);
        assert_eq!(
            (visible_area(), editor.current_edits().unwrap().items.len()),
            (PixelRect { x: 10, y: 330, w: 40, h: 60 }, 1)
        );
    });
}

/// Measures the longest time that the window froze.
struct WindowFreezes(Rc<Cell<Duration>>);

impl WindowFreezes {
    fn watch() -> WindowFreezes {
        let longest_freeze = Rc::new(Cell::new(Duration::ZERO));
        let (weak, last_tick) = (Rc::downgrade(&longest_freeze), Cell::new(std::time::Instant::now()));
        glib::timeout_add_local_full(Duration::from_millis(5), glib::Priority::HIGH, move || {
            let Some(longest_freeze) = weak.upgrade() else { return glib::ControlFlow::Break };
            let time_since_tick = last_tick.replace(std::time::Instant::now()).elapsed();
            longest_freeze.set(longest_freeze.get().max(time_since_tick));
            glib::ControlFlow::Continue
        });
        WindowFreezes(longest_freeze)
    }

    #[track_caller]
    fn assert_no_long_freeze(&self, step: &str) {
        let longest_freeze = self.0.take();
        eprintln!("{step}: still for {longest_freeze:?} at most");
        assert!(longest_freeze < Duration::from_millis(150), "{step}: {longest_freeze:?}");
    }
}

/// A picture of 50 megapixels is read, cropped, covered and kept without the window standing still.
#[test]
fn window_edit_a_large_picture_keeps_the_window_alive() {
    let folder = TempDir::new("edit-large");
    let folder_path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let freezes = WindowFreezes::watch();
        let (editor, picture_path) = open_editor(app, &folder_path, (8660, 5774)).await;
        // (Making the picture for the test took its time.)
        freezes.0.take();
        let wait = async |ms: u64| glib::timeout_future(Duration::from_millis(ms)).await;
        wait(3000).await;
        freezes.assert_no_long_freeze("shown");
        editor.page.activate_action("edit.tool", Some(&"crop".to_variant())).unwrap();
        for i in 1..40 {
            let to = (4000.0 + 100.0 * f64::from(i), 3000.0 + 60.0 * f64::from(i));
            editor.drag((1000.0, 1000.0), to, false);
            editor.step_history(History::undo);
            wait(16).await;
        }
        editor.drag((1000.0, 1000.0), (7000.0, 5000.0), false);
        wait(1500).await;
        freezes.assert_no_long_freeze("cropped");
        editor.page.activate_action("edit.tool", Some(&"hide".to_variant())).unwrap();
        editor.drag((2000.0, 2000.0), (4000.0, 3000.0), false);
        wait(4000).await;
        freezes.assert_no_long_freeze("covered");
        editor.finish_editing();
        wait(1000).await;
        freezes.assert_no_long_freeze("kept");
        let saved_edits = library::edits_of(&editor.conn, &picture_path).unwrap().unwrap();
        let start = std::time::Instant::now();
        let finished_image =
            gio::spawn_blocking(move || edits::finished_image(&picture_path, &saved_edits)).await;
        eprintln!("the copy took {:?}", start.elapsed());
        assert_eq!(finished_image.unwrap().unwrap().dimensions(), (6000, 4000));
        freezes.assert_no_long_freeze("copied");
    });
}

/// The library is written to by something else, so that keeping the edits takes a while, and another
/// picture is opened meanwhile: that one's half-made edits stay as they are, and its page stays open.
#[test]
fn window_edit_kept_late_leaves_the_next_picture_alone() {
    let folder = TempDir::new("edit-late");
    let folder_path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let next_picture = folder_path.join("next.png");
        image::RgbImage::new(300, 200).save(&next_picture).unwrap();
        let (editor, first_picture) = open_editor(app, &folder_path, (300, 200)).await;
        editor.place_in_middle();
        let other_conn = library::open(&library::default_path()).unwrap();
        other_conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        editor.finish_editing();
        editor.navigation_view.pop(); // Escape, and Discard
        assert!(!editor.is_page_showing());
        // (Not `open_and_wait`, which waits for the edits.)
        for _ in 0..200 {
            if !editor.is_page_showing() && editor.open_picture.borrow().is_none() {
                editor.open(next_picture.clone());
            }
            if editor.current_edits().is_some() {
                break;
            }
            glib::timeout_future(Duration::from_millis(20)).await;
        }
        editor.place_in_middle();
        let half_made_edits = editor.current_edits().unwrap();
        assert!(editor.has_unfinished_edits());
        other_conn.execute_batch("COMMIT").unwrap();
        editor.organiser.wait_until_idle().await;
        assert!(library::edits_of(&editor.conn, &first_picture).unwrap().is_some(), "kept, as Done said");
        assert!(
            library::edits_of(&editor.conn, &next_picture).unwrap().is_none(),
            "nobody asked for these to be kept"
        );
        assert!(editor.is_page_showing() && editor.current_edits().as_ref() == Some(&half_made_edits));
        // And they can be, now.
        editor.finish_editing();
        editor.organiser.wait_until_idle().await;
        assert!(
            !editor.is_page_showing() && library::edits_of(&editor.conn, &next_picture).unwrap().is_some()
        );
    });
}

/// The library changes under the edit page (a rename or an Undo still going on, a backup put back): the
/// edits go where the picture is now, and Done keeps what is on screen.
#[test]
fn window_edit_page_follows_the_library() {
    let folder = TempDir::new("edit-follow");
    let folder_path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let (editor, old_path) = open_editor(app, &folder_path, (300, 200)).await;
        editor.place_in_middle();
        let edits_on_screen = editor.current_edits().unwrap();
        let new_path = folder_path.join("renamed.png");
        editor.organiser.rename_files(vec![(old_path.clone(), new_path.clone())], |organiser, batch| {
            organiser.report_copy_or_move("renamed", batch);
        });
        editor.organiser.wait_until_idle().await;
        editor.finish_editing();
        editor.organiser.wait_until_idle().await;
        let saved_edits = || library::edits_of(&editor.conn, &new_path).unwrap();
        let read_edits = |saved: &SavedEdits| Edits::from_saved(saved, (300, 200)).unwrap();
        assert_eq!(
            saved_edits().as_ref().map(read_edits).as_ref(),
            Some(&edits_on_screen),
            "with its new name"
        );
        assert!(!editor.is_page_showing());

        // Another set of edits comes from elsewhere while the page is open.
        editor.open_and_wait(&new_path).await;
        assert_eq!(editor.current_edits().as_ref(), Some(&edits_on_screen));
        editor.organiser.save_edits_without_toast(&new_path, None, |_, _| None);
        editor.organiser.wait_until_idle().await;
        assert!(saved_edits().is_none());
        editor.finish_editing();
        editor.organiser.wait_until_idle().await;
        assert_eq!(
            saved_edits().as_ref().map(read_edits),
            Some(edits_on_screen),
            "Done keeps what is on screen"
        );
    });
}

/// Every order of opening two pictures, editing, Done, leaving without Done, and a library that is slow
/// to write. The library then has, for each picture, the edits it had at its own Done, and those made
/// after that until its page went away.
#[test]
fn window_edit_no_way_keeps_edits_nobody_asked_for() {
    let folder = TempDir::new("edit-ways");
    let folder_path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        gtk::Settings::default().unwrap().set_gtk_enable_animations(false);
        let second_picture = folder_path.join("second.png");
        image::RgbImage::new(30, 20).save(&second_picture).unwrap();
        let (editor, first_picture) = open_editor(app, &folder_path, (30, 20)).await;
        let pictures = [first_picture, second_picture];
        let other_conn = library::open(&library::default_path()).unwrap();
        let wait_until = async |expectation: &str, is_met: &dyn Fn() -> bool| {
            let start = std::time::Instant::now();
            while !is_met() {
                assert!(start.elapsed().as_secs() < 20, "{expectation}");
                glib::timeout_future(Duration::from_millis(1)).await;
            }
        };
        // Another connection holds the library locked all the time, except in here.
        let let_library_write = async || {
            other_conn.execute_batch("COMMIT").unwrap();
            wait_until("the writing ends", &|| !editor.organiser.is_working()).await;
            other_conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        };
        let has_edits = |picture: &PathBuf| library::edits_of(&editor.conn, picture).unwrap().is_some();
        other_conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        let run_events = async |event_sequence: &[&str]| {
            let_library_write().await;
            if editor.is_page_showing() {
                editor.navigation_view.pop();
            }
            other_conn.execute_batch("DELETE FROM edits; COMMIT; BEGIN IMMEDIATE").unwrap();
            // Which of the two is open, what each is to have in the end, and whether the open one is kept.
            let (mut open_index, mut should_have_edits, mut is_kept_by_done) = (None, [false; 2], false);
            let is_edited = || !editor.current_edits().unwrap().is_empty();
            for event in event_sequence {
                match (*event, open_index) {
                    ("first" | "second", None) => {
                        let index = usize::from(*event == "second");
                        editor.open(pictures[index].clone());
                        if editor.organiser.busy_files().contains(&pictures[index]) {
                            // Its edits are on their way: the page waits for them.
                            glib::timeout_future(Duration::from_millis(20)).await;
                            assert!(editor.current_edits().is_none(), "{event_sequence:?}");
                            let_library_write().await;
                        }
                        wait_until("it is open", &|| editor.current_edits().is_some()).await;
                        (open_index, is_kept_by_done) = (Some(index), false);
                    }
                    ("edit", Some(_)) if !is_edited() => editor.add_item(Item::HiddenArea {
                        area: Rect { x: 0.0, y: 0.0, w: 5.0, h: 5.0 },
                        cover: Cover::Solid(Colour::BLACK),
                    }),
                    ("undo", Some(_)) => editor.step_history(History::undo),
                    ("done", Some(index)) => {
                        if !is_kept_by_done && editor.is_page_showing() {
                            should_have_edits[index] = is_edited();
                            is_kept_by_done = true;
                        }
                        editor.finish_editing();
                    }
                    ("leave", Some(_)) => assert!(editor.navigation_view.pop()),
                    ("written", _) => {
                        // What is made after Done, while the page is still there, is kept too.
                        if let (Some(index), true) = (open_index, is_kept_by_done) {
                            should_have_edits[index] = is_edited();
                        }
                        let_library_write().await;
                        assert_eq!(
                            [0, 1].map(|index| has_edits(&pictures[index])),
                            should_have_edits,
                            "{event_sequence:?}"
                        );
                    }
                    _ => {}
                }
                if !editor.is_page_showing() {
                    open_index = None;
                }
            }
            let page_state = editor.open_picture.borrow().as_ref().map(|open_picture| {
                (
                    !open_picture.library_edits.is_empty(),
                    open_picture.are_library_edits_outdated,
                    open_picture.history.can_undo(),
                    !open_picture.history.current().is_empty(),
                    open_picture.is_keeping_edits,
                )
            });
            (
                open_index,
                page_state,
                should_have_edits,
                [0, 1].map(|index| has_edits(&pictures[index])),
                editor.organiser.is_working(),
            )
        };
        let events = ["first", "second", "edit", "undo", "done", "leave", "written"];
        eprintln!("{} states", crate::testutil::explore_states_async(&events, run_events).await.len());
        other_conn.execute_batch("COMMIT").unwrap();
    });
}
