//! Tests of the grid in a window: what can't be tested without GTK's own focus, menus and layout. They need a
//! display and a home folder of their own: tests/grid.sh gives them both.

use super::*;
use crate::testutil::{TempDir, find_widget, in_a_window};

/// Long enough for GTK to lay out the page and to move the focus. (GTK's broadway backend makes only one
/// frame a second while no browser shows it.)
const SETTLE_TIME: Duration = Duration::from_millis(2500);

pub(super) struct OpenedLibrary {
    pub window: adw::ApplicationWindow,
    pub library_page: Rc<LibraryPage>,
    pub paths: Vec<PathBuf>,
}

impl OpenedLibrary {
    /// The library page with 40 pictures, `width` wide.
    async fn new(app: &adw::Application, folder: &Path, width: i32) -> OpenedLibrary {
        let paths: Vec<PathBuf> = (0..40).map(|i| folder.join(format!("p{i:02}.png"))).collect();
        for path in &paths {
            image::RgbImage::new(30, 20).save(path).unwrap();
        }
        let library_path = apertiph_core::library::default_path();
        let conn = Rc::new(library::open(&library_path).unwrap());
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
        let library_page = LibraryPage::new(&window, conn, &library_path, organiser);
        library_page.set_sort(library::Sort { by: library::SortBy::Name, is_reversed: false });
        let navigation_view = adw::NavigationView::new();
        toasts.set_child(Some(&navigation_view));
        navigation_view.add(&library_page.page);
        window.present();
        // Its pictures are there, and on screen.
        for _ in 0..100 {
            glib::timeout_future(Duration::from_millis(100)).await;
            if library_page.pictures_in_sight().contains(&paths[5]) {
                break;
            }
        }
        assert!(library_page.pictures_in_sight().contains(&paths[5]), "the pictures are on screen");
        library_page.focus_at_start();
        let opened_library = OpenedLibrary { window, library_page, paths };
        opened_library.wait_until_settled().await;
        opened_library
    }

    /// Waits until GTK and the organiser have done what was asked of them, also after a change of the list.
    pub async fn wait_until_settled(&self) {
        glib::timeout_future(SETTLE_TIME).await;
        self.library_page.organiser.wait_until_idle().await;
        while self.library_page.has_list_just_changed() {
            glib::timeout_future(Duration::from_millis(100)).await;
        }
    }

    pub fn choose(&self, position: u32) {
        self.library_page.grid.grab_focus();
        self.library_page.grid.scroll_to(
            position,
            gtk::ListScrollFlags::FOCUS | gtk::ListScrollFlags::SELECT,
            None,
        );
    }

    fn open_menu_on(&self, path: &Path) {
        let is_match = |list_item: &gtk::ListItem| {
            list_item.item().and_then(|item| picture_of(&item)).is_some_and(|picture| picture.path == path)
        };
        let list_item = self
            .library_page
            .list_items
            .borrow()
            .iter()
            .filter_map(|weak_item| weak_item.upgrade())
            .find(is_match)
            .unwrap();
        self.library_page.open_cell_menu(
            &list_item,
            &list_item.child().and_downcast::<gtk::Box>().unwrap(),
            20.0,
            20.0,
        );
    }

    async fn close_menu(&self) {
        let is_menu = |widget: &gtk::Widget| widget.is::<gtk::PopoverMenu>() && widget.is_mapped();
        let menu =
            find_widget(self.library_page.grid.upcast_ref(), &is_menu).and_downcast::<gtk::PopoverMenu>();
        menu.expect("an open menu").popdown();
        self.wait_until_settled().await;
    }

    /// Checks that this picture alone is chosen, that it has the focus, and that actions are for it.
    #[track_caller]
    fn assert_only_chosen(&self, path: &Path) {
        assert_eq!(self.library_page.chosen_paths(), [path]);
        assert_eq!(self.library_page.focused_path().as_deref(), Some(path));
        assert_eq!(self.library_page.paths_for_action(), Ok(vec![path.to_path_buf()]));
    }

    pub fn activate_picture_action(&self, name: &str) {
        self.library_page.page.activate_action(&format!("pic.{name}"), None).unwrap();
    }

    /// Presses a button by its text, and waits for what it does.
    pub async fn press_button(&self, label: &str) {
        let is_match = |widget: &gtk::Widget| {
            widget.is_mapped()
                && widget
                    .downcast_ref::<gtk::Button>()
                    .is_some_and(|button| button.label().as_deref() == Some(label))
        };
        let button = find_widget(self.window.upcast_ref(), &is_match).and_downcast::<gtk::Button>();
        button.unwrap_or_else(|| panic!("a button “{label}”")).emit_clicked();
        self.wait_until_settled().await;
    }

    pub async fn delete_chosen(&self) {
        let chosen_count = self.library_page.paths_for_action().unwrap().len();
        self.activate_picture_action("trash");
        self.wait_until_settled().await;
        self.press_button(&tn!("menu.trash", chosen_count)).await;
    }

    pub async fn undo(&self) {
        self.activate_picture_action("undo");
        self.wait_until_settled().await;
    }

    /// Marks the pictures as missing in the library, as when another program has deleted them.
    fn mark_missing(&self, paths: &[PathBuf]) {
        library::mark_missing(&self.library_page.conn, paths).unwrap();
        self.library_page.refresh();
    }

    fn is_favourite(&self, path: &Path) -> bool {
        library::marks_of(&self.library_page.conn, path).unwrap().unwrap().is_favourite
    }
}

