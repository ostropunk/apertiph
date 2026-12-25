//! The grid in a window of its own: what can't be told without GTK's own focus, menus and layout.
//! Needs a display and a home of its own: tests/grid.sh gives it both.

use super::*;
use crate::testutil::{TempDir, find, in_a_window};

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
            if view.pictures_in_sight().contains(&paths[5]) {
                break;
            }
        }
        assert!(view.pictures_in_sight().contains(&paths[5]), "the pictures are on screen");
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

    /// The choice and the focus are on this picture alone, and actions are for it.
    #[track_caller]
    fn assert_all_on(&self, path: &Path) {
        assert_eq!(self.view.selected_paths(), [path]);
        assert_eq!(self.view.focused_path().as_deref(), Some(path));
        assert_eq!(self.view.target_paths(), Ok(vec![path.to_path_buf()]));
    }

    fn act(&self, name: &str) {
        self.view.page.activate_action(&format!("pic.{name}"), None).unwrap();
    }

    /// Presses a button by its text, and waits for what it does.
    async fn press(&self, label: &str) {
        let is_it = |w: &gtk::Widget| {
            w.is_mapped()
                && w.downcast_ref::<gtk::Button>().is_some_and(|b| b.label().as_deref() == Some(label))
        };
        let button = find(self.window.upcast_ref(), &is_it).and_downcast::<gtk::Button>();
        button.unwrap_or_else(|| panic!("a button “{label}”")).emit_clicked();
        glib::timeout_future(A_MOMENT).await;
    }

    async fn delete(&self) {
        self.act("trash");
        glib::timeout_future(A_MOMENT).await;
        self.press(&t!("menu.trash")).await;
    }

    async fn undo(&self) {
        self.act("undo");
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

#[test]
fn window_grid_actions_keep_to_their_pictures() {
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

        // The same with the others in another order: the focus comes back to a cell that has any of
        // them now.
        let order = |reverse| library::Sort { by: library::SortBy::Name, reverse };
        o.open_menu_on(&paths[8]);
        library::mark_missing(&view.conn, &paths[8..9]).unwrap();
        view.set_sort(order(true));
        glib::timeout_future(A_MOMENT).await;
        o.close_menu().await;
        assert_eq!(view.target_paths(), Err(t!("marks.choose_first")));
        assert_eq!(view.focused_path().as_deref(), view.target.borrow().focus());
        view.set_sort(order(false));
        glib::timeout_future(A_MOMENT).await;

        // Two chosen, and one of them goes: said first, then done for the one left.
        o.choose(4);
        view.grid_sel.select_item(5, false);
        let two = view.target_paths().unwrap();
        assert_eq!(two.len(), 2);
        o.take_away(&two[..1]);
        assert_eq!(view.target_paths(), Err(tn!("marks.part_left", 1, chosen = 2)));
        assert_eq!(view.target_paths(), Ok(two[1..].to_vec()));

        // The same when the others come in another order.
        o.choose(6);
        view.grid_sel.select_item(7, false);
        let two = view.target_paths().unwrap();
        library::mark_missing(&view.conn, &two[..1]).unwrap();
        view.set_sort(order(true));
        glib::timeout_future(A_MOMENT).await;
        assert_eq!(view.target_paths(), Err(tn!("marks.part_left", 1, chosen = 2)));
        view.set_sort(order(false));
        glib::timeout_future(A_MOMENT).await;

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

#[test]
fn window_grid_choice_and_focus_stay_together() {
    let folder = TempDir::new("grid");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let o = Opened::new(app, &path, 1200).await;
        let (view, paths) = (&o.view, &o.paths);

        // After Delete the next picture; Undo, back to the one restored.
        o.choose(3);
        o.delete().await;
        assert!(!paths[3].exists());
        o.assert_all_on(&paths[4]);
        o.choose(4); // (p05)
        o.delete().await;
        o.assert_all_on(&paths[6]);
        o.undo().await;
        o.assert_all_on(&paths[5]);
        o.undo().await;
        o.assert_all_on(&paths[3]);
        // Asked, and not wanted.
        o.act("trash");
        glib::timeout_future(A_MOMENT).await;
        o.press(&t!("common.cancel")).await;
        o.assert_all_on(&paths[3]);
        // The last one: the one before.
        o.choose(39);
        glib::timeout_future(A_MOMENT).await;
        o.delete().await;
        o.assert_all_on(&paths[38]);
        o.undo().await;

        // One goes, and the user chooses the one that got the focus, which doesn't move then. The
        // first comes back: the focus stays.
        o.choose(3);
        glib::timeout_future(A_MOMENT).await;
        o.take_away(&paths[3..4]);
        glib::timeout_future(A_MOMENT).await;
        assert_eq!(view.focused_path().as_ref(), Some(&paths[4]));
        assert_eq!(view.target_paths(), Err(t!("marks.choose_first")));
        view.grid_sel.select_item(3, true);
        glib::timeout_future(A_MOMENT).await;
        library::came_back(&view.conn, &paths[3..4]).unwrap();
        view.refresh();
        glib::timeout_future(A_MOMENT).await;
        o.assert_all_on(&paths[4]);

        // A single choice made without the focus (the rubber band): that comes along.
        view.grid_sel.select_item(7, true);
        glib::timeout_future(A_MOMENT).await;
        o.assert_all_on(&paths[7]);
        // The focus alone (Ctrl and an arrow): nothing is done.
        view.grid.scroll_to(8, gtk::ListScrollFlags::FOCUS, None);
        glib::timeout_future(A_MOMENT).await;
        assert!(view.target_paths().is_err() && view.target_paths().is_err());

        // Another order: they stay on their picture, wherever it is now.
        o.choose(7);
        view.set_sort(library::Sort { by: library::SortBy::Name, reverse: true });
        glib::timeout_future(A_MOMENT).await;
        o.assert_all_on(&paths[7]);
        view.set_sort(library::Sort { by: library::SortBy::Name, reverse: false });
        glib::timeout_future(A_MOMENT).await;
        // Another place, with the same pictures: nothing is chosen, and the first has the focus.
        view.grid_sel.select_item(8, false);
        view.show_folder(&path).unwrap();
        glib::timeout_future(A_MOMENT).await;
        assert!(view.selected_paths().is_empty());
        assert_eq!(view.target_paths(), Ok(vec![paths[0].clone()]));
        // The same place read again.
        o.choose(7);
        view.show_folder(&path).unwrap();
        glib::timeout_future(A_MOMENT).await;
        o.assert_all_on(&paths[7]);
        o.window.destroy();
    });
}

