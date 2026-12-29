//! The edit page in a window of its own (see `testutil::in_a_window`).

use super::*;
use crate::testutil::{TempDir, in_a_window};

/// The edit page, with a picture of `size` in the library open.
pub async fn open(app: &adw::Application, folder: &Path, size: (u32, u32)) -> (Rc<Editor>, PathBuf) {
    let path = folder.join("p.png");
    image::RgbImage::from_fn(size.0, size.1, |x, y| image::Rgb([x as u8, y as u8, 90])).save(&path).unwrap();
    let conn = Rc::new(library::open(&library::default_path()).unwrap());
    library::add_root(&conn, folder).unwrap();
    library::scan(&mut library::open(&library::default_path()).unwrap(), true).unwrap();
    let (toasts, nav) = (adw::ToastOverlay::new(), adw::NavigationView::new());
    toasts.set_child(Some(&nav));
    let window = adw::ApplicationWindow::builder().application(app).content(&toasts).build();
    let organiser = Organiser::new(
        conn.clone(),
        library::Writer::start(&library::TABLES, library::default_path()),
        &window,
        &toasts,
    );
    let editor = Editor::new(&window, &nav, conn, organiser);
    // As window.rs does.
    let weak = Rc::downgrade(&editor);
    nav.connect_popped(move |_, _| {
        if let Some(e) = weak.upgrade() {
            e.leave();
        }
    });
    nav.add(&adw::NavigationPage::builder().title(t!("library.pictures")).child(&adw::Bin::new()).build());
    window.set_default_size(900, 700);
    window.present();
    editor.open_to_the_end(&path).await;
    (editor, path)
}