#[test]
fn window_grid_actions_keep_to_their_pictures() {
    let temp_dir = TempDir::new("grid");
    let folder = temp_dir.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let opened_library = OpenedLibrary::new(app, &folder, 1200).await;
        let (library_page, paths) = (&opened_library.library_page, &opened_library.paths);
        let activate_action =
            |name: &str| library_page.page.activate_action(&format!("pic.{name}"), None).unwrap();

        // A menu's action, while the menu is still in the grid.
        opened_library.open_menu_on(&paths[3]);
        activate_action("favourite");
        library_page.organiser.wait_until_idle().await;
        assert!(opened_library.is_favourite(&paths[3]));
        opened_library.close_menu().await;
        // The list changes under an open menu: its picture is still the one.
        opened_library.open_menu_on(&paths[3]);
        opened_library.mark_missing(&paths[..1]);
        opened_library.wait_until_settled().await;
        assert_eq!(library_page.paths_for_action(), Ok(vec![paths[3].clone()]));
        // It goes: what has its place, and gets the focus as the menu closes, isn't acted on.
        opened_library.mark_missing(&paths[3..4]);
        opened_library.wait_until_settled().await;
        opened_library.close_menu().await;
        assert!(library_page.focused_path().is_some());
        activate_action("favourite");
        library_page.organiser.wait_until_idle().await;
        assert!(paths[4..].iter().all(|path| !opened_library.is_favourite(path)));
        assert_eq!(library_page.paths_for_action(), Err(t!("marks.choose_first")));

        // The same when the others get another order: the menu gives the focus back to a cell that may have any
        // of them now.
        let sort_by_name = |is_reversed| library::Sort { by: library::SortBy::Name, is_reversed };
        opened_library.open_menu_on(&paths[8]);
        library::mark_missing(&library_page.conn, &paths[8..9]).unwrap();
        library_page.set_sort(sort_by_name(true));
        opened_library.wait_until_settled().await;
        opened_library.close_menu().await;
        assert_eq!(library_page.paths_for_action(), Err(t!("marks.choose_first")));
        assert_eq!(library_page.focused_path().as_deref(), library_page.focus_and_choice.borrow().focus());
        library_page.set_sort(sort_by_name(false));
        opened_library.wait_until_settled().await;

        // Two chosen, and one of them goes: said first, then done for the one left.
        opened_library.choose(4);
        library_page.grid_selection.select_item(5, false);
        let chosen_paths = library_page.paths_for_action().unwrap();
        assert_eq!(chosen_paths.len(), 2);
        opened_library.mark_missing(&chosen_paths[..1]);
        assert_eq!(library_page.paths_for_action(), Err(tn!("marks.part_left", 1, chosen = 2)));
        assert_eq!(library_page.paths_for_action(), Ok(chosen_paths[1..].to_vec()));

        // The same when the others come in another order.
        opened_library.choose(6);
        library_page.grid_selection.select_item(7, false);
        let chosen_paths = library_page.paths_for_action().unwrap();
        library::mark_missing(&library_page.conn, &chosen_paths[..1]).unwrap();
        library_page.set_sort(sort_by_name(true));
        opened_library.wait_until_settled().await;
        assert_eq!(library_page.paths_for_action(), Err(tn!("marks.part_left", 1, chosen = 2)));
        library_page.set_sort(sort_by_name(false));
        opened_library.wait_until_settled().await;

        // Out of sight: scrolled to first.
        opened_library.choose(4);
        opened_library.wait_until_settled().await;
        assert!(library_page.paths_for_action().is_ok());
        let vertical_scroll = library_page.grid.vadjustment().unwrap();
        vertical_scroll.set_value(vertical_scroll.upper());
        opened_library.wait_until_settled().await;
        assert!(library_page.paths_for_action().is_err());
        opened_library.wait_until_settled().await;
        assert_eq!(library_page.paths_for_action().map(|paths| paths.len()), Ok(1));
        opened_library.window.destroy();

        // Large text in little room: the window's buttons are all there.
        gtk::Settings::default().unwrap().set_gtk_xft_dpi(2 * 96 * 1024);
        for width in [440, 700, 1000] {
            let opened_library = OpenedLibrary::new(app, &folder, width).await;
            opened_library.library_page.grid_selection.select_all();
            opened_library.wait_until_settled().await;
            let is_close_button = |widget: &gtk::Widget| widget.is_mapped() && widget.has_css_class("close");
            let close_button =
                find_widget(opened_library.window.upcast_ref(), &is_close_button).expect("a Close button");
            let bounds = close_button.compute_bounds(&opened_library.window).unwrap();
            let right_edge = bounds.x() + bounds.width();
            assert!(right_edge <= width as f32, "{width}: Close ends at {right_edge}");
            assert_eq!(opened_library.window.width(), width, "the window is as wide as it was asked to be");
            opened_library.window.destroy();
        }
    });
}

