//! Albums in the window: pictures outside the library's folders, missing ones, and those that won't
//! last. No file is touched. (Run by tests/grid.sh, as `window_tests`.)

use super::window_tests::{OpenedLibrary, with_library_page};
use super::*;
use crate::testutil::{TempDir, find_widget};
use apertiph_core::library::add_to_album::AddToAlbumPlan;

fn save_picture(path: &Path, red: u8) {
    image::RgbImage::from_pixel(30, 20, image::Rgb([red, 9, 9])).save(path).unwrap();
}

impl OpenedLibrary {
    /// What a screen reader says of the cell with the file `name`, and its marks: their texts and icon names.
    fn spoken_text_and_marks(&self, name: &str) -> (String, Vec<String>) {
        let shows_name = |list_item: &gtk::ListItem| {
            list_item
                .item()
                .and_then(|item| picture_of(&item))
                .is_some_and(|picture| picture.path.file_name().unwrap() == name)
        };
        let list_item = self
            .library_page
            .list_items
            .borrow()
            .iter()
            .filter_map(|weak_item| weak_item.upgrade())
            .find(shows_name)
            .expect("a cell");
        let cell = list_item.child().and_downcast::<gtk::Box>().unwrap();
        let mut mark_names = vec![];
        let mut next_mark = cell.last_child().and_then(|marks_box| marks_box.first_child());
        while let Some(mark) = next_mark {
            mark_names.extend(mark.downcast_ref::<gtk::Label>().map(|label| label.label().to_string()));
            mark_names.extend(
                mark.downcast_ref::<gtk::Image>()
                    .and_then(|image| image.icon_name())
                    .map(|icon_name| icon_name.to_string()),
            );
            next_mark = mark.next_sibling();
        }
        (list_item.accessible_label().to_string(), mark_names)
    }

    /// Does an action of an album's menu.
    fn activate_album_action(&self, action: &str, album: &str) {
        let album_id = library::album_named(&self.library_page.conn, album).unwrap().unwrap().id;
        self.library_page
            .page
            .activate_action(&format!("library.{action}"), Some(&album_id.to_variant()))
            .unwrap();
    }

    fn is_text_shown(&self, text: &str) -> bool {
        let is_match = |widget: &gtk::Widget| {
            widget.is_mapped()
                && widget.downcast_ref::<gtk::Label>().is_some_and(|label| label.label().contains(text))
        };
        find_widget(self.window.upcast_ref(), &is_match).is_some()
    }

    fn shown_names(&self) -> Vec<String> {
        self.library_page
            .shown_pictures_and_start_index()
            .0
            .iter()
            .map(|path| apertiph_core::fsx::name_of(path))
            .collect()
    }

    /// Waits until `condition` holds: until the scanner has found what another program did.
    async fn wait_until(&self, condition: impl Fn() -> bool) {
        for _ in 0..200 {
            if condition() {
                return self.wait_until_settled().await;
            }
            glib::timeout_future(Duration::from_millis(50)).await;
        }
        panic!("it doesn't come");
    }
}

