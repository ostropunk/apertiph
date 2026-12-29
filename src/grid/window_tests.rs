//! The grid in a window of its own: what can't be told without GTK's own focus, menus and layout.
//! Needs a display and a home of its own: tests/grid.sh gives it both.

use super::*;
use crate::testutil::{TempDir, find, in_a_window};

/// Long enough for GTK to lay out, and to move the focus. (With nobody looking at it, broadway makes
/// a frame a second.)
const A_MOMENT: Duration = Duration::from_millis(2500);

pub(super) struct Opened {
    pub window: adw::ApplicationWindow,
    pub view: Rc<LibraryView>,
    pub paths: Vec<PathBuf>,
}

impl Opened {
    /// The library page with 40 pictures, `width` wide.
    async fn new(app: &adw::Application, folder: &Path, width: i32) -> Opened {
        let paths: Vec<PathBuf> = (0..40).map(|i| folder.join(format!("p{i:02}.png"))).collect();
        for p in &paths {
            image::RgbImage::new(30, 20).save(p).unwrap();
        }
        let db = apertiph_core::library::default_path();
        let conn = Rc::new(library::open(&db).unwrap());
        library::add_root(&conn, folder).unwrap();
        let toasts = adw::ToastOverlay::new();
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .default_width(width)
            .default_height(700)
            .content(&toasts)
            .build();
        let organiser = Organiser::new(
            conn.clone(),
            library::Writer::start(&library::TABLES, library::default_path()),
            &window,
            &toasts,
        );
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
        let opened = Opened { window, view, paths };
        opened.a_moment().await;
        opened
    }

    /// Until GTK is done with what was asked of it, also after a change of the list.
    pub async fn a_moment(&self) {
        glib::timeout_future(A_MOMENT).await;
        self.view.organiser.all_done().await;
        while self.view.has_list_just_changed() {
            glib::timeout_future(Duration::from_millis(100)).await;
        }
    }

    pub fn choose(&self, i: u32) {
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
        self.a_moment().await;
    }

    /// The choice and the focus are on this picture alone, and actions are for it.
    #[track_caller]
    fn assert_all_on(&self, path: &Path) {
        assert_eq!(self.view.selected_paths(), [path]);
        assert_eq!(self.view.focused_path().as_deref(), Some(path));
        assert_eq!(self.view.target_paths(), Ok(vec![path.to_path_buf()]));
    }

    pub fn act(&self, name: &str) {
        self.view.page.activate_action(&format!("pic.{name}"), None).unwrap();
    }

    /// Presses a button by its text, and waits for what it does.
    pub async fn press(&self, label: &str) {
        let is_it = |w: &gtk::Widget| {
            w.is_mapped()
                && w.downcast_ref::<gtk::Button>().is_some_and(|b| b.label().as_deref() == Some(label))
        };
        let button = find(self.window.upcast_ref(), &is_it).and_downcast::<gtk::Button>();
        button.unwrap_or_else(|| panic!("a button “{label}”")).emit_clicked();
        self.a_moment().await;
    }

    pub async fn delete(&self) {
        let n = self.view.target_paths().unwrap().len();
        self.act("trash");
        self.a_moment().await;
        self.press(&tn!("menu.trash", n)).await;
    }