#[test]
fn window_grid_choice_and_focus_stay_together() {
    let temp_dir = TempDir::new("grid");
    let folder = temp_dir.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let opened_library = OpenedLibrary::new(app, &folder, 1200).await;
        let (library_page, paths) = (&opened_library.library_page, &opened_library.paths);

        // After Delete the next picture; Undo, back to the one restored.
        opened_library.choose(3);
        opened_library.delete_chosen().await;
        assert!(!paths[3].exists());
        opened_library.assert_only_chosen(&paths[4]);
        opened_library.choose(4); // (p05)
        opened_library.delete_chosen().await;
        opened_library.assert_only_chosen(&paths[6]);
        opened_library.undo().await;
        opened_library.assert_only_chosen(&paths[5]);
        opened_library.undo().await;
        opened_library.assert_only_chosen(&paths[3]);
        // Asked, and not wanted.
        opened_library.activate_picture_action("trash");
        opened_library.wait_until_settled().await;
        opened_library.press_button(&t!("common.cancel")).await;
        opened_library.assert_only_chosen(&paths[3]);
        // After Delete of the last one, the one before it.
        opened_library.choose(39);
        opened_library.wait_until_settled().await;
        opened_library.delete_chosen().await;
        opened_library.assert_only_chosen(&paths[38]);
        opened_library.undo().await;

        // One goes, and the user chooses the one that got the focus, which doesn't move then. The
        // first comes back: the focus stays.
        opened_library.choose(3);
        opened_library.wait_until_settled().await;
        opened_library.mark_missing(&paths[3..4]);
        opened_library.wait_until_settled().await;
        assert_eq!(library_page.focused_path().as_ref(), Some(&paths[4]));
        assert_eq!(library_page.paths_for_action(), Err(t!("marks.choose_first")));
        library_page.grid_selection.select_item(3, true);
        opened_library.wait_until_settled().await;
        library::mark_present(&library_page.conn, &paths[3..4]).unwrap();
        library_page.refresh();
        opened_library.wait_until_settled().await;
        opened_library.assert_only_chosen(&paths[4]);

        // One picture is chosen without moving the focus (by the rubber band): the focus follows.
        library_page.grid_selection.select_item(7, true);
        opened_library.wait_until_settled().await;
        opened_library.assert_only_chosen(&paths[7]);
        // The focus alone (Ctrl and an arrow): nothing is done.
        library_page.grid.scroll_to(8, gtk::ListScrollFlags::FOCUS, None);
        opened_library.wait_until_settled().await;
        assert!(library_page.paths_for_action().is_err() && library_page.paths_for_action().is_err());

        // Another order: they stay on their picture, wherever it is now.
        opened_library.choose(7);
        library_page.set_sort(library::Sort { by: library::SortBy::Name, is_reversed: true });
        opened_library.wait_until_settled().await;
        opened_library.assert_only_chosen(&paths[7]);
        library_page.set_sort(library::Sort { by: library::SortBy::Name, is_reversed: false });
        opened_library.wait_until_settled().await;
        // Another place, with the same pictures: nothing is chosen, and the first has the focus.
        library_page.grid_selection.select_item(8, false);
        library_page.show_folder(&folder).unwrap();
        opened_library.wait_until_settled().await;
        assert!(library_page.chosen_paths().is_empty());
        assert_eq!(library_page.paths_for_action(), Ok(vec![paths[0].clone()]));
        // The same place read again.
        opened_library.choose(7);
        library_page.show_folder(&folder).unwrap();
        opened_library.wait_until_settled().await;
        opened_library.assert_only_chosen(&paths[7]);
        opened_library.window.destroy();
    });
}

#[test]
fn window_grid_in_little_room() {
    let temp_dir = TempDir::new("grid");
    let folder = temp_dir.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let opened_library = OpenedLibrary::new(app, &folder, 500).await;
        let (library_page, paths) = (&opened_library.library_page, &opened_library.paths);
        assert!(library_page.split_view.is_collapsed());
        assert_eq!(library_page.focused_path().as_ref(), Some(&paths[0]), "the focus at the start");
        opened_library.choose(2);
        library_page.split_view.set_show_content(false);
        opened_library.wait_until_settled().await;
        let is_shown = |class: &'static str| {
            let is_match = move |widget: &gtk::Widget| widget.is_mapped() && widget.has_css_class(class);
            find_widget(opened_library.window.upcast_ref(), &is_match).is_some()
        };
        let is_tab_switcher = |widget: &gtk::Widget| widget.is_mapped() && widget.is::<adw::ViewSwitcher>();
        assert!(
            is_shown("close") && find_widget(opened_library.window.upcast_ref(), &is_tab_switcher).is_some()
        );
        // An action from there shows its picture first.
        assert_eq!(library_page.paths_for_action(), Err(t!("marks.wasnt_in_sight", name = "p02.png")));
        opened_library.wait_until_settled().await;
        opened_library.assert_only_chosen(&paths[2]);

        // The focus stays in the sidebar when there is room for both, and that side shows when
        // there no longer is.
        let is_in_sidebar = || {
            let focus = gtk::prelude::GtkWindowExt::focus(&opened_library.window);
            focus.is_some_and(|widget| widget.is_ancestor(&library_page.sidebar_list))
        };
        library_page.split_view.set_show_content(false);
        opened_library.wait_until_settled().await;
        assert!(is_in_sidebar());
        for width in [1200, 500] {
            opened_library.window.set_default_size(width, 700);
            // (Some frames, of a second each.)
            glib::timeout_future(4 * SETTLE_TIME).await;
            assert_eq!(library_page.split_view.is_collapsed(), width == 500);
            assert!(is_in_sidebar(), "{width}");
        }
        assert!(!library_page.split_view.shows_content());
        // Once the user is in the grid, that is the side that shows.
        opened_library.window.set_default_size(1200, 700);
        glib::timeout_future(4 * SETTLE_TIME).await;
        opened_library.choose(2);
        opened_library.wait_until_settled().await;
        opened_library.window.set_default_size(500, 700);
        glib::timeout_future(4 * SETTLE_TIME).await;
        assert!(library_page.split_view.shows_content());
        opened_library.assert_only_chosen(&paths[2]);
        // A sidebar with nothing in it isn't shown alone.
        library_page.split_view.set_show_content(false);
        opened_library.wait_until_settled().await;
        library_page.tab_stack.set_visible_child_name(LibraryTab::Albums.id());
        opened_library.wait_until_settled().await;
        assert!(library_page.split_view.shows_content() && !library_page.content_page.can_pop());
        opened_library.window.destroy();
    });
}