#[test]
fn window_grid_in_little_room() {
    let folder = TempDir::new("grid");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let o = Opened::new(app, &path, 500).await;
        let (view, paths) = (&o.view, &o.paths);
        assert!(view.split.is_collapsed());
        assert_eq!(view.focused_path().as_ref(), Some(&paths[0]), "the focus at the start");
        o.choose(2);
        view.split.set_show_content(false);
        glib::timeout_future(A_MOMENT).await;
        let is_shown = |class: &'static str| {
            let is_it = move |w: &gtk::Widget| w.is_mapped() && w.has_css_class(class);
            find(o.window.upcast_ref(), &is_it).is_some()
        };
        let is_tabs = |w: &gtk::Widget| w.is_mapped() && w.is::<adw::ViewSwitcher>();
        assert!(is_shown("close") && find(o.window.upcast_ref(), &is_tabs).is_some());
        // An action from there shows its picture first.
        assert_eq!(view.target_paths(), Err(t!("marks.wasnt_in_sight", name = "p02.png")));
        glib::timeout_future(A_MOMENT).await;
        o.assert_all_on(&paths[2]);

        // The focus stays in the sidebar when there is room for both, and that side shows when
        // there no longer is.
        let is_in_sidebar = || {
            let focus = gtk::prelude::GtkWindowExt::focus(&o.window);
            focus.is_some_and(|f| f.is_ancestor(&view.sidebar_list))
        };
        view.split.set_show_content(false);
        glib::timeout_future(A_MOMENT).await;
        assert!(is_in_sidebar());
        for width in [1200, 500] {
            o.window.set_default_size(width, 700);
            // (Some frames, of a second each.)
            glib::timeout_future(4 * A_MOMENT).await;
            assert_eq!(view.split.is_collapsed(), width == 500);
            assert!(is_in_sidebar(), "{width}");
        }
        assert!(!view.split.shows_content());
        // Once the user is in the grid, that is the side that shows.
        o.window.set_default_size(1200, 700);
        glib::timeout_future(4 * A_MOMENT).await;
        o.choose(2);
        glib::timeout_future(A_MOMENT).await;
        o.window.set_default_size(500, 700);
        glib::timeout_future(4 * A_MOMENT).await;
        assert!(view.split.shows_content());
        o.assert_all_on(&paths[2]);
        // A sidebar with nothing in it isn't shown alone.
        view.split.set_show_content(false);
        glib::timeout_future(A_MOMENT).await;
        view.tabs.set_visible_child_name(Tab::Albums.key());
        glib::timeout_future(A_MOMENT).await;
        assert!(view.split.shows_content() && !view.content_page.can_pop());
        o.window.destroy();
    });
}

/// A folder is added, and the user goes on working while it is read: the choice stays.
#[test]
fn window_grid_choice_made_during_a_scan_stays() {
    let folder = TempDir::new("grid");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let (first, second) = (path.join("first"), path.join("second"));
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        for i in 0..5 {
            image::RgbImage::new(30, 20).save(second.join(format!("q{i}.png"))).unwrap();
        }
        let o = Opened::new(app, &first, 1200).await;
        let (view, paths) = (&o.view, &o.paths);
        // From a sub-folder's place, so that it is another one that comes.
        let has_second = || library::folder_node(&view.conn, &second).unwrap().is_some_and(|n| n.count == 5);
        view.set_sort(library::Sort { by: library::SortBy::Name, reverse: true });
        view.show_view(View::Recent, "Recent".into());
        glib::timeout_future(A_MOMENT).await;
        view.add_root(second.clone());
        assert_eq!(view.current.borrow().0, View::All);
        view.grid_sel.select_item(view.place_in_grid(&paths[37]).unwrap(), true);
        for _ in 0..100 {
            glib::timeout_future(Duration::from_millis(100)).await;
            if has_second() && view.pictures.n_items() == 45 {
                break;
            }
        }
        assert_eq!(view.pictures.n_items(), 45, "the new ones are there");
        glib::timeout_future(A_MOMENT).await;
        o.assert_all_on(&paths[37]);

        // Removed: the place shown goes, and in the one that comes instead nothing is acted on.
        view.show_folder(&second).unwrap();
        glib::timeout_future(A_MOMENT).await;
        o.choose(2);
        view.confirm_remove();
        glib::timeout_future(A_MOMENT).await;
        o.press(&t!("library.remove")).await;
        for _ in 0..50 {
            glib::timeout_future(Duration::from_millis(100)).await;
            if view.pictures.n_items() == 40 {
                break;
            }
        }
        assert_eq!(view.current.borrow().0, View::Folder(first.clone()));
        assert_eq!(view.target_paths(), Err(t!("marks.choose_first")));
        o.choose(7);
        glib::timeout_future(A_MOMENT).await;
        let seventh = view.selected_paths();
        o.assert_all_on(&seventh[0]);
        o.window.destroy();
    });
}