    pub async fn undo(&self) {
        self.act("undo");
        self.a_moment().await;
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
        view.organiser.all_done().await;
        assert!(o.is_favourite(&paths[3]));
        o.close_menu().await;
        // The list changes under an open menu: its picture is still the one.
        o.open_menu_on(&paths[3]);
        o.take_away(&paths[..1]);
        o.a_moment().await;
        assert_eq!(view.target_paths(), Ok(vec![paths[3].clone()]));
        // It goes: what has its place, and gets the focus as the menu closes, isn't acted on.
        o.take_away(&paths[3..4]);
        o.a_moment().await;
        o.close_menu().await;
        assert!(view.focused_path().is_some());
        act("favourite");
        view.organiser.all_done().await;
        assert!(paths[4..].iter().all(|p| !o.is_favourite(p)));
        assert_eq!(view.target_paths(), Err(t!("marks.choose_first")));

        // The same with the others in another order: the focus comes back to a cell that has any of
        // them now.
        let order = |reverse| library::Sort { by: library::SortBy::Name, reverse };
        o.open_menu_on(&paths[8]);
        library::mark_missing(&view.conn, &paths[8..9]).unwrap();
        view.set_sort(order(true));
        o.a_moment().await;
        o.close_menu().await;
        assert_eq!(view.target_paths(), Err(t!("marks.choose_first")));
        assert_eq!(view.focused_path().as_deref(), view.target.borrow().focus());
        view.set_sort(order(false));
        o.a_moment().await;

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
        o.a_moment().await;
        assert_eq!(view.target_paths(), Err(tn!("marks.part_left", 1, chosen = 2)));
        view.set_sort(order(false));
        o.a_moment().await;

        // Out of sight: scrolled to first.
        o.choose(4);
        o.a_moment().await;
        assert!(view.target_paths().is_ok());
        let down = view.grid.vadjustment().unwrap();
        down.set_value(down.upper());
        o.a_moment().await;
        assert!(view.target_paths().is_err());
        o.a_moment().await;
        assert_eq!(view.target_paths().map(|p| p.len()), Ok(1));
        o.window.destroy();

        // Large text in little room: the window's buttons are all there.
        gtk::Settings::default().unwrap().set_gtk_xft_dpi(2 * 96 * 1024);
        for width in [440, 700, 1000] {
            let o = Opened::new(app, &path, width).await;
            o.view.grid_sel.select_all();
            o.a_moment().await;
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
        o.a_moment().await;
        o.press(&t!("common.cancel")).await;
        o.assert_all_on(&paths[3]);
        // The last one: the one before.
        o.choose(39);
        o.a_moment().await;
        o.delete().await;
        o.assert_all_on(&paths[38]);
        o.undo().await;

        // One goes, and the user chooses the one that got the focus, which doesn't move then. The
        // first comes back: the focus stays.
        o.choose(3);
        o.a_moment().await;
        o.take_away(&paths[3..4]);
        o.a_moment().await;
        assert_eq!(view.focused_path().as_ref(), Some(&paths[4]));
        assert_eq!(view.target_paths(), Err(t!("marks.choose_first")));
        view.grid_sel.select_item(3, true);
        o.a_moment().await;
        library::came_back(&view.conn, &paths[3..4]).unwrap();
        view.refresh();
        o.a_moment().await;
        o.assert_all_on(&paths[4]);

        // A single choice made without the focus (the rubber band): that comes along.
        view.grid_sel.select_item(7, true);
        o.a_moment().await;
        o.assert_all_on(&paths[7]);
        // The focus alone (Ctrl and an arrow): nothing is done.
        view.grid.scroll_to(8, gtk::ListScrollFlags::FOCUS, None);
        o.a_moment().await;
        assert!(view.target_paths().is_err() && view.target_paths().is_err());

        // Another order: they stay on their picture, wherever it is now.
        o.choose(7);
        view.set_sort(library::Sort { by: library::SortBy::Name, reverse: true });
        o.a_moment().await;
        o.assert_all_on(&paths[7]);
        view.set_sort(library::Sort { by: library::SortBy::Name, reverse: false });
        o.a_moment().await;
        // Another place, with the same pictures: nothing is chosen, and the first has the focus.
        view.grid_sel.select_item(8, false);
        view.show_folder(&path).unwrap();
        o.a_moment().await;
        assert!(view.selected_paths().is_empty());
        assert_eq!(view.target_paths(), Ok(vec![paths[0].clone()]));
        // The same place read again.
        o.choose(7);
        view.show_folder(&path).unwrap();
        o.a_moment().await;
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
        o.a_moment().await;
        let is_shown = |class: &'static str| {
            let is_it = move |w: &gtk::Widget| w.is_mapped() && w.has_css_class(class);
            find(o.window.upcast_ref(), &is_it).is_some()
        };
        let is_tabs = |w: &gtk::Widget| w.is_mapped() && w.is::<adw::ViewSwitcher>();
        assert!(is_shown("close") && find(o.window.upcast_ref(), &is_tabs).is_some());
        // An action from there shows its picture first.
        assert_eq!(view.target_paths(), Err(t!("marks.wasnt_in_sight", name = "p02.png")));
        o.a_moment().await;
        o.assert_all_on(&paths[2]);

        // The focus stays in the sidebar when there is room for both, and that side shows when
        // there no longer is.
        let is_in_sidebar = || {
            let focus = gtk::prelude::GtkWindowExt::focus(&o.window);
            focus.is_some_and(|f| f.is_ancestor(&view.sidebar_list))
        };
        view.split.set_show_content(false);
        o.a_moment().await;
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
        o.a_moment().await;
        o.window.set_default_size(500, 700);
        glib::timeout_future(4 * A_MOMENT).await;
        assert!(view.split.shows_content());
        o.assert_all_on(&paths[2]);
        // A sidebar with nothing in it isn't shown alone.
        view.split.set_show_content(false);
        o.a_moment().await;
        view.tabs.set_visible_child_name(Tab::Albums.key());
        o.a_moment().await;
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
        o.a_moment().await;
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
        o.a_moment().await;
        o.assert_all_on(&paths[37]);

        // Removed: the place shown goes, and in the one that comes instead nothing is acted on.
        view.show_folder(&second).unwrap();
        o.a_moment().await;
        o.choose(2);
        view.confirm_remove();
        o.a_moment().await;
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
        o.a_moment().await;
        let seventh = view.selected_paths();
        o.assert_all_on(&seventh[0]);
        o.window.destroy();
    });
}