/// A folder is added, and the user goes on working while it is read: the choice stays.
#[test]
fn window_grid_choice_made_during_a_scan_stays() {
    let temp_dir = TempDir::new("grid");
    let folder = temp_dir.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let (first_folder, second_folder) = (folder.join("first"), folder.join("second"));
        std::fs::create_dir(&first_folder).unwrap();
        std::fs::create_dir(&second_folder).unwrap();
        for i in 0..5 {
            image::RgbImage::new(30, 20).save(second_folder.join(format!("q{i}.png"))).unwrap();
        }
        let opened_library = OpenedLibrary::new(app, &first_folder, 1200).await;
        let (library_page, paths) = (&opened_library.library_page, &opened_library.paths);
        // From another view (Recently Added), so that adding a folder changes the view.
        let is_second_folder_read = || {
            library::folder_node(&library_page.conn, &second_folder)
                .unwrap()
                .is_some_and(|folder_node| folder_node.own_count == 5)
        };
        library_page.set_sort(library::Sort { by: library::SortBy::Name, is_reversed: true });
        library_page.show_view(View::Recent, "Recent".into());
        opened_library.wait_until_settled().await;
        library_page.add_root(second_folder.clone());
        assert_eq!(library_page.shown_view.borrow().0, View::AllPictures);
        library_page.grid_selection.select_item(library_page.position_in_grid(&paths[37]).unwrap(), true);
        for _ in 0..100 {
            glib::timeout_future(Duration::from_millis(100)).await;
            if is_second_folder_read() && library_page.grid_items.n_items() == 45 {
                break;
            }
        }
        assert_eq!(library_page.grid_items.n_items(), 45, "the new ones are there");
        opened_library.wait_until_settled().await;
        opened_library.assert_only_chosen(&paths[37]);

        // Removed: the place shown goes, and in the one that comes instead nothing is acted on.
        library_page.show_folder(&second_folder).unwrap();
        opened_library.wait_until_settled().await;
        opened_library.choose(2);
        library_page.confirm_remove_folder();
        opened_library.wait_until_settled().await;
        opened_library.press_button(&t!("library.remove")).await;
        for _ in 0..50 {
            glib::timeout_future(Duration::from_millis(100)).await;
            if library_page.grid_items.n_items() == 40 {
                break;
            }
        }
        assert_eq!(library_page.shown_view.borrow().0, View::Folder(first_folder.clone()));
        assert_eq!(library_page.paths_for_action(), Err(t!("marks.choose_first")));
        opened_library.choose(7);
        opened_library.wait_until_settled().await;
        let chosen_paths = library_page.chosen_paths();
        opened_library.assert_only_chosen(&chosen_paths[0]);
        opened_library.window.destroy();
    });
}

/// Runs `test` with the library page in a window.
pub(super) fn with_library_page(test: impl AsyncFnOnce(&OpenedLibrary) + 'static) {
    let temp_dir = TempDir::new("grid");
    let folder = temp_dir.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let opened_library = OpenedLibrary::new(app, &folder, 1200).await;
        test(&opened_library).await;
        opened_library.window.destroy();
    });
}

#[test]
fn window_grid_choice_ends_with_the_tab() {
    with_library_page(async |opened_library| {
        // (The year has the same pictures.)
        opened_library.choose(7);
        opened_library.wait_until_settled().await;
        opened_library.library_page.tab_stack.set_visible_child_name(LibraryTab::Dates.id());
        opened_library.wait_until_settled().await;
        assert_eq!(opened_library.library_page.grid_items.n_items(), 40);
        assert!(opened_library.library_page.chosen_paths().is_empty());
        assert_eq!(opened_library.library_page.paths_for_action(), Ok(vec![opened_library.paths[0].clone()]));
    });
}

#[test]
fn window_grid_goes_on_from_the_picture_shown_last() {
    with_library_page(async |opened_library| {
        let (library_page, paths) = (&opened_library.library_page, &opened_library.paths);
        // One chosen: that is now the one shown last.
        opened_library.choose(3);
        opened_library.wait_until_settled().await;
        library_page.return_from_viewer(Some(&paths[5]));
        opened_library.wait_until_settled().await;
        opened_library.assert_only_chosen(&paths[5]);
        // None: the focus alone goes there. The list changed under the viewer, so GTK moves the focus
        // too.
        library_page.grid_selection.unselect_all();
        opened_library.wait_until_settled().await;
        opened_library.mark_missing(&paths[5..6]);
        library_page.is_outdated.set(true);
        library_page.return_from_viewer(Some(&paths[8]));
        opened_library.wait_until_settled().await;
        assert!(library_page.chosen_paths().is_empty());
        assert_eq!(library_page.focused_path().as_ref(), Some(&paths[8]));
        assert_eq!(library_page.paths_for_action(), Ok(vec![paths[8].clone()]));
        // Several: they stay chosen.
        opened_library.choose(1);
        library_page.grid_selection.select_item(2, false);
        opened_library.wait_until_settled().await;
        let chosen_paths = library_page.chosen_paths();
        library::mark_missing(&library_page.conn, &paths[20..21]).unwrap();
        library_page.is_outdated.set(true);
        library_page.return_from_viewer(Some(&paths[9]));
        opened_library.wait_until_settled().await;
        assert_eq!(library_page.chosen_paths(), chosen_paths);
        assert_eq!(library_page.focused_path().as_ref(), Some(&paths[9]));
        assert_eq!(library_page.focus_and_choice.borrow().focus(), Some(paths[9].as_path()));
    });
}