/// What the edit page has of picture A must not touch picture B, opened after it.
#[test]
fn window_edit_nothing_goes_on_to_the_next_picture() {
    let folder = TempDir::new("edit-next");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let smaller = path.join("smaller.png");
        image::RgbImage::new(100, 80).save(&smaller).unwrap();
        let same_size = path.join("same.png");
        image::RgbImage::new(600, 400).save(&same_size).unwrap();
        let (e, first) = open(app, &path, (600, 400)).await;
        let choose = |what: &str, to: &str| {
            e.page.activate_action(&format!("edit.{what}"), Some(&to.to_variant())).unwrap();
        };
        // A: something hidden, a crop in a shape or moved by the keys last, then a drag under way.
        let leave_in_the_middle = |by_the_keys: bool| {
            choose("tool", "hide");
            choose("cover", "solid");
            e.drag((400.0, 300.0), (500.0, 350.0), false);
            choose("tool", "crop");
            e.drag((300.0, 200.0), (590.0, 390.0), false);
            choose("crop-shape", "4:3");
            if by_the_keys {
                e.nudge_crop(1.0, 0.0, false);
            }
            assert_eq!((e.nudging.get(), e.cut_from.get().is_some()), (by_the_keys, !by_the_keys));
            let (left, top, scale) = e.widgets.canvas.placement().unwrap();
            let at = |x: f64, y: f64| (left + x * scale, top + y * scale);
            let (x, y) = at(400.0, 300.0);
            *e.drag.borrow_mut() = e.drag_from(x, y, false);
            e.dragging.set(true);
            assert!(e.drag.borrow().is_some());
            crate::ui::ANNOUNCED.take();
            e.done();
        };
        for (next, by_the_keys) in
            [(&same_size, false), (&same_size, true), (&smaller, false), (&smaller, true)]
        {
            leave_in_the_middle(by_the_keys);
            e.open_to_the_end(next).await;
            let (w, h) = e.size().unwrap();
            let is_untouched = || {
                assert_eq!(e.now().unwrap(), Edits::new((w, h)), "{w}");
                assert!(!e.open.borrow().as_ref().unwrap().history.can_undo());
            };
            is_untouched();
            assert!(e.drag.borrow().is_none() && !e.dragging.get(), "no drag goes on");
            assert!(e.chosen.get().is_none() && e.writing.borrow().is_none());
            assert!(!e.nudging.get() && e.cut_from.get().is_none());
            let style = e.style.get();
            assert_eq!((style.tool, style.crop_shape), (Tool::Hide, CropShape::Free));
            assert!(style.solid, "how it looks stays");
            assert_eq!(e.spoken(), t!("edit.spoken_none"));
            let told = crate::ui::ANNOUNCED.take();
            assert!(!told.iter().any(|t| t.contains('×')), "nothing about the picture before: {told:?}");
            // A shape is cut from its own middle.
            choose("tool", "crop");
            choose("crop-shape", "1:1");
            assert_eq!(e.now().unwrap().shown(), Area { x: (w - h) / 2, y: 0, w: h, h });
            e.step(History::undo);
            // Its first move by the keys is a step of its own.
            choose("tool", "crop");
            e.nudge_crop(-10.0, 0.0, true);
            assert!(e.open.borrow().as_ref().unwrap().history.can_undo(), "{w}: can be undone");
            e.step(History::undo);
            is_untouched();
            e.done();
            // The one before again, with all of it.
            e.open_to_the_end(&first).await;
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
        let (editor, _) = open(app, &folder_path, (300, 200)).await;
        let o = &editor.organiser;
        let path = folder_path.join("large.bmp");
        let mut picture = image::RgbImage::from_pixel(300, 200, image::Rgb([90, 60, 30]));
        picture.save(&path).unwrap();
        library::scan(&mut library::open(&library::default_path()).unwrap(), true).unwrap();
        let is_outdated = async |editor: &Rc<Editor>| {
            editor.nav.pop();
            editor.open_to_the_end(&path).await;
            editor.open.borrow().as_ref().unwrap().outdated
        };
        let turned = async || {
            o.turn(vec![path.clone()], 1, None);
            let (done, wait) = async_channel::bounded(1);
            o.when_turned(&path, move || done.try_send(()).unwrap());
            wait.recv().await.unwrap();
        };

        // As the edit page keeps them.
        editor.nav.pop();
        editor.open_to_the_end(&path).await;
        editor.put();
        editor.done();
        turned().await;
        assert!(!is_outdated(&editor).await, "turned by Apertiph");
        let edits = || library::edits(&editor.conn, &path).unwrap().unwrap();
        assert!(edits().are_made_on(&library::whole_fingerprint_now(&path)));
        // From before all of the file was looked at: turned with it too.
        let short = library::fingerprint_now(&path);
        library::set_edits(&editor.conn, &path, Some(&SavedEdits { fingerprint: short, ..edits() })).unwrap();
        turned().await;
        assert!(!is_outdated(&editor).await, "older edits, turned");

        picture = image::open(&path).unwrap().into_rgb8();
        let ends = library::fingerprint_now(&path);
        picture.put_pixel(150, 100, image::Rgb([200, 200, 0]));
        picture.save(&path).unwrap();
        assert_eq!(library::fingerprint_now(&path), ends);
        assert!(is_outdated(&editor).await, "changed in the middle");
        turned().await;
        assert!(is_outdated(&editor).await, "and turned after that");
    });
}

/// Save a Copy of a picture with more colours than sRGB: right without a profile.
#[test]
fn window_edit_copy_of_wide_colours_looks_right() {
    use crate::testutil::{is_near, wide_pictures};
    let folder = TempDir::new("edit-colours");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let outside = TempDir::new("edit-colours-outside");
        let (e, _) = open(app, &path, (300, 200)).await;
        for wide in wide_pictures(outside.path()) {
            e.nav.pop();
            e.open_to_the_end(&wide).await;
            let copy = wide.with_extension("copy.png");
            {
                let open = e.open.borrow();
                let o = open.as_ref().unwrap();
                save_drawn((*o.original).clone(), o.colours.clone(), o.history.now(), &copy).unwrap();
            }
            let red = image::open(&copy).unwrap().into_rgba8().get_pixel(5, 5).0;
            assert!(is_near(red, [255, 0, 0, 255], 8), "{wide:?}: {red:?}");
        }
    });
}