#[test]
fn window_albums_follow_a_file_outside_the_library() {
    with_library_page(async |opened_library| {
        let library_page = &opened_library.library_page;
        let temp_dir = TempDir::new("albums-outside");
        let outside_folder = temp_dir.path().canonicalize().unwrap();
        let (shot_path, away_path) = (outside_folder.join("shot.png"), outside_folder.join("away.png"));
        save_picture(&shot_path, 200);
        save_picture(&outside_folder.join("replacement.png"), 100);
        let bytes = std::fs::read(&shot_path).unwrap();
        let plan = AddToAlbumPlan {
            album: "Trip".into(),
            files: vec![shot_path.clone(), opened_library.paths[3].clone()],
        };
        library_page.organiser.add_to_album(plan, None);
        opened_library.wait_until_settled().await;
        library_page.show_album("Trip").unwrap();
        opened_library.wait_until_settled().await;
        assert_eq!(opened_library.shown_names(), ["p03.png", "shot.png"]);
        let (spoken_text, mark_names) = opened_library.spoken_text_and_marks("shot.png");
        assert!(spoken_text.ends_with(&t!("cell.outside")), "{spoken_text}");
        assert_eq!(mark_names, ["apertiph-outside-symbolic"]);
        let icon_resource =
            "/io/github/ostropunk/Apertiph/icons/scalable/actions/apertiph-outside-symbolic.svg";
        assert!(gio::resources_get_info(icon_resource, gio::ResourceLookupFlags::NONE).is_ok());
        assert!(opened_library.spoken_text_and_marks("p03.png").1.is_empty());

        // Renamed by another program: nothing to do for the user.
        std::fs::rename(&shot_path, &away_path).unwrap();
        opened_library.wait_until(|| opened_library.shown_names() == ["away.png", "p03.png"]).await;
        // Gone: it says so, and doesn't open.
        std::fs::remove_file(&away_path).unwrap();
        opened_library.wait_until(|| opened_library.shown_names() == ["p03.png"]).await;
        assert_eq!(library_page.grid_items.n_items(), 2);
        let (spoken_text, mark_names) = opened_library.spoken_text_and_marks("away.png");
        assert!(spoken_text.contains(&t!("cell.missing_spoken")), "{spoken_text}");
        assert_eq!(mark_names[0], t!("cell.missing"));
        let opened_names: Rc<RefCell<Vec<String>>> = Rc::default();
        let names_in_handler = opened_names.clone();
        library_page.connect_open(move |files, index| {
            names_in_handler.borrow_mut().push(apertiph_core::fsx::name_of(&files[index]))
        });
        library_page.grid.emit_by_name::<()>("activate", &[&0u32]);
        opened_library.wait_until_settled().await;
        assert!(
            opened_library.is_text_shown(&t!("albums.missing_one", name = "away.png"))
                && opened_names.borrow().is_empty()
        );
        // The one after it opens as itself.
        library_page.grid.emit_by_name::<()>("activate", &[&1u32]);
        assert_eq!(*opened_names.borrow(), ["p03.png"]);
        // Nothing is offered that needs the file.
        opened_library.choose(1);
        opened_library.wait_until_settled().await;
        assert!(library_page.picture_menu_context().can_turn && library_page.turn_buttons.reveals_child());
        opened_library.choose(0);
        opened_library.wait_until_settled().await;
        let menu_context = library_page.picture_menu_context();
        assert!(
            menu_context.is_missing
                && !menu_context.can_turn
                && !menu_context.can_edit
                && !library_page.turn_buttons.reveals_child()
        );
        // What needs the file says that it is missing, and what doesn't works.
        opened_library.choose(0);
        opened_library.wait_until_settled().await;
        opened_library.activate_picture_action("trash");
        opened_library.wait_until_settled().await;
        assert!(opened_library.window.visible_dialog().is_none());
        assert!(opened_library.is_text_shown(&t!("albums.missing_one", name = "away.png")));
        opened_library.activate_picture_action("rate-4");
        opened_library.wait_until_settled().await;
        assert_eq!(library::marks_of(&library_page.conn, &away_path).unwrap().unwrap().rating, 4);

        // Find File: another file takes its place, and Undo takes that back. (The rating is taken away first,
        // so that only the album keeps the picture in the library.)
        opened_library.activate_picture_action("rate-0");
        opened_library.wait_until_settled().await;
        library_page.organiser.relink_missing(away_path.clone(), outside_folder.join("replacement.png"));
        opened_library.wait_until_settled().await;
        assert_eq!(opened_library.shown_names(), ["p03.png", "replacement.png"]);
        // (Long enough for the scanner to watch that one instead.)
        glib::timeout_future(Duration::from_secs(4)).await;
        opened_library.undo().await;
        assert_eq!(
            (opened_library.shown_names(), library_page.grid_items.n_items()),
            (vec!["p03.png".to_string()], 2)
        );
        glib::timeout_future(Duration::from_secs(2)).await;
        // It is there again.
        std::fs::write(&away_path, bytes).unwrap();
        opened_library.wait_until(|| opened_library.shown_names() == ["away.png", "p03.png"]).await;
        // Taken out, and the album deleted: the files are where they were.
        opened_library.choose(0);
        opened_library.wait_until_settled().await;
        opened_library.activate_picture_action("remove-from-album");
        opened_library.wait_until_settled().await;
        assert_eq!(opened_library.shown_names(), ["p03.png"]);
        opened_library.activate_album_action("delete-album", "Trip");
        opened_library.wait_until_settled().await;
        opened_library.press_button(&t!("albums.delete")).await;
        assert!(library::all_albums(&library_page.conn).unwrap().is_empty());
        assert!(away_path.exists() && opened_library.paths.iter().all(|path| path.exists()));
    });
}