#[test]
fn window_grid_menu_key_chooses_its_picture() {
    with_library_page(async |opened_library| {
        let library_page = &opened_library.library_page;
        library_page.grid.grab_focus();
        library_page.grid.scroll_to(6, gtk::ListScrollFlags::FOCUS, None);
        opened_library.wait_until_settled().await;
        assert!(library_page.chosen_paths().is_empty());
        assert!(library_page.open_focused_cell_menu());
        opened_library.wait_until_settled().await;
        opened_library.close_menu().await;
        opened_library.assert_only_chosen(&opened_library.paths[6]);
    });
}

#[test]
fn window_grid_choice_follows_a_renamed_picture() {
    with_library_page(async |opened_library| {
        let (library_page, good_path) = (&opened_library.library_page, &opened_library.paths[7]);
        // A name that Repair File Name puts right.
        let bad_path = good_path.with_file_name("p07");
        std::fs::rename(good_path, &bad_path).unwrap();
        library::record_move(&library_page.conn, good_path, &bad_path).unwrap();
        library_page.refresh();
        opened_library.choose(7);
        opened_library.wait_until_settled().await;
        opened_library.assert_only_chosen(&bad_path);
        opened_library.activate_picture_action("repair-names");
        opened_library.wait_until_settled().await;
        assert!(good_path.exists() && !bad_path.exists());
        opened_library.assert_only_chosen(good_path);
        opened_library.undo().await;
        assert!(bad_path.exists());
        opened_library.assert_only_chosen(&bad_path);
        // Undone after the user has gone elsewhere: that stays chosen, also as it is renamed.
        opened_library.activate_picture_action("repair-names");
        opened_library.wait_until_settled().await;
        library_page.grid_selection.select_item(8, false);
        opened_library.wait_until_settled().await;
        opened_library.undo().await;
        assert_eq!(library_page.chosen_paths(), [bad_path, opened_library.paths[8].clone()]);
    });
}

/// Find File…: the picture with the focus goes and another comes in the same change, while GTK's file
/// dialog has the keyboard. GTK takes the focus out of the grid then; it is there when the dialog is gone.
#[test]
fn window_grid_focus_stays_when_another_takes_the_place() {
    with_library_page(async |opened_library| {
        let library_page = &opened_library.library_page;
        for (position, new_name) in [(7, "p07-new.png"), (12, "a.png")] {
            opened_library.choose(position);
            opened_library.wait_until_settled().await;
            let old_path = library_page.focused_path().unwrap();
            let dialog = gtk::Window::builder().transient_for(&opened_library.window).modal(true).build();
            dialog.present();
            opened_library.wait_until_settled().await;
            assert!(!opened_library.window.is_active(), "the dialog has the keyboard");
            let new_path = old_path.with_file_name(new_name);
            std::fs::rename(&old_path, &new_path).unwrap();
            library::record_move(&library_page.conn, &old_path, &new_path).unwrap();
            library_page.refresh();
            dialog.destroy();
            opened_library.wait_until_settled().await;
            assert!(
                library_page.focused_path().is_some(),
                "{new_name}: {:?}",
                GtkWindowExt::focus(&opened_library.window)
            );
            assert_eq!(
                library_page.focused_path().as_deref(),
                library_page.focus_and_choice.borrow().focus(),
                "{new_name}"
            );
        }
    });
}

#[test]
fn window_grid_folders_are_never_chosen() {
    with_library_page(async |opened_library| {
        let (library_page, paths) = (&opened_library.library_page, &opened_library.paths);
        // Half of the pictures go into a folder of their own.
        let sub_folder = paths[0].with_file_name("below");
        std::fs::create_dir(&sub_folder).unwrap();
        for path in &paths[20..] {
            let new_path = sub_folder.join(path.file_name().unwrap());
            std::fs::rename(path, &new_path).unwrap();
            library::record_move(&library_page.conn, path, &new_path).unwrap();
        }
        library_page.show_folder(paths[0].parent().unwrap()).unwrap();
        opened_library.wait_until_settled().await;
        assert_eq!((library_page.tile_count(), library_page.grid_items.n_items()), (1, 21));
        // (As Ctrl+A in the grid does, and the rubber band.)
        library_page.grid_selection.select_all();
        opened_library.wait_until_settled().await;
        assert!(!library_page.grid_selection.is_selected(0) && library_page.chosen_count() == 20);
        assert_eq!(library_page.paths_for_action(), Ok(paths[..20].to_vec()));
        // Its menu is about the folder alone, and no picture action is for it.
        let folder_item = library_page
            .list_items
            .borrow()
            .iter()
            .filter_map(|weak_item| weak_item.upgrade())
            .find(|list_item| list_item.position() == 0)
            .unwrap();
        library_page.open_cell_menu(
            &folder_item,
            &folder_item.child().and_downcast::<gtk::Box>().unwrap(),
            20.0,
            20.0,
        );
        opened_library.wait_until_settled().await;
        assert!(library_page.chosen_paths().is_empty());
        opened_library.close_menu().await;
        assert_eq!(library_page.focused_path(), Some(sub_folder));
        assert_eq!(library_page.paths_for_action(), Err(t!("marks.choose_first")));
    });
}

#[test]
fn window_grid_after_a_trash_in_part_the_next_isnt_chosen() {
    with_library_page(async |opened_library| {
        let (library_page, paths) = (&opened_library.library_page, &opened_library.paths);
        opened_library.choose(4);
        library_page.grid_selection.select_item(5, false);
        opened_library.wait_until_settled().await;
        opened_library.activate_picture_action("trash");
        opened_library.wait_until_settled().await;
        // One is gone by then, by other hands.
        std::fs::remove_file(&paths[5]).unwrap();
        library::mark_missing(&library_page.conn, &paths[5..6]).unwrap();
        opened_library.press_button(&tn!("menu.trash", 2)).await;
        assert!(!paths[4].exists() && library_page.grid_items.n_items() == 38);
        assert!(library_page.chosen_paths().is_empty());
        assert_eq!(library_page.paths_for_action(), Err(t!("marks.choose_first")));
    });
}