/// Runs `test` with the library page in a window.
pub(super) fn with_the_grid(test: impl AsyncFnOnce(&Opened) + 'static) {
    let folder = TempDir::new("grid");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let o = Opened::new(app, &path, 1200).await;
        test(&o).await;
        o.window.destroy();
    });
}

#[test]
fn window_grid_choice_ends_with_the_tab() {
    with_the_grid(async |o| {
        // (The year has the same pictures.)
        o.choose(7);
        o.a_moment().await;
        o.view.tabs.set_visible_child_name(Tab::Dates.key());
        o.a_moment().await;
        assert_eq!(o.view.pictures.n_items(), 40);
        assert!(o.view.selected_paths().is_empty());
        assert_eq!(o.view.target_paths(), Ok(vec![o.paths[0].clone()]));
    });
}

#[test]
fn window_grid_goes_on_from_the_picture_shown_last() {
    with_the_grid(async |o| {
        let (view, paths) = (&o.view, &o.paths);
        // One chosen: that is now the one shown last.
        o.choose(3);
        o.a_moment().await;
        view.come_back_to(Some(&paths[5]));
        o.a_moment().await;
        o.assert_all_on(&paths[5]);
        // None: the focus alone goes there. The list changed under the viewer, so GTK moves the focus
        // too.
        view.grid_sel.unselect_all();
        o.a_moment().await;
        o.take_away(&paths[5..6]);
        view.is_outdated.set(true);
        view.come_back_to(Some(&paths[8]));
        o.a_moment().await;
        assert!(view.selected_paths().is_empty());
        assert_eq!(view.focused_path().as_ref(), Some(&paths[8]));
        assert_eq!(view.target_paths(), Ok(vec![paths[8].clone()]));
        // Several: they stay chosen.
        o.choose(1);
        view.grid_sel.select_item(2, false);
        o.a_moment().await;
        let two = view.selected_paths();
        library::mark_missing(&view.conn, &paths[20..21]).unwrap();
        view.is_outdated.set(true);
        view.come_back_to(Some(&paths[9]));
        o.a_moment().await;
        assert_eq!(view.selected_paths(), two);
        assert_eq!(view.focused_path().as_ref(), Some(&paths[9]));
        assert_eq!(view.target.borrow().focus(), Some(paths[9].as_path()));
    });
}

#[test]
fn window_grid_menu_key_chooses_its_picture() {
    with_the_grid(async |o| {
        let view = &o.view;
        view.grid.grab_focus();
        view.grid.scroll_to(6, gtk::ListScrollFlags::FOCUS, None);
        o.a_moment().await;
        assert!(view.selected_paths().is_empty());
        assert!(view.menu_from_keys());
        o.a_moment().await;
        o.close_menu().await;
        o.assert_all_on(&o.paths[6]);
    });
}

#[test]
fn window_grid_choice_follows_a_renamed_picture() {
    with_the_grid(async |o| {
        let (view, good) = (&o.view, &o.paths[7]);
        // A name that Repair File Name puts right.
        let bad = good.with_file_name("p07");
        std::fs::rename(good, &bad).unwrap();
        library::moved(&view.conn, good, &bad).unwrap();
        view.refresh();
        o.choose(7);
        o.a_moment().await;
        o.assert_all_on(&bad);
        o.act("repair-names");
        o.a_moment().await;
        assert!(good.exists() && !bad.exists());
        o.assert_all_on(good);
        o.undo().await;
        assert!(bad.exists());
        o.assert_all_on(&bad);
        // Undone after the user has gone elsewhere: that stays chosen, also as it is renamed.
        o.act("repair-names");
        o.a_moment().await;
        view.grid_sel.select_item(8, false);
        o.a_moment().await;
        o.undo().await;
        assert_eq!(view.selected_paths(), [bad, o.paths[8].clone()]);
    });
}

