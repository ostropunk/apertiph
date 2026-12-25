//! The grid in a window of its own: what can't be told without GTK's own focus, menus and layout.
//! Needs a display and a home of its own: tests/grid.sh gives it both.

use super::*;
use crate::testutil::TempDir;

/// Long enough for GTK to lay out, and to move the focus. (With nobody looking at it, broadway makes
/// a frame a second.)
const A_MOMENT: Duration = Duration::from_millis(2500);

struct Opened {
    window: adw::ApplicationWindow,
    view: Rc<LibraryView>,
    paths: Vec<PathBuf>,
}

impl Opened {
    /// The library page with 40 pictures, `width` wide.
    async fn new(app: &adw::Application, folder: &Path, width: i32) -> Opened {
        let paths: Vec<PathBuf> = (0..40).map(|i| folder.join(format!("p{i:02}.png"))).collect();
        for p in &paths {
            image::RgbImage::new(30, 20).save(p).unwrap();
        }
        let db = crate::library::default_path();
        let conn = Rc::new(library::open(&db).unwrap());
        library::add_root(&conn, folder).unwrap();
        let toasts = adw::ToastOverlay::new();
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .default_width(width)
            .default_height(700)
            .content(&toasts)
            .build();
        let organiser = Organiser::new(conn.clone(), &window, &toasts);
        let view = LibraryView::new(&window, conn, &db, organiser);
        view.set_sort(library::Sort { by: library::SortBy::Name, reverse: false });
        let nav = adw::NavigationView::new();
        toasts.set_child(Some(&nav));
        nav.add(&view.page);
        window.present();
        // Its pictures are there, and on screen.
        for _ in 0..100 {
            glib::timeout_future(Duration::from_millis(100)).await;
            if view.is_in_sight(&paths[5]) {
                break;
            }
        }
        assert!(view.is_in_sight(&paths[5]), "the pictures are on screen");
        view.take_focus();
        glib::timeout_future(A_MOMENT).await;
        Opened { window, view, paths }
    }

    fn choose(&self, i: u32) {
        self.view.grid.grab_focus();
        self.view.grid.scroll_to(i, gtk::ListScrollFlags::FOCUS | gtk::ListScrollFlags::SELECT, None);
    }

    fn open_menu_on(&self, path: &Path) {
        let is_it = |i: &gtk::ListItem| i.item().and_then(|o| picture_of(&o)).is_some_and(|p| p.path == path);
        let item = self.view.cells.borrow().iter().filter_map(|c| c.upgrade()).find(is_it).unwrap();
        self.view.menu_on(&item, &item.child().and_downcast::<gtk::Box>().unwrap(), 20.0, 20.0);
    }

    async fn close_menu(&self) {
        let is_menu = |w: &gtk::Widget| w.is::<gtk::PopoverMenu>() && w.is_mapped();
        let menu = find(self.view.grid.upcast_ref(), &is_menu).and_downcast::<gtk::PopoverMenu>();
        menu.expect("an open menu").popdown();
        glib::timeout_future(A_MOMENT).await;
    }

    /// The pictures leave the library, as when another program took them away.
    fn take_away(&self, paths: &[PathBuf]) {
        library::mark_missing(&self.view.conn, paths).unwrap();
        self.view.refresh();
    }

    fn is_favourite(&self, path: &Path) -> bool {
        library::marks(&self.view.conn, path).unwrap().unwrap().favourite
    }
}