#[test]
fn window_grid_focus_stays_in_another_order() {
    with_library_page(async |opened_library| {
        let (library_page, paths) = (&opened_library.library_page, &opened_library.paths);
        let ascending_sort = |sort_by| library::Sort { by: sort_by, is_reversed: false };
        // The one with the focus, without a choice, comes from the middle to the end; and back.
        library::set_rating(&library_page.conn, &paths[7..8], 3).unwrap();
        library_page.grid.grab_focus();
        library_page.grid.scroll_to(7, gtk::ListScrollFlags::FOCUS, None);
        opened_library.wait_until_settled().await;
        for sort_by in [library::SortBy::Rating, library::SortBy::Name] {
            library_page.set_sort(ascending_sort(sort_by));
            opened_library.wait_until_settled().await;
            assert_eq!(library_page.focused_path().as_ref(), Some(&paths[7]), "{sort_by:?}");
        }
        // The same from the menu: it is there when the user comes back into the grid.
        for sort_by in [library::SortBy::Rating, library::SortBy::Name] {
            library_page.menu_button.grab_focus();
            opened_library.wait_until_settled().await;
            library_page.set_sort(ascending_sort(sort_by));
            opened_library.wait_until_settled().await;
            library_page.grid.grab_focus();
            opened_library.wait_until_settled().await;
            assert_eq!(library_page.focused_path().as_ref(), Some(&paths[7]), "{sort_by:?}");
        }
        assert_eq!(library_page.paths_for_action(), Ok(vec![paths[7].clone()]));
    });
}

#[test]
fn window_grid_a_sliver_isnt_in_sight() {
    with_library_page(async |opened_library| {
        let (library_page, paths) = (&opened_library.library_page, &opened_library.paths);
        opened_library.choose(0);
        opened_library.wait_until_settled().await;
        let cell = library_page.focused_list_item().and_then(|i| i.child()).unwrap();
        let bounds = cell.compute_bounds(&library_page.grid).unwrap();
        let vertical_scroll = library_page.grid.vadjustment().unwrap();
        for (hidden_part, is_seen) in [(0.3, true), (0.7, false)] {
            vertical_scroll.set_value((bounds.y() + hidden_part * bounds.height()) as f64);
            opened_library.wait_until_settled().await;
            assert_eq!(
                library_page.pictures_in_sight().contains(&paths[0]),
                is_seen,
                "{hidden_part} of it is above"
            );
        }
        assert_eq!(library_page.paths_for_action(), Err(t!("marks.wasnt_in_sight", name = "p00.png")));
    });
}

/// What the user did counts from the moment it is done, not from when GTK rests.
#[test]
fn window_grid_a_choice_counts_at_once() {
    with_library_page(async |opened_library| {
        let (library_page, paths) = (&opened_library.library_page, &opened_library.paths);
        opened_library.choose(3);
        opened_library.wait_until_settled().await;
        // Chosen by the rubber band, the focus elsewhere: acted on before the focus has followed.
        library_page.grid_selection.select_item(7, true);
        assert_eq!(library_page.paths_for_action(), Ok(vec![paths[7].clone()]));
        opened_library.wait_until_settled().await;
        // Chosen, and gone before the focus has followed.
        library_page.grid_selection.select_item(9, true);
        opened_library.mark_missing(&paths[9..10]);
        opened_library.wait_until_settled().await;
        assert_eq!(library_page.paths_for_action(), Err(t!("marks.choose_first")));
        library::mark_present(&library_page.conn, &paths[9..10]).unwrap();
        library_page.refresh();
        opened_library.wait_until_settled().await;
        opened_library.assert_only_chosen(&paths[9]);
        // As a menu opens or the viewer closes, just after a choice.
        library_page.grid_selection.select_item(11, true);
        library_page.return_from_viewer(None);
        opened_library.assert_only_chosen(&paths[11]);
    });
}

/// GTK moves the focus some frames after the list has changed: that isn't the user's doing.
#[test]
fn window_grid_focus_moved_by_gtk_isnt_the_users() {
    with_library_page(async |opened_library| {
        let (library_page, paths) = (&opened_library.library_page, &opened_library.paths);
        library_page.grid.grab_focus();
        library_page.grid.scroll_to(3, gtk::ListScrollFlags::FOCUS, None);
        opened_library.wait_until_settled().await;
        opened_library.mark_missing(&paths[3..4]);
        // As GTK does, when the cell with the focus is given to another picture.
        library_page.grid.scroll_to(12, gtk::ListScrollFlags::FOCUS, None);
        opened_library.wait_until_settled().await;
        assert_eq!(library_page.focused_path().as_ref(), Some(&paths[4]));
        assert_eq!(library_page.paths_for_action(), Err(t!("marks.choose_first")));
    });
}