/// Find File…: the picture with the focus goes and another comes in the same change, while GTK's file
/// dialog has the keyboard. GTK takes the focus out of the grid then; it is there when the dialog is gone.
#[test]
fn window_grid_focus_stays_when_another_takes_the_place() {
    with_the_grid(async |o| {
        let view = &o.view;
        for (i, name) in [(7, "p07-new.png"), (12, "a.png")] {
            o.choose(i);
            o.a_moment().await;
            let old = view.focused_path().unwrap();
            let dialog = gtk::Window::builder().transient_for(&o.window).modal(true).build();
            dialog.present();
            o.a_moment().await;
            assert!(!o.window.is_active(), "the dialog has the keyboard");
            let new = old.with_file_name(name);
            std::fs::rename(&old, &new).unwrap();
            library::moved(&view.conn, &old, &new).unwrap();
            view.refresh();
            dialog.destroy();
            o.a_moment().await;
            assert!(view.focused_path().is_some(), "{name}: {:?}", GtkWindowExt::focus(&o.window));
            assert_eq!(view.focused_path().as_deref(), view.target.borrow().focus(), "{name}");
        }
    });
}

#[test]
fn window_grid_folders_are_never_chosen() {
    with_the_grid(async |o| {
        let (view, paths) = (&o.view, &o.paths);
        // Half of the pictures go into a folder of their own.
        let below = paths[0].with_file_name("below");
        std::fs::create_dir(&below).unwrap();
        for p in &paths[20..] {
            let to = below.join(p.file_name().unwrap());
            std::fs::rename(p, &to).unwrap();
            library::moved(&view.conn, p, &to).unwrap();
        }
        view.show_folder(paths[0].parent().unwrap()).unwrap();
        o.a_moment().await;
        assert_eq!((view.tile_count(), view.pictures.n_items()), (1, 21));
        // (As Ctrl+A in the grid does, and the rubber band.)
        view.grid_sel.select_all();
        o.a_moment().await;
        assert!(!view.grid_sel.is_selected(0) && view.chosen_pictures() == 20);
        assert_eq!(view.target_paths(), Ok(paths[..20].to_vec()));
        // Its menu is about the folder alone, and no picture action is for it.
        let item =
            view.cells.borrow().iter().filter_map(|c| c.upgrade()).find(|i| i.position() == 0).unwrap();
        view.menu_on(&item, &item.child().and_downcast::<gtk::Box>().unwrap(), 20.0, 20.0);
        o.a_moment().await;
        assert!(view.selected_paths().is_empty());
        o.close_menu().await;
        assert_eq!(view.focused_path(), Some(below));
        assert_eq!(view.target_paths(), Err(t!("marks.choose_first")));
    });
}

#[test]
fn window_grid_after_a_trash_in_part_the_next_isnt_chosen() {
    with_the_grid(async |o| {
        let (view, paths) = (&o.view, &o.paths);
        o.choose(4);
        view.grid_sel.select_item(5, false);
        o.a_moment().await;
        o.act("trash");
        o.a_moment().await;
        // One is gone by then, by other hands.
        std::fs::remove_file(&paths[5]).unwrap();
        library::mark_missing(&view.conn, &paths[5..6]).unwrap();
        o.press(&tn!("menu.trash", 2)).await;
        assert!(!paths[4].exists() && view.pictures.n_items() == 38);
        assert!(view.selected_paths().is_empty());
        assert_eq!(view.target_paths(), Err(t!("marks.choose_first")));
    });
}