#[test]
fn window_albums_save_what_wont_last_first() {
    with_library_page(async |opened_library| {
        let library_page = &opened_library.library_page;
        let viewer_cache = glib::user_cache_dir().join("viewer");
        std::fs::create_dir_all(&viewer_cache).unwrap();
        let viewer_cache = viewer_cache.canonicalize().unwrap();
        let temporary_path = viewer_cache.join("p00.png"); // the library has another with that name
        save_picture(&temporary_path, 150);
        let plan = AddToAlbumPlan {
            album: "Trip".into(),
            files: vec![temporary_path.clone(), opened_library.paths[1].clone()],
        };
        let answers: Rc<RefCell<Vec<String>>> = Rc::default();
        let add_to_album = |plan: &AddToAlbumPlan| {
            let answers = answers.clone();
            library_page.organiser.add_to_album(
                plan.clone(),
                Some(Box::new(move |result| {
                    answers.borrow_mut().push(result.map_or_else(|e| e, |(text, _)| text))
                })),
            );
        };
        add_to_album(&plan);
        opened_library.wait_until_settled().await;
        assert!(opened_library.is_text_shown(&t!("albums.temporary_one", name = "p00.png")));
        opened_library.press_button(&t!("common.cancel")).await;
        assert_eq!(answers.take(), [t!("albums.cancelled")]);
        assert!(library::all_albums(&library_page.conn).unwrap().is_empty());

        let library_folder = opened_library.paths[0].parent().unwrap().to_path_buf();
        let old_bytes = std::fs::read(&opened_library.paths[0]).unwrap();
        library_page.organiser.save_then_add_to_album(
            plan.clone(),
            vec![temporary_path.clone()],
            library_folder.clone(),
            None,
        );
        opened_library.wait_until_settled().await;
        library_page.show_album("Trip").unwrap();
        opened_library.wait_until_settled().await;
        assert_eq!(opened_library.shown_names(), ["p00 (2).png", "p01.png"]);
        let copied_path = library_folder.join("p00 (2).png");
        assert!(std::fs::read(&copied_path).unwrap() == std::fs::read(&temporary_path).unwrap());
        assert!(std::fs::read(&opened_library.paths[0]).unwrap() == old_bytes, "never over another");
        // The album first, then the copy that was saved for it.
        opened_library.undo().await;
        assert!(library::all_albums(&library_page.conn).unwrap().is_empty() && copied_path.exists());
        opened_library.undo().await;
        assert!(!copied_path.exists() && temporary_path.exists());
    });
}

/// The question before the trash says what else the file is in; its place is kept for Undo.
#[test]
fn window_albums_the_trash_says_how_many() {
    with_library_page(async |opened_library| {
        let library_page = &opened_library.library_page;
        for album_name in ["One", "Two"] {
            let plan = AddToAlbumPlan { album: album_name.into(), files: opened_library.paths[..3].to_vec() };
            library_page.organiser.add_to_album(plan, None);
        }
        opened_library.wait_until_settled().await;
        library_page.show_album("One").unwrap();
        opened_library.choose(1);
        opened_library.wait_until_settled().await;
        opened_library.activate_picture_action("trash");
        opened_library.wait_until_settled().await;
        assert!(opened_library.is_text_shown(&tn!("files.trash_one_in_albums", 2)));
        opened_library.press_button(&tn!("menu.trash", 1)).await;
        assert_eq!(
            (opened_library.shown_names().len(), library_page.grid_items.n_items()),
            (2, 2),
            "not shown as missing"
        );
        opened_library.undo().await;
        assert_eq!(opened_library.shown_names(), ["p00.png", "p01.png", "p02.png"]);
        assert_eq!(
            library::marks_of(&library_page.conn, &opened_library.paths[1]).unwrap().unwrap().albums,
            ["One", "Two"]
        );
    });
}