/// In little room the bars take more lines, also with large text: nothing is cut off, and the window
/// needn't grow.
#[test]
fn window_edit_page_fits_in_little_room() {
    let folder = TempDir::new("edit-room");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let outside = TempDir::new("edit-room-outside");
        let not_in_library = outside.path().join("o.png");
        image::RgbImage::new(300, 200).save(&not_in_library).unwrap();
        for text_size in [1, 2] {
            gtk::Settings::default().unwrap().set_gtk_xft_dpi(text_size * 96 * 1024);
            let (e, _) = open(app, &path, (300, 200)).await;
            e.window.set_default_size(440, 700);
            for is_in_library in [true, false] {
                if !is_in_library {
                    e.nav.pop();
                    e.open_to_the_end(&not_in_library).await;
                    e.put(); // something hidden: there is a copy to save
                }
                // (Some frames, of a second each.)
                glib::timeout_future(Duration::from_millis(4000)).await;
                assert_eq!(e.window.width(), 440, "the window is as wide as it was asked to be");
                let sized = e.page.child().and_downcast::<adw::BreakpointBin>().unwrap();
                for (tool, _) in tools::TOOLS {
                    e.page.activate_action(&format!("edit.{tool}"), None).unwrap();
                    let (least, ..) = sized.child().unwrap().measure(gtk::Orientation::Horizontal, -1);
                    assert!(least <= 440, "{text_size} {tool}: {least}");
                }
                // One of each, and both are reached by the keys.
                let shown = |action: &str| {
                    let mut buttons = vec![];
                    find_all(e.page.upcast_ref(), &mut |w| {
                        let is_it = w.downcast_ref::<gtk::Button>().and_then(|b| b.action_name());
                        if w.is_mapped() && is_it.as_deref() == Some(action) {
                            buttons.push(w.clone());
                        }
                    });
                    buttons
                };
                let finish = if is_in_library { "edit.done" } else { "edit.save-copy" };
                for action in ["edit.leave", finish] {
                    let buttons = shown(action);
                    assert_eq!(buttons.len(), 1, "{text_size} {action}");
                    assert!(buttons[0].grab_focus());
                    let bounds = buttons[0].compute_bounds(&e.window).unwrap();
                    assert!(bounds.x() >= 0.0 && bounds.x() + bounds.width() <= 440.0, "{action}");
                }
            }
            // With room again, the focus isn't left on a button that is gone.
            e.window.set_default_size(1200, 700);
            glib::timeout_future(Duration::from_millis(4000)).await;
            let focus = gtk::prelude::GtkWindowExt::focus(&e.window);
            assert!(focus.is_some_and(|f| f.is_mapped()), "{text_size}");
            e.window.destroy();
        }
    });
}