#[test]
fn window_grid_part_of_a_choice_out_of_sight_is_told_once() {
    with_library_page(async |opened_library| {
        let (library_page, paths) = (&opened_library.library_page, &opened_library.paths);
        opened_library.choose(0);
        library_page.grid_selection.select_item(1, false);
        library_page.grid_selection.select_item(2, false);
        opened_library.wait_until_settled().await;
        opened_library.mark_missing(&paths[..1]);
        let vertical_scroll = library_page.grid.vadjustment().unwrap();
        vertical_scroll.set_value(vertical_scroll.upper());
        opened_library.wait_until_settled().await;
        assert!(!library_page.pictures_in_sight().contains(&paths[1]));
        assert_eq!(library_page.paths_for_action(), Err(tn!("marks.part_left", 2, chosen = 3)));
        opened_library.wait_until_settled().await;
        assert!(library_page.pictures_in_sight().contains(&paths[1]), "scrolled to");
        assert_eq!(library_page.paths_for_action(), Ok(paths[1..3].to_vec()));
    });
}

#[test]
fn window_grid_menu_on_one_of_several_is_for_all() {
    with_library_page(async |opened_library| {
        let (library_page, paths) = (&opened_library.library_page, &opened_library.paths);
        opened_library.choose(3);
        library_page.grid_selection.select_item(4, false);
        opened_library.wait_until_settled().await;
        opened_library.open_menu_on(&paths[4]);
        opened_library.wait_until_settled().await;
        assert_eq!(library_page.paths_for_action(), Ok(paths[3..5].to_vec()));
        // The menu keeps the keys while the list changes, also when its own picture goes.
        opened_library.mark_missing(&paths[4..5]);
        opened_library.wait_until_settled().await;
        let focus = gtk::prelude::GtkWindowExt::focus(&opened_library.window).unwrap();
        assert!(focus.ancestor(gtk::PopoverMenu::static_type()).is_some());
        opened_library.close_menu().await;
        assert_eq!(library_page.paths_for_action(), Err(tn!("marks.part_left", 1, chosen = 2)));
        opened_library.assert_only_chosen(&paths[3]);
    });
}

#[test]
fn window_grid_focus_comes_in_at_the_choice() {
    with_library_page(async |opened_library| {
        let (library_page, paths) = (&opened_library.library_page, &opened_library.paths);
        opened_library.choose(3);
        opened_library.wait_until_settled().await;
        library_page.menu_button.grab_focus();
        // GTK's own place for it is another by now.
        library_page.grid.scroll_to(9, gtk::ListScrollFlags::FOCUS, None);
        opened_library.wait_until_settled().await;
        library_page.grid.grab_focus();
        opened_library.wait_until_settled().await;
        opened_library.assert_only_chosen(&paths[3]);
    });
}

#[test]
fn window_grid_focus_leaves_a_place_that_is_empty() {
    with_library_page(async |opened_library| {
        let (library_page, paths) = (&opened_library.library_page, &opened_library.paths);
        // No albums yet, with the focus in the sidebar: it goes to the button for a new one.
        library_page.sidebar_list.grab_focus();
        library_page.tab_stack.set_visible_child_name(LibraryTab::Albums.id());
        opened_library.wait_until_settled().await;
        let focus =
            gtk::prelude::GtkWindowExt::focus(&opened_library.window).expect("the focus is somewhere");
        assert_eq!(focus, *library_page.new_album_button.upcast_ref::<gtk::Widget>());

        let album_id = library::create_album(&library_page.conn, "One").unwrap().unwrap();
        library::add_to_album(&library_page.conn, album_id, &paths[..1]).unwrap();
        library_page.show_album("One").unwrap();
        opened_library.choose(0);
        opened_library.wait_until_settled().await;
        opened_library.assert_only_chosen(&paths[0]);
        opened_library.activate_picture_action("remove-from-album");
        opened_library.wait_until_settled().await;
        assert_eq!(library_page.grid_items.n_items(), 0);
        let focus =
            gtk::prelude::GtkWindowExt::focus(&opened_library.window).expect("the focus is somewhere");
        assert!(focus.is_mapped() && !focus.is_ancestor(&library_page.content_stack), "{focus:?}");
        assert!(focus.is_ancestor(&library_page.page), "where the page's keys work: {focus:?}");
    });
}

/// Every item of a picture's menu is in sight when it opens, the last one too: that is the trash.
#[test]
fn window_grid_menu_is_whole() {
    with_library_page(async |opened_library| {
        opened_library.open_menu_on(&opened_library.paths[3]);
        opened_library.wait_until_settled().await;
        let is_scroller = |widget: &gtk::Widget| {
            widget.is_mapped()
                && widget.is::<gtk::ScrolledWindow>()
                && widget.ancestor(gtk::PopoverMenu::static_type()).is_some()
        };
        let menu_scroller = find_widget(opened_library.library_page.grid.upcast_ref(), &is_scroller)
            .and_downcast::<gtk::ScrolledWindow>();
        let menu_scroll = menu_scroller.expect("an open menu").vadjustment();
        assert!(
            menu_scroll.upper() > 200.0 && menu_scroll.upper() <= menu_scroll.page_size() + 0.5,
            "{} of {}",
            menu_scroll.page_size(),
            menu_scroll.upper()
        );
        opened_library.close_menu().await;
    });
}