/// Albums in an album: made there, listed below it, their pictures shown in it, moved, and deleted with
/// the one around them.
#[test]
fn window_albums_in_albums() {
    with_library_page(async |opened_library| {
        let library_page = &opened_library.library_page;
        let sidebar_rows = || {
            let sidebar_tree =
                library_page.sidebar_selection.model().and_downcast::<gtk::TreeListModel>().unwrap();
            let tree_rows = (0..sidebar_tree.n_items()).filter_map(|i| sidebar_tree.row(i));
            tree_rows
                .map(|row| (row.depth(), sidebar_entry_of(row.upcast_ref()).unwrap().label()))
                .collect::<Vec<_>>()
        };
        let expected_row = |depth, name: &str| (depth, name.to_string());
        // What the button above the pictures says, and its menu.
        let sub_album_button_state = || {
            let menu = library_page
                .sub_album_button
                .menu_model()
                .filter(|_| library_page.sub_album_button.is_visible())?;
            let item_label =
                |i| menu.item_attribute_value(i, gio::MENU_ATTRIBUTE_LABEL, None)?.get::<String>();
            Some((
                library_page.sub_album_button.label()?.to_string(),
                (0..menu.n_items()).filter_map(item_label).collect::<Vec<_>>(),
            ))
        };
        let count_in_album =
            |full_name| library::album_named(&library_page.conn, full_name).unwrap().unwrap().count;
        let shown_title = || library_page.view_title.title().to_string();
        let enter_album_name = async |name: &str| {
            let entry = find_widget(opened_library.window.upcast_ref(), &|widget| {
                widget.is_mapped() && widget.is::<gtk::Entry>()
            });
            entry.and_downcast::<gtk::Entry>().expect("a place for the name").set_text(name);
            opened_library.press_button(&t!("albums.make")).await;
        };
        let choose_album = async |full_name: &str| {
            let is_match = |widget: &gtk::Widget| {
                widget.is_mapped()
                    && widget.downcast_ref::<adw::ActionRow>().is_some_and(|row| row.title() == full_name)
            };
            let row =
                find_widget(opened_library.window.upcast_ref(), &is_match).and_downcast::<adw::ActionRow>();
            let button = row.and_then(|row| row.activatable_widget()).and_downcast::<gtk::Button>();
            button.unwrap_or_else(|| panic!("a row “{full_name}”")).emit_clicked();
            opened_library.wait_until_settled().await;
        };
        for (album_name, picture_range) in [("Comics", 0..1), ("Hero", 1..4)] {
            let plan = AddToAlbumPlan {
                album: album_name.into(),
                files: opened_library.paths[picture_range].to_vec(),
            };
            library_page.organiser.add_to_album(plan, None);
        }
        opened_library.wait_until_settled().await;
        library_page.show_album("Comics").unwrap();
        opened_library.wait_until_settled().await;
        assert_eq!(sidebar_rows(), [expected_row(0, "Comics"), expected_row(0, "Hero")]);

        // A new one in the album shown: it shows, below the one it is in.
        opened_library.activate_album_action("new-sub-album", "Comics");
        opened_library.wait_until_settled().await;
        assert!(opened_library.is_text_shown(&t!("albums.new_sub_title", name = "Comics")));
        enter_album_name("Zorro").await;
        assert_eq!(
            (shown_title(), sidebar_rows()),
            (
                "Zorro".into(),
                vec![expected_row(0, "Comics"), expected_row(1, "Zorro"), expected_row(0, "Hero")]
            )
        );

        // One there was before goes in too.
        opened_library.activate_album_action("move-album", "Hero");
        opened_library.wait_until_settled().await;
        assert!(!opened_library.is_text_shown(&t!("albums.in_none")), "it is in none already");
        choose_album("Comics").await;
        library_page.show_album("Comics").unwrap();
        opened_library.wait_until_settled().await;
        assert_eq!(
            sidebar_rows(),
            [expected_row(0, "Comics"), expected_row(1, "Hero"), expected_row(1, "Zorro")]
        );
        assert_eq!(
            opened_library.shown_names(),
            ["p00.png", "p01.png", "p02.png", "p03.png"],
            "those of the albums in it too"
        );
        assert_eq!(
            (library_page.tile_count(), library_page.view_title.subtitle()),
            (0, tn!("count.pictures", 4).into())
        );
        library_page.page.activate_action("library.select-all", None).unwrap();
        assert_eq!(library_page.chosen_paths(), opened_library.paths[..4]);
        // Out of the outer one: out of the inner too, or it would still show. And back with Undo.
        opened_library.choose(1);
        opened_library.wait_until_settled().await;
        opened_library.activate_picture_action("remove-from-album");
        opened_library.wait_until_settled().await;
        assert_eq!((opened_library.shown_names().len(), count_in_album("Hero")), (3, 2));
        assert!(
            opened_library.is_text_shown(&t!(
                "marks.taken_out_of_albums",
                pictures = t!("count.named", name = "p01.png")
            ))
        );
        opened_library.undo().await;
        assert_eq!((opened_library.shown_names().len(), count_in_album("Hero")), (4, 3));

        // Narrowed down to one of them, and back: the button stays, the sidebar follows.
        let all_label = t!("albums.all_in", name = "Comics");
        let menu_labels = vec![all_label.clone(), "Hero".into(), "Zorro".into()];
        assert_eq!(sub_album_button_state(), Some((all_label.clone(), menu_labels.clone())));
        let album_id = |full_name| library::album_named(&library_page.conn, full_name).unwrap().unwrap().id;
        let activate_for_album = |action: &str, full_name| {
            library_page.page.activate_action(action, Some(&album_id(full_name).to_variant())).unwrap()
        };
        activate_for_album("library.narrow-to", "Hero");
        opened_library.wait_until_settled().await;
        assert_eq!(
            (shown_title(), opened_library.shown_names().len(), sub_album_button_state()),
            ("Hero".into(), 3, Some(("Hero".into(), menu_labels)))
        );
        assert_eq!(library_page.chosen_sidebar_entry().unwrap().label(), "Hero");
        assert_eq!(library_page.sub_album_action.state().unwrap().get(), Some(album_id("Hero")));
        // Its menu stays open while the library changes.
        library_page.sub_album_button.popup();
        opened_library.wait_until_settled().await;
        library_page.refresh();
        opened_library.wait_until_settled().await;
        assert!(library_page.sub_album_button.popover().unwrap().is_mapped());
        library_page.sub_album_button.popdown();
        opened_library.wait_until_settled().await;
        activate_for_album("library.narrow-to", "Comics");
        opened_library.wait_until_settled().await;
        assert_eq!((shown_title(), sub_album_button_state().unwrap().0), ("Comics".into(), all_label));
        // From a picture to the album it was put in, where it is still chosen.
        opened_library.choose(0);
        opened_library.wait_until_settled().await;
        assert!(library_page.albums_to_go_to().is_empty(), "only in the one shown");
        opened_library.choose(2);
        opened_library.wait_until_settled().await;
        assert_eq!(
            library_page.albums_to_go_to().iter().map(|album| album.full_name()).collect::<Vec<_>>(),
            ["Comics › Hero"]
        );
        activate_for_album("library.go-to-album", "Hero");
        opened_library.wait_until_settled().await;
        assert_eq!(
            (shown_title(), library_page.chosen_paths()),
            ("Hero".into(), opened_library.paths[2..3].to_vec())
        );
        library_page.show_view(View::AllPictures, t!("place.all"));
        opened_library.wait_until_settled().await;
        assert_eq!(sub_album_button_state(), None);
        library_page.show_album("Hero").unwrap();
        opened_library.wait_until_settled().await;
        // Renamed from the outside: the one shown stays.
        let zorro_id = library::album_named(&library_page.conn, "Zorro").unwrap().unwrap().id;
        library_page.rename_album(zorro_id, "Zorro 2".into());
        opened_library.wait_until_settled().await;
        assert_eq!((shown_title(), sidebar_rows()[2].clone()), ("Hero".into(), expected_row(1, "Zorro 2")));

        // Deleted while one in it shows: both go, the pictures stay, and the one around them shows.
        opened_library.activate_album_action("new-sub-album", "Hero");
        opened_library.wait_until_settled().await;
        enter_album_name("Inner").await;
        assert_eq!((shown_title(), sidebar_rows()[2].clone()), ("Inner".into(), expected_row(2, "Inner")));
        opened_library.activate_album_action("delete-album", "Hero");
        opened_library.wait_until_settled().await;
        assert!(opened_library.is_text_shown(&tn!("albums.delete_those_in_it", 1)));
        assert!(opened_library.is_text_shown(&t!("albums.delete_keeps_in", name = "Comics")));
        opened_library.press_button(&t!("albums.delete")).await;
        assert_eq!(
            (shown_title(), sidebar_rows()),
            ("Comics".into(), vec![expected_row(0, "Comics"), expected_row(1, "Zorro 2")])
        );
        assert_eq!(opened_library.shown_names().len(), 4);
        // Without pictures or one around it, nothing is said of them.
        opened_library.activate_album_action("delete-album", "Zorro 2");
        opened_library.wait_until_settled().await;
        assert!(!opened_library.is_text_shown(&t!("albums.delete_keeps_in", name = "Comics")));
        assert!(!opened_library.is_text_shown(&tn!("albums.delete_those_in_it", 1)));
        opened_library.press_button(&t!("albums.delete")).await;
        opened_library.activate_album_action("delete-album", "Comics");
        opened_library.wait_until_settled().await;
        opened_library.press_button(&t!("albums.delete")).await;
        assert_eq!((shown_title(), sidebar_rows()), (LibraryTab::Albums.title(), vec![]), "no album is left");
        library_page.show_view(View::AllPictures, t!("place.all"));
        opened_library.wait_until_settled().await;
        assert_eq!(
            opened_library.shown_names().len(),
            opened_library.paths.len(),
            "every picture is in the library still"
        );
        for (album_name, picture_range) in [("Hero", 1..4), ("Zorro 2", 0..0)] {
            let album_id = library::create_album_in(&library_page.conn, album_name, None).unwrap().unwrap();
            library::add_to_album(&library_page.conn, album_id, &opened_library.paths[picture_range])
                .unwrap();
        }
        library_page.refresh();
        library_page.show_album("Hero").unwrap();
        opened_library.wait_until_settled().await;

        // And out of one again.
        opened_library.activate_album_action("move-album", "Zorro 2");
        opened_library.wait_until_settled().await;
        choose_album("Hero").await;
        opened_library.activate_album_action("move-album", "Zorro 2");
        opened_library.wait_until_settled().await;
        assert!(opened_library.is_text_shown(&t!("albums.now_in", name = "Hero")));
        choose_album(&t!("albums.in_none")).await;
        assert_eq!(sidebar_rows(), [expected_row(0, "Hero"), expected_row(0, "Zorro 2")]);

        // The same name in two albums; asked for by name, the user is told the ways.
        for album_name in ["Hero", "Zorro 2"] {
            opened_library.activate_album_action("new-sub-album", album_name);
            opened_library.wait_until_settled().await;
            enter_album_name("Covers").await;
            assert_eq!(shown_title(), "Covers");
        }
        assert_eq!(
            sidebar_rows(),
            [
                expected_row(0, "Hero"),
                expected_row(1, "Covers"),
                expected_row(0, "Zorro 2"),
                expected_row(1, "Covers")
            ]
        );
        assert!(library_page.show_album("Covers").unwrap_err().contains("Hero › Covers, Zorro 2 › Covers"));
        library_page.show_album("Hero/Covers").unwrap();
        opened_library.activate_album_action("move-album", "Hero/Covers");
        opened_library.wait_until_settled().await;
        choose_album("Zorro 2").await;
        assert!(opened_library.is_text_shown(&t!("albums.name_taken_in", to = "Zorro 2", name = "Covers")));
        // Picked in the list, pictures go into that one.
        library_page.show_album("Hero").unwrap();
        opened_library.choose(0);
        opened_library.wait_until_settled().await;
        opened_library.activate_picture_action("add-to-album");
        opened_library.wait_until_settled().await;
        choose_album("Zorro 2 › Covers").await;
        let count_in_album_now =
            |full_name| library::album_named(&library_page.conn, full_name).unwrap().unwrap().count;
        assert_eq!(["Hero/Covers", "Zorro 2/Covers", "Zorro 2"].map(count_in_album_now), [0, 1, 1]);
        // Deleted, it leaves its picture to the one around it, and the question says so.
        opened_library.activate_album_action("delete-album", "Zorro 2/Covers");
        opened_library.wait_until_settled().await;
        assert!(opened_library.is_text_shown(&t!("albums.delete_keeps_in", name = "Zorro 2")));
        opened_library.press_button(&t!("albums.delete")).await;
        assert_eq!((shown_title(), count_in_album_now("Zorro 2")), ("Hero".into(), 1));
        assert!(opened_library.paths.iter().all(|path| path.exists()));
    });
}