/// The window gets narrower and wider under a tiling desktop: the focus stays on what it was on, never
/// goes from Cancel to a button that keeps the changes.
#[test]
fn window_edit_focus_stays_when_the_line_changes() {
    let folder = TempDir::new("edit-focus");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let outside = TempDir::new("edit-focus-outside");
        let not_in_library = outside.path().join("o.png");
        image::RgbImage::new(300, 200).save(&not_in_library).unwrap();
        gtk::Settings::default().unwrap().set_gtk_xft_dpi(2 * 96 * 1024);
        let (e, _) = open(app, &path, (300, 200)).await;
        let focus = || gtk::prelude::GtkWindowExt::focus(&e.window).expect("a focus");
        let action = || focus().downcast_ref::<gtk::Button>().and_then(|b| b.action_name());
        let button = |action: &str| {
            let mut found = None;
            find_all(e.page.upcast_ref(), &mut |w| {
                let is_it = w.downcast_ref::<gtk::Button>().and_then(|b| b.action_name());
                if w.is_mapped() && is_it.as_deref() == Some(action) {
                    found = Some(w.clone());
                }
            });
            found.expect("the button")
        };
        // (Some frames, of a second each.)
        let resize = async |width: i32| {
            e.window.set_default_size(width, 700);
            glib::timeout_future(Duration::from_millis(3000)).await;
            assert_eq!(e.window.width(), width);
        };
        for finish in ["edit.done", "edit.save-copy"] {
            if finish == "edit.save-copy" {
                e.nav.pop();
                e.open_to_the_end(&not_in_library).await;
                e.put();
            }
            for name in ["edit.leave", finish] {
                resize(1020).await;
                assert!(button(name).grab_focus());
                for width in [440, 1020] {
                    let before = focus();
                    resize(width).await;
                    assert_eq!(action().as_deref(), Some(name), "{width}");
                    assert!(focus().is_mapped() && focus() != before, "the one in the other line");
                }
            }
            // On something else, it stays there.
            e.widgets.canvas.grab_focus();
            resize(440).await;
            assert!(e.widgets.canvas.is_focus());
        }

        // While something is written, it goes on, or ends as when the focus leaves it.
        resize(1020).await;
        let (at, text) = (Point::new(150.0, 100.0), "ab".to_string());
        e.write(None, Item::Text { at, text, size: 20.0, colour: Colour::BLUE, turns: 0 });
        resize(440).await;
        assert!(focus().is_mapped() && action().is_none(), "{:?}", focus());
        e.finish_writing();
        e.step(History::undo);

        // Nothing to save any more: the header has room for the rest again, and the button is gone.
        gtk::Settings::default().unwrap().set_gtk_xft_dpi(96 * 1024);
        resize(470).await;
        assert!(button("edit.leave").grab_focus());
        e.step(History::undo);
        glib::timeout_future(Duration::from_millis(3000)).await;
        assert!(!e.actions.is_action_enabled("save-copy"));
        assert_eq!(action().as_deref(), Some("edit.leave"));
        e.step(History::redo);
        glib::timeout_future(Duration::from_millis(3000)).await;
        assert_eq!(action().as_deref(), Some("edit.leave"));
        for width in [470, 1020] {
            resize(width).await;
            assert!(button("edit.save-copy").grab_focus());
            e.step(History::undo);
            glib::timeout_future(Duration::from_millis(3000)).await;
            assert!(e.widgets.canvas.is_focus(), "{width}");
            e.step(History::redo);
        }
    });
}

/// Every widget in `widget`, and itself.
fn find_all(widget: &gtk::Widget, found: &mut dyn FnMut(&gtk::Widget)) {
    found(widget);
    let mut child = widget.first_child();
    while let Some(c) = child {
        find_all(&c, found);
        child = c.next_sibling();
    }
}

impl Editor {
    /// Opens a picture and waits until it shows.
    async fn open_to_the_end(self: &Rc<Self>, path: &Path) {
        // The one before may still be on its way out.
        self.organiser.all_done().await;
        for _ in 0..500 {
            if !self.showing() && self.open.borrow().is_none() {
                self.open(path.to_path_buf());
            }
            if self.widgets.canvas.width() > 100 && self.now().is_some() {
                break;
            }
            glib::timeout_future(Duration::from_millis(20)).await;
        }
        let shows = self.open.borrow().as_ref().map(|o| o.path.clone());
        assert_eq!(shows.as_deref(), Some(path), "the picture is open");
    }

    /// Drags from one point of the picture to another, as the pointer or a finger does.
    fn drag(self: &Rc<Self>, from: (f64, f64), to: (f64, f64), is_touch: bool) {
        let (left, top, scale) = self.widgets.canvas.placement().unwrap();
        let mut drag = self.drag_from(left + from.0 * scale, top + from.1 * scale, is_touch).unwrap();
        let way =
            input::Way { to: Point::new(to.0, to.1), by: (to.0 - from.0, to.1 - from.1), scale, even: false };
        self.preview_drag(&mut drag, &way);
        self.end_drag(drag, &way);
    }
}