fn in_a_window(test: impl AsyncFnOnce(&adw::Application) + 'static) {
    gio::resources_register_include!("snaps.gresource").unwrap();
    let app = adw::Application::builder()
        .application_id("org.example.SnapsTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let test = Cell::new(Some(test));
    let is_done = Rc::new(Cell::new(false));
    let done = is_done.clone();
    app.connect_activate(move |app| {
        let (test, app, done) = (test.take().unwrap(), app.clone(), done.clone());
        let hold = app.hold();
        glib::spawn_future_local(async move {
            // Also when the test fails, which unwinds it.
            let _end = EndsWith(app.clone());
            test(&app).await;
            done.set(true);
            drop(hold);
        });
    });
    app.run_with_args::<&str>(&[]);
    assert!(is_done.get(), "see above");
}

struct EndsWith(adw::Application);

impl Drop for EndsWith {
    fn drop(&mut self) {
        self.0.quit();
    }
}

#[test]
fn actions_keep_to_their_pictures() {
    if std::env::var_os("SNAPS_TEST_WINDOW").is_none() {
        eprintln!("no display for tests (tests/grid.sh has one): skipped");
        return;
    }
    let folder = TempDir::new("grid");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let o = Opened::new(app, &path, 1200).await;
        let (view, paths) = (&o.view, &o.paths);
        let act = |name: &str| view.page.activate_action(&format!("pic.{name}"), None).unwrap();

        // A menu's action, while the menu is still in the grid.
        o.open_menu_on(&paths[3]);
        act("favourite");
        assert!(o.is_favourite(&paths[3]));
        o.close_menu().await;
        // The list changes under an open menu: its picture is still the one.
        o.open_menu_on(&paths[3]);
        o.take_away(&paths[..1]);
        glib::timeout_future(A_MOMENT).await;
        assert_eq!(view.target_paths(), Ok(vec![paths[3].clone()]));
        // It goes: what has its place, and gets the focus as the menu closes, isn't acted on.
        o.take_away(&paths[3..4]);
        glib::timeout_future(A_MOMENT).await;
        o.close_menu().await;
        assert!(view.focused_path().is_some());
        act("favourite");
        assert!(paths[4..].iter().all(|p| !o.is_favourite(p)));
        assert_eq!(view.target_paths(), Err(t!("marks.choose_first")));

        // Two chosen, and one of them goes: said first, then done for the one left.
        o.choose(4);
        view.grid_sel.select_item(5, false);
        let two = view.target_paths().unwrap();
        assert_eq!(two.len(), 2);
        o.take_away(&two[..1]);
        assert_eq!(view.target_paths(), Err(tn!("marks.part_left", 1, chosen = 2)));
        assert_eq!(view.target_paths(), Ok(two[1..].to_vec()));

        // Out of sight: scrolled to first.
        o.choose(4);
        glib::timeout_future(A_MOMENT).await;
        assert!(view.target_paths().is_ok());
        let down = view.grid.vadjustment().unwrap();
        down.set_value(down.upper());
        glib::timeout_future(A_MOMENT).await;
        assert!(view.target_paths().is_err());
        glib::timeout_future(A_MOMENT).await;
        assert_eq!(view.target_paths().map(|p| p.len()), Ok(1));
        o.window.destroy();

        // Large text in little room: the window's buttons are all there.
        gtk::Settings::default().unwrap().set_gtk_xft_dpi(2 * 96 * 1024);
        for width in [440, 700, 1000] {
            let o = Opened::new(app, &path, width).await;
            o.view.grid_sel.select_all();
            glib::timeout_future(A_MOMENT).await;
            let is_shown = |w: &gtk::Widget| w.is_mapped() && w.has_css_class("close");
            let close = find(o.window.upcast_ref(), &is_shown).expect("a Close button");
            let bounds = close.compute_bounds(&o.window).unwrap();
            let end = bounds.x() + bounds.width();
            assert!(end <= width as f32, "{width}: Close ends at {end}");
            assert_eq!(o.window.width(), width, "the window is as wide as it was asked to be");
            o.window.destroy();
        }
    });
}

fn find(widget: &gtk::Widget, is_it: &dyn Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
    if is_it(widget) {
        return Some(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        if let Some(found) = find(&c, is_it) {
            return Some(found);
        }
        child = c.next_sibling();
    }
    None
}