#[test]
fn window_grid_focus_stays_in_another_order() {
    with_the_grid(async |o| {
        let (view, paths) = (&o.view, &o.paths);
        let order = |by| library::Sort { by, reverse: false };
        // The one with the focus, without a choice, comes from the middle to the end; and back.
        library::set_rating(&view.conn, &paths[7..8], 3).unwrap();
        view.grid.grab_focus();
        view.grid.scroll_to(7, gtk::ListScrollFlags::FOCUS, None);
        o.a_moment().await;
        for by in [library::SortBy::Rating, library::SortBy::Name] {
            view.set_sort(order(by));
            o.a_moment().await;
            assert_eq!(view.focused_path().as_ref(), Some(&paths[7]), "{by:?}");
        }
        // The same from the menu: it is there when the user comes back into the grid.
        for by in [library::SortBy::Rating, library::SortBy::Name] {
            view.menu_button.grab_focus();
            o.a_moment().await;
            view.set_sort(order(by));
            o.a_moment().await;
            view.grid.grab_focus();
            o.a_moment().await;
            assert_eq!(view.focused_path().as_ref(), Some(&paths[7]), "{by:?}");
        }
        assert_eq!(view.target_paths(), Ok(vec![paths[7].clone()]));
    });
}

#[test]
fn window_grid_a_sliver_isnt_in_sight() {
    with_the_grid(async |o| {
        let (view, paths) = (&o.view, &o.paths);
        o.choose(0);
        o.a_moment().await;
        let cell = view.focused_item().and_then(|i| i.child()).unwrap();
        let bounds = cell.compute_bounds(&view.grid).unwrap();
        let down = view.grid.vadjustment().unwrap();
        for (part, is_seen) in [(0.3, true), (0.7, false)] {
            down.set_value((bounds.y() + part * bounds.height()) as f64);
            o.a_moment().await;
            assert_eq!(view.pictures_in_sight().contains(&paths[0]), is_seen, "{part} of it is above");
        }
        assert_eq!(view.target_paths(), Err(t!("marks.wasnt_in_sight", name = "p00.png")));
    });
}

/// What the user did counts from the moment it is done, not from when GTK rests.
#[test]
fn window_grid_a_choice_counts_at_once() {
    with_the_grid(async |o| {
        let (view, paths) = (&o.view, &o.paths);
        o.choose(3);
        o.a_moment().await;
        // Chosen by the rubber band, the focus elsewhere: acted on before the focus has followed.
        view.grid_sel.select_item(7, true);
        assert_eq!(view.target_paths(), Ok(vec![paths[7].clone()]));
        o.a_moment().await;
        // Chosen, and gone before the focus has followed.
        view.grid_sel.select_item(9, true);
        o.take_away(&paths[9..10]);
        o.a_moment().await;
        assert_eq!(view.target_paths(), Err(t!("marks.choose_first")));
        library::came_back(&view.conn, &paths[9..10]).unwrap();
        view.refresh();
        o.a_moment().await;
        o.assert_all_on(&paths[9]);
        // As a menu opens or the viewer closes, just after a choice.
        view.grid_sel.select_item(11, true);
        view.come_back_to(None);
        o.assert_all_on(&paths[11]);
    });
}

/// GTK moves the focus some frames after the list has changed: that isn't the user's doing.
#[test]
fn window_grid_focus_moved_by_gtk_isnt_the_users() {
    with_the_grid(async |o| {
        let (view, paths) = (&o.view, &o.paths);
        view.grid.grab_focus();
        view.grid.scroll_to(3, gtk::ListScrollFlags::FOCUS, None);
        o.a_moment().await;
        o.take_away(&paths[3..4]);
        // As GTK does, when the cell with the focus is given to another picture.
        view.grid.scroll_to(12, gtk::ListScrollFlags::FOCUS, None);
        o.a_moment().await;
        assert_eq!(view.focused_path().as_ref(), Some(&paths[4]));
        assert_eq!(view.target_paths(), Err(t!("marks.choose_first")));
    });
}

#[test]
fn window_grid_part_of_a_choice_out_of_sight_is_told_once() {
    with_the_grid(async |o| {
        let (view, paths) = (&o.view, &o.paths);
        o.choose(0);
        view.grid_sel.select_item(1, false);
        view.grid_sel.select_item(2, false);
        o.a_moment().await;
        o.take_away(&paths[..1]);
        let down = view.grid.vadjustment().unwrap();
        down.set_value(down.upper());
        o.a_moment().await;
        assert!(!view.pictures_in_sight().contains(&paths[1]));
        assert_eq!(view.target_paths(), Err(tn!("marks.part_left", 2, chosen = 3)));
        o.a_moment().await;
        assert!(view.pictures_in_sight().contains(&paths[1]), "scrolled to");
        assert_eq!(view.target_paths(), Ok(paths[1..3].to_vec()));
    });
}