#[test]
fn window_edit_crop_is_dragged() {
    let folder = TempDir::new("edit-crop");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let (e, _) = open(app, &path, (600, 400)).await;
        let choose = |what: &str, to: &str| {
            e.page.activate_action(&format!("edit.{what}"), Some(&to.to_variant())).unwrap();
        };
        let crop = || e.now().unwrap().shown();
        choose("tool", "crop");
        // All of it: a drag from inside makes a new one, its own corners size it.
        e.drag((100.0, 100.0), (400.0, 300.0), false);
        assert_eq!(crop(), Area { x: 100, y: 100, w: 300, h: 200 });
        e.drag((400.0, 300.0), (500.0, 350.0), false);
        assert_eq!(crop(), Area { x: 100, y: 100, w: 400, h: 250 });
        e.drag((300.0, 200.0), (900.0, 190.0), false);
        assert_eq!(crop(), Area { x: 200, y: 90, w: 400, h: 250 });
        // A finger that is 20 of the screen's pixels off takes the corner too, a pointer doesn't.
        let off = 20.0 / e.widgets.canvas.placement().unwrap().2;
        e.drag((200.0 + off, 90.0 + off), (100.0 + off, 40.0 + off), true);
        assert_eq!(crop(), Area { x: 100, y: 40, w: 500, h: 300 });
        e.drag((100.0 + off, 40.0 + off), (90.0 + off, 40.0 + off), false);
        assert_eq!(crop(), Area { x: 90, y: 40, w: 500, h: 300 }, "moved");
        // The shapes are cut from what was dragged, not from each other.
        choose("crop-shape", "1:1");
        assert_eq!(crop(), Area { x: 190, y: 40, w: 300, h: 300 });
        choose("crop-shape", "16:9");
        assert_eq!(crop(), Area { x: 90, y: 49, w: 500, h: 281 });
        // Outside it, a new one; standing if dragged so.
        choose("crop-shape", "3:2");
        e.drag((10.0, 390.0), (30.0, 330.0), false);
        assert_eq!(crop(), Area { x: 10, y: 330, w: 40, h: 60 });
        // Drawn on what it takes away, or hidden there, nothing changes in it.
        choose("tool", "hide");
        e.drag((300.0, 100.0), (400.0, 200.0), false);
        assert_eq!((crop(), e.now().unwrap().items.len()), (Area { x: 10, y: 330, w: 40, h: 60 }, 1));
    });
}

/// The longest the window stood still since `watch`.
struct Stillness(Rc<Cell<Duration>>);

impl Stillness {
    fn watch() -> Stillness {
        let longest = Rc::new(Cell::new(Duration::ZERO));
        let (weak, last) = (Rc::downgrade(&longest), Cell::new(std::time::Instant::now()));
        glib::timeout_add_local_full(Duration::from_millis(5), glib::Priority::HIGH, move || {
            let Some(longest) = weak.upgrade() else { return glib::ControlFlow::Break };
            let since = last.replace(std::time::Instant::now()).elapsed();
            longest.set(longest.get().max(since));
            glib::ControlFlow::Continue
        });
        Stillness(longest)
    }

    #[track_caller]
    fn assert_short(&self, what: &str) {
        let longest = self.0.take();
        eprintln!("{what}: still for {longest:?} at most");
        assert!(longest < Duration::from_millis(150), "{what}: {longest:?}");
    }
}