/// With text twice as large in a narrow window, no word of a question, its buttons or a title is cut.
#[test]
fn window_grid_dialogs_are_whole_with_large_text() {
    with_library_page(async |opened_library| {
        // (More than twice: a monospaced font is wider than the one here.)
        gtk::Settings::default().unwrap().set_gtk_xft_dpi(5 * 96 * 1024 / 2);
        opened_library.window.set_default_size(440, 740);
        opened_library.choose(3);
        opened_library.wait_until_settled().await;
        for action in ["trash", "add-to-album", "tags", "rename"] {
            opened_library.choose(3);
            opened_library.wait_until_settled().await;
            opened_library.activate_picture_action(action);
            opened_library.wait_until_settled().await;
            let dialog = opened_library.window.visible_dialog().expect("a dialog");
            let is_cut = |widget: &gtk::Widget| {
                let is_label_cut = |label: &gtk::Label| {
                    let text_size = label.layout().pixel_size();
                    let right_edge = label
                        .compute_bounds(&opened_library.window)
                        .map_or(0.0, |bounds| bounds.x() + bounds.width());
                    label.layout().is_ellipsized()
                        || text_size.1 > label.height()
                        || right_edge > opened_library.window.width() as f32
                };
                widget.is_mapped() && widget.downcast_ref::<gtk::Label>().is_some_and(is_label_cut)
            };
            let cut_label = find_widget(dialog.upcast_ref(), &is_cut).and_downcast::<gtk::Label>();
            assert_eq!(cut_label.map(|label| label.label()), None, "{action}");
            dialog.force_close();
            opened_library.wait_until_settled().await;
        }
    });
}

/// A thumbnail made just before its picture was turned comes just after: it isn't shown the old way
/// round.
#[test]
fn window_grid_thumbnail_made_before_a_turn_is_made_again() {
    let temp_dir = TempDir::new("grid-turned");
    let folder = temp_dir.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let opened_library = OpenedLibrary::new(app, &folder, 1200).await;
        let (library_page, picture_path) = (&opened_library.library_page, &opened_library.paths[5]);
        let thumbnail_size = || library_page.kept_thumbnail_size(picture_path);
        assert_eq!(thumbnail_size(), Some((30, 20)));
        library_page.thumbnail_loader.request(picture_path, 5, None);
        // It is made, and waits to be put in the grid.
        std::thread::sleep(Duration::from_secs(1));
        let turn_picture = || {
            let result = apertiph_core::turn::turn_file(picture_path, 1);
            thumbnails::Cache::default().remove_thumbnails(picture_path);
            result.map(drop)
        };
        assert!(library_page.organiser.turn_log.turn_and_log(picture_path, 1, turn_picture).0.is_ok());
        library_page.reload_edits(std::slice::from_ref(picture_path));
        opened_library.wait_until_settled().await;
        assert_eq!(thumbnail_size(), Some((20, 30)));
    });
}

/// The grid shows a picture as its quick edits make it, and as it is again without them, also when
/// the thumbnail being made just then was of the older ones.
#[test]
fn window_grid_shows_quick_edits() {
    let temp_dir = TempDir::new("grid-edited");
    let folder = temp_dir.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let opened_library = OpenedLibrary::new(app, &folder, 1200).await;
        let (library_page, picture_path) = (&opened_library.library_page, &opened_library.paths[5]);
        let thumbnail_size = || library_page.kept_thumbnail_size(picture_path);
        let cropped_edits = |w, h| {
            let mut edits = apertiph_core::edits::Edits::new((30, 20));
            edits.set_crop(apertiph_core::edits::PixelRect { x: 0, y: 0, w, h });
            let fingerprint = library::whole_file_fingerprint(picture_path);
            Some(library::SavedEdits { svg: edits.to_svg(None), fingerprint })
        };
        let spoken_text = || {
            let pictures =
                library::pictures_in(&library_page.conn, &View::AllPictures, Default::default()).unwrap();
            library_page.spoken_text(
                pictures.iter().find(|listed_picture| listed_picture.path == *picture_path).unwrap(),
            )
        };
        assert_eq!(thumbnail_size(), Some((30, 20)));
        assert!(!spoken_text().contains(&t!("cell.edited")));
        library_page.organiser.save_edits(picture_path, cropped_edits(10, 8), |_| {});
        opened_library.wait_until_settled().await;
        assert_eq!(thumbnail_size(), Some((10, 8)));
        assert!(spoken_text().contains(&t!("cell.edited")));

        // One is made with the older edits, and waits to be put in the grid.
        library_page.thumbnail_loader.request(picture_path, 5, library_page.edits_of(picture_path));
        std::thread::sleep(Duration::from_secs(1));
        library::set_edits(&library_page.conn, picture_path, cropped_edits(12, 9).as_ref()).unwrap();
        library_page.refresh();
        opened_library.wait_until_settled().await;
        assert_eq!(thumbnail_size(), Some((12, 9)));

        // What other programs show is the file.
        let shared_thumbnail =
            thumbnails::Cache::default().get_or_make(picture_path, thumbnails::Size::Large).unwrap();
        assert_eq!(shared_thumbnail.dimensions(), (30, 20));
        library_page.organiser.save_edits(picture_path, None, |_| {});
        opened_library.wait_until_settled().await;
        assert_eq!(thumbnail_size(), Some((30, 20)));
    });
}

/// The user goes to another view just after giving an album another name: that view keeps its own name.
#[test]
fn window_grid_a_renamed_album_names_no_other_view() {
    let temp_dir = TempDir::new("grid-album");
    let folder = temp_dir.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let opened_library = OpenedLibrary::new(app, &folder, 1200).await;
        let library_page = &opened_library.library_page;
        let album_id = library::create_album(&library_page.conn, "Trip").unwrap().unwrap();
        library_page.set_shown_view(View::Album(album_id), "Trip".into());
        library_page.rename_album(album_id, "Summer".into());
        library_page.set_shown_view(View::AllPictures, t!("place.all"));
        opened_library.wait_until_settled().await;
        assert_eq!(*library_page.shown_view.borrow(), (View::AllPictures, t!("place.all")));
        library_page.show_album("Summer").unwrap();
        library_page.rename_album(album_id, "Winter".into());
        opened_library.wait_until_settled().await;
        assert_eq!(library_page.shown_view.borrow().1, "Winter");
    });
}