#[test]
fn window_grid_menu_on_one_of_several_is_for_all() {
    with_the_grid(async |o| {
        let (view, paths) = (&o.view, &o.paths);
        o.choose(3);
        view.grid_sel.select_item(4, false);
        o.a_moment().await;
        o.open_menu_on(&paths[4]);
        o.a_moment().await;
        assert_eq!(view.target_paths(), Ok(paths[3..5].to_vec()));
        // The menu keeps the keys while the list changes, also when its own picture goes.
        o.take_away(&paths[4..5]);
        o.a_moment().await;
        let focus = gtk::prelude::GtkWindowExt::focus(&o.window).unwrap();
        assert!(focus.ancestor(gtk::PopoverMenu::static_type()).is_some());
        o.close_menu().await;
        assert_eq!(view.target_paths(), Err(tn!("marks.part_left", 1, chosen = 2)));
        o.assert_all_on(&paths[3]);
    });
}

#[test]
fn window_grid_focus_comes_in_at_the_choice() {
    with_the_grid(async |o| {
        let (view, paths) = (&o.view, &o.paths);
        o.choose(3);
        o.a_moment().await;
        view.menu_button.grab_focus();
        // GTK's own place for it is another by now.
        view.grid.scroll_to(9, gtk::ListScrollFlags::FOCUS, None);
        o.a_moment().await;
        view.grid.grab_focus();
        o.a_moment().await;
        o.assert_all_on(&paths[3]);
    });
}

#[test]
fn window_grid_focus_leaves_a_place_that_is_empty() {
    with_the_grid(async |o| {
        let (view, paths) = (&o.view, &o.paths);
        // No albums yet, with the focus in the sidebar: it goes to the button for a new one.
        view.sidebar_list.grab_focus();
        view.tabs.set_visible_child_name(Tab::Albums.key());
        o.a_moment().await;
        let focus = gtk::prelude::GtkWindowExt::focus(&o.window).expect("the focus is somewhere");
        assert_eq!(focus, *view.new_album.upcast_ref::<gtk::Widget>());

        let album = library::create_album(&view.conn, "One").unwrap().unwrap();
        library::add_to_album(&view.conn, album, &paths[..1]).unwrap();
        view.show_album("One").unwrap();
        o.choose(0);
        o.a_moment().await;
        o.assert_all_on(&paths[0]);
        o.act("remove-from-album");
        o.a_moment().await;
        assert_eq!(view.pictures.n_items(), 0);
        let focus = gtk::prelude::GtkWindowExt::focus(&o.window).expect("the focus is somewhere");
        assert!(focus.is_mapped() && !focus.is_ancestor(&view.stack), "{focus:?}");
        assert!(focus.is_ancestor(&view.page), "where the page's keys work: {focus:?}");
    });
}

/// Every item of a picture's menu is in sight when it opens, the last one too: that is the trash.
#[test]
fn window_grid_menu_is_whole() {
    with_the_grid(async |o| {
        o.open_menu_on(&o.paths[3]);
        o.a_moment().await;
        let is_scroller = |w: &gtk::Widget| {
            w.is_mapped()
                && w.is::<gtk::ScrolledWindow>()
                && w.ancestor(gtk::PopoverMenu::static_type()).is_some()
        };
        let menu = find(o.view.grid.upcast_ref(), &is_scroller).and_downcast::<gtk::ScrolledWindow>();
        let all = menu.expect("an open menu").vadjustment();
        assert!(
            all.upper() > 200.0 && all.upper() <= all.page_size() + 0.5,
            "{} of {}",
            all.page_size(),
            all.upper()
        );
        o.close_menu().await;
    });
}

/// With text twice as large in a narrow window, no word of a question, its buttons or a title is cut.
#[test]
fn window_grid_dialogs_are_whole_with_large_text() {
    with_the_grid(async |o| {
        // (More than twice: a monospaced font is wider than the one here.)
        gtk::Settings::default().unwrap().set_gtk_xft_dpi(5 * 96 * 1024 / 2);
        o.window.set_default_size(440, 740);
        o.choose(3);
        o.a_moment().await;
        for action in ["trash", "add-to-album", "tags", "rename"] {
            o.choose(3);
            o.a_moment().await;
            o.act(action);
            o.a_moment().await;
            let dialog = o.window.visible_dialog().expect("a dialog");
            let is_cut = |w: &gtk::Widget| {
                let is_part_seen = |l: &gtk::Label| {
                    let words = l.layout().pixel_size();
                    let end = l.compute_bounds(&o.window).map_or(0.0, |b| b.x() + b.width());
                    l.layout().is_ellipsized() || words.1 > l.height() || end > o.window.width() as f32
                };
                w.is_mapped() && w.downcast_ref::<gtk::Label>().is_some_and(is_part_seen)
            };
            let cut = find(dialog.upcast_ref(), &is_cut).and_downcast::<gtk::Label>();
            assert_eq!(cut.map(|l| l.label()), None, "{action}");
            dialog.force_close();
            o.a_moment().await;
        }
    });
}