/// A picture of 50 megapixels is read, cropped, covered and kept without the window standing still.
#[test]
fn window_edit_a_large_picture_keeps_the_window_alive() {
    let folder = TempDir::new("edit-large");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let still = Stillness::watch();
        let (e, picture) = open(app, &path, (8660, 5774)).await;
        // (Making the picture for the test took its time.)
        still.0.take();
        let rest = async |ms: u64| glib::timeout_future(Duration::from_millis(ms)).await;
        rest(3000).await;
        still.assert_short("shown");
        e.page.activate_action("edit.tool", Some(&"crop".to_variant())).unwrap();
        for i in 1..40 {
            let to = (4000.0 + 100.0 * f64::from(i), 3000.0 + 60.0 * f64::from(i));
            e.drag((1000.0, 1000.0), to, false);
            e.step(History::undo);
            rest(16).await;
        }
        e.drag((1000.0, 1000.0), (7000.0, 5000.0), false);
        rest(1500).await;
        still.assert_short("cropped");
        e.page.activate_action("edit.tool", Some(&"hide".to_variant())).unwrap();
        e.drag((2000.0, 2000.0), (4000.0, 3000.0), false);
        rest(4000).await;
        still.assert_short("covered");
        e.done();
        rest(1000).await;
        still.assert_short("kept");
        let saved = library::edits(&e.conn, &picture).unwrap().unwrap();
        let start = std::time::Instant::now();
        let finished = gio::spawn_blocking(move || edits::finished_picture(&picture, &saved)).await;
        eprintln!("the copy took {:?}", start.elapsed());
        assert_eq!(finished.unwrap().unwrap().dimensions(), (6000, 4000));
        still.assert_short("copied");
    });
}

/// The library is written to by something else, so that keeping the edits takes a while, and another
/// picture is opened meanwhile: that one's half-made edits stay as they are, and its page stays open.
#[test]
fn window_edit_kept_late_leaves_the_next_picture_alone() {
    let folder = TempDir::new("edit-late");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let next = path.join("next.png");
        image::RgbImage::new(300, 200).save(&next).unwrap();
        let (e, first) = open(app, &path, (300, 200)).await;
        e.put();
        let other = library::open(&library::default_path()).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        e.done();
        e.nav.pop(); // Escape, and Discard
        assert!(!e.showing());
        // (Not `open_to_the_end`, which waits for the edits.)
        for _ in 0..200 {
            if !e.showing() && e.open.borrow().is_none() {
                e.open(next.clone());
            }
            if e.now().is_some() {
                break;
            }
            glib::timeout_future(Duration::from_millis(20)).await;
        }
        e.put();
        let half_made = e.now().unwrap();
        assert!(e.unfinished());
        other.execute_batch("COMMIT").unwrap();
        e.organiser.all_done().await;
        assert!(library::edits(&e.conn, &first).unwrap().is_some(), "kept, as Done said");
        assert!(library::edits(&e.conn, &next).unwrap().is_none(), "nobody asked for these to be kept");
        assert!(e.showing() && e.now().as_ref() == Some(&half_made));
        // And they can be, now.
        e.done();
        e.organiser.all_done().await;
        assert!(!e.showing() && library::edits(&e.conn, &next).unwrap().is_some());
    });
}

/// The library changes under the edit page (a rename or an Undo still going on, a backup put back): the
/// edits go where the picture is now, and Done keeps what is on screen.
#[test]
fn window_edit_page_follows_the_library() {
    let folder = TempDir::new("edit-follow");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let (e, first) = open(app, &path, (300, 200)).await;
        e.put();
        let on_screen = e.now().unwrap();
        let renamed = path.join("renamed.png");
        e.organiser.rename_files(vec![(first.clone(), renamed.clone())], |o, batch| {
            o.files_placed("renamed", batch);
        });
        e.organiser.all_done().await;
        e.done();
        e.organiser.all_done().await;
        let saved = || library::edits(&e.conn, &renamed).unwrap();
        let read = |saved: &SavedEdits| Edits::read(saved, (300, 200)).unwrap();
        assert_eq!(saved().as_ref().map(read).as_ref(), Some(&on_screen), "with its new name");
        assert!(!e.showing());

        // Another set of edits comes from elsewhere while the page is open.
        e.open_to_the_end(&renamed).await;
        assert_eq!(e.now().as_ref(), Some(&on_screen));
        e.organiser.set_edits(&renamed, None, |_, _| None);
        e.organiser.all_done().await;
        assert!(saved().is_none());
        e.done();
        e.organiser.all_done().await;
        assert_eq!(saved().as_ref().map(read), Some(on_screen), "Done keeps what is on screen");
    });
}

/// Every order of opening two pictures, editing, Done, leaving without, and the library being slow to
/// write: each picture has the edits it had at its own Done, and those made until its page went.
#[test]
fn window_edit_no_way_keeps_edits_nobody_asked_for() {
    let folder = TempDir::new("edit-ways");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        gtk::Settings::default().unwrap().set_gtk_enable_animations(false);
        let second = path.join("second.png");
        image::RgbImage::new(30, 20).save(&second).unwrap();
        let (e, first) = open(app, &path, (30, 20)).await;
        let pictures = [first, second];
        let writing = library::open(&library::default_path()).unwrap();
        let until = async |what: &str, is_so: &dyn Fn() -> bool| {
            let start = std::time::Instant::now();
            while !is_so() {
                assert!(start.elapsed().as_secs() < 20, "{what}");
                glib::timeout_future(Duration::from_millis(1)).await;
            }
        };
        // The library is written to by something else all the time but here.
        let let_it_write = async || {
            writing.execute_batch("COMMIT").unwrap();
            until("the writing ends", &|| !e.organiser.is_working()).await;
            writing.execute_batch("BEGIN IMMEDIATE").unwrap();
        };
        let has_edits = |p: &PathBuf| library::edits(&e.conn, p).unwrap().is_some();
        writing.execute_batch("BEGIN IMMEDIATE").unwrap();
        let run = async |way: &[&str]| {
            let_it_write().await;
            if e.showing() {
                e.nav.pop();
            }
            writing.execute_batch("DELETE FROM edits; COMMIT; BEGIN IMMEDIATE").unwrap();
            // Which of the two is open, what each is to have in the end, and whether the open one is kept.
            let (mut open, mut wanted, mut is_kept) = (None, [false; 2], false);
            let is_edited = || !e.now().unwrap().is_empty();
            for event in way {
                match (*event, open) {
                    ("first" | "second", None) => {
                        let i = usize::from(*event == "second");
                        e.open(pictures[i].clone());
                        if e.organiser.being_turned().contains(&pictures[i]) {
                            // Its edits are on their way: the page waits for them.
                            glib::timeout_future(Duration::from_millis(20)).await;
                            assert!(e.now().is_none(), "{way:?}");
                            let_it_write().await;
                        }
                        until("it is open", &|| e.now().is_some()).await;
                        (open, is_kept) = (Some(i), false);
                    }
                    ("edit", Some(_)) if !is_edited() => e.push(Item::Hide {
                        area: Rect { x: 0.0, y: 0.0, w: 5.0, h: 5.0 },
                        cover: Cover::Solid(Colour::BLACK),
                    }),
                    ("undo", Some(_)) => e.step(History::undo),
                    ("done", Some(i)) => {
                        if !is_kept && e.showing() {
                            wanted[i] = is_edited();
                            is_kept = true;
                        }
                        e.done();
                    }
                    ("leave", Some(_)) => assert!(e.nav.pop()),
                    ("written", _) => {
                        // What is made after Done, while the page is still there, is kept too.
                        if let (Some(i), true) = (open, is_kept) {
                            wanted[i] = is_edited();
                        }
                        let_it_write().await;
                        assert_eq!([0, 1].map(|i| has_edits(&pictures[i])), wanted, "{way:?}");
                    }
                    _ => {}
                }
                if !e.showing() {
                    open = None;
                }
            }
            let now = e.open.borrow().as_ref().map(|o| {
                (!o.kept.is_empty(), o.outdated, o.history.can_undo(), !o.history.now().is_empty(), o.keeping)
            });
            (open, now, wanted, [0, 1].map(|i| has_edits(&pictures[i])), e.organiser.is_working())
        };
        let events = ["first", "second", "edit", "undo", "done", "leave", "written"];
        eprintln!("{} states", crate::testutil::explore_slowly(&events, run).await.len());
        writing.execute_batch("COMMIT").unwrap();
    });
}