/// A thumbnail made just before its picture was turned comes just after: it isn't shown the old way
/// round.
#[test]
fn window_grid_thumbnail_made_before_a_turn_is_made_again() {
    let folder = TempDir::new("grid-turned");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let o = Opened::new(app, &path, 1200).await;
        let (view, picture) = (&o.view, &o.paths[5]);
        let size = || view.thumbnail_size(picture);
        assert_eq!(size(), Some((30, 20)));
        view.loader.request(picture, 5, None);
        // It is made, and waits to be put in the grid.
        std::thread::sleep(Duration::from_secs(1));
        let turn = || {
            let how = apertiph_core::turn::turn_file(picture, 1);
            thumbs::Cache::default().forget(picture);
            how.map(drop)
        };
        assert!(view.organiser.turn_log.turn(picture, 1, turn).0.is_ok());
        view.read_edits(std::slice::from_ref(picture));
        o.a_moment().await;
        assert_eq!(size(), Some((20, 30)));
    });
}

/// The grid shows a picture as its quick edits make it, and as it is again without them, also when
/// the thumbnail being made just then was of the older ones.
#[test]
fn window_grid_shows_quick_edits() {
    let folder = TempDir::new("grid-edited");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let o = Opened::new(app, &path, 1200).await;
        let (view, picture) = (&o.view, &o.paths[5]);
        let size = || view.thumbnail_size(picture);
        let cropped = |w, h| {
            let mut edits = apertiph_core::edits::Edits::new((30, 20));
            edits.set_crop(apertiph_core::edits::Area { x: 0, y: 0, w, h });
            let fingerprint = library::whole_fingerprint_now(picture);
            Some(library::SavedEdits { svg: edits.to_svg(None), fingerprint })
        };
        let spoken = || {
            let pictures = library::pictures_in(&view.conn, &View::All, Default::default()).unwrap();
            view.spoken(pictures.iter().find(|p| p.path == *picture).unwrap())
        };
        assert_eq!(size(), Some((30, 20)));
        assert!(!spoken().contains(&t!("cell.edited")));
        view.organiser.keep_edits(picture, cropped(10, 8), |_| {});
        o.a_moment().await;
        assert_eq!(size(), Some((10, 8)));
        assert!(spoken().contains(&t!("cell.edited")));

        // One is made with the older edits, and waits to be put in the grid.
        view.loader.request(picture, 5, view.edits_of(picture));
        std::thread::sleep(Duration::from_secs(1));
        library::set_edits(&view.conn, picture, cropped(12, 9).as_ref()).unwrap();
        view.refresh();
        o.a_moment().await;
        assert_eq!(size(), Some((12, 9)));

        // What other programs show is the file.
        let shared = thumbs::Cache::default().get(picture, thumbs::Size::Large).unwrap();
        assert_eq!(shared.dimensions(), (30, 20));
        view.organiser.keep_edits(picture, None, |_| {});
        o.a_moment().await;
        assert_eq!(size(), Some((30, 20)));
    });
}

/// The user goes to another place just after giving an album another name: that place keeps its own.
#[test]
fn window_grid_a_renamed_album_names_no_other_place() {
    let folder = TempDir::new("grid-album");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let o = Opened::new(app, &path, 1200).await;
        let view = &o.view;
        let id = library::create_album(&view.conn, "Trip").unwrap().unwrap();
        view.go_to_place(View::Album(id), "Trip".into());
        view.rename_album(id, "Summer".into());
        view.go_to_place(View::All, t!("place.all"));
        o.a_moment().await;
        assert_eq!(*view.current.borrow(), (View::All, t!("place.all")));
        view.show_album("Summer").unwrap();
        view.rename_album(id, "Winter".into());
        o.a_moment().await;
        assert_eq!(view.current.borrow().1, "Winter");
    });
}
