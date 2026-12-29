//! Albums in the window: pictures outside the library's folders, missing ones, and those that won't
//! last. No file is touched. (Run by tests/grid.sh, as `window_tests`.)

use super::window_tests::{Opened, with_the_grid};
use super::*;
use crate::testutil::{TempDir, find};
use apertiph_core::library::add_to_album::Plan;

fn picture(path: &Path, seed: u8) {
    image::RgbImage::from_pixel(30, 20, image::Rgb([seed, 9, 9])).save(path).unwrap();
}

impl Opened {
    /// What a screen reader hears of the cell showing `name`, and the words and pictures under it.
    fn cell(&self, name: &str) -> (String, Vec<String>) {
        let is_it = |i: &gtk::ListItem| {
            i.item().and_then(|o| picture_of(&o)).is_some_and(|p| p.path.file_name().unwrap() == name)
        };
        let item = self.view.cells.borrow().iter().filter_map(|c| c.upgrade()).find(is_it).expect("a cell");
        let cell = item.child().and_downcast::<gtk::Box>().unwrap();
        let mut under = vec![];
        let mut mark = cell.last_child().and_then(|marks| marks.first_child());
        while let Some(m) = mark {
            under.extend(m.downcast_ref::<gtk::Label>().map(|l| l.label().to_string()));
            under.extend(m.downcast_ref::<gtk::Image>().and_then(|i| i.icon_name()).map(|n| n.to_string()));
            mark = m.next_sibling();
        }
        (item.accessible_label().to_string(), under)
    }

    /// An item of an album's menu.
    fn album_act(&self, action: &str, album: &str) {
        let id = library::album_named(&self.view.conn, album).unwrap().unwrap().id;
        self.view.page.activate_action(&format!("library.{action}"), Some(&id.to_variant())).unwrap();
    }

    fn shows(&self, text: &str) -> bool {
        let is_it = |w: &gtk::Widget| {
            w.is_mapped() && w.downcast_ref::<gtk::Label>().is_some_and(|l| l.label().contains(text))
        };
        find(self.window.upcast_ref(), &is_it).is_some()
    }

    fn names(&self) -> Vec<String> {
        self.view.shown_pictures().0.iter().map(|p| apertiph_core::fsx::name_of(p)).collect()
    }

    /// Until the scanner has found what another program did.
    async fn until(&self, is_so: impl Fn() -> bool) {
        for _ in 0..200 {
            if is_so() {
                return self.a_moment().await;
            }
            glib::timeout_future(Duration::from_millis(50)).await;
        }
        panic!("it doesn't come");
    }
}

#[test]
fn window_albums_follow_a_file_outside_the_library() {
    with_the_grid(async |o| {
        let view = &o.view;
        let other = TempDir::new("albums-outside");
        let out = other.path().canonicalize().unwrap();
        let (shot, away) = (out.join("shot.png"), out.join("away.png"));
        picture(&shot, 200);
        picture(&out.join("replacement.png"), 100);
        let bytes = std::fs::read(&shot).unwrap();
        let plan = Plan { album: "Trip".into(), files: vec![shot.clone(), o.paths[3].clone()] };
        view.organiser.add_to_album(plan, None);
        o.a_moment().await;
        view.show_album("Trip").unwrap();
        o.a_moment().await;
        assert_eq!(o.names(), ["p03.png", "shot.png"]);
        let (spoken, under) = o.cell("shot.png");
        assert!(spoken.ends_with(&t!("cell.outside")), "{spoken}");
        assert_eq!(under, ["apertiph-outside-symbolic"]);
        let icon = "/io/github/ostropunk/Apertiph/icons/scalable/actions/apertiph-outside-symbolic.svg";
        assert!(gio::resources_get_info(icon, gio::ResourceLookupFlags::NONE).is_ok());
        assert!(o.cell("p03.png").1.is_empty());

        // Renamed by another program: nothing to do for the user.
        std::fs::rename(&shot, &away).unwrap();
        o.until(|| o.names() == ["away.png", "p03.png"]).await;
        // Gone: it says so, and doesn't open.
        std::fs::remove_file(&away).unwrap();
        o.until(|| o.names() == ["p03.png"]).await;
        assert_eq!(view.pictures.n_items(), 2);
        let (spoken, under) = o.cell("away.png");
        assert!(spoken.contains(&t!("cell.missing_spoken")), "{spoken}");
        assert_eq!(under[0], t!("cell.missing"));
        let opened: Rc<RefCell<Vec<String>>> = Rc::default();
        let log = opened.clone();
        view.connect_open(move |files, i| log.borrow_mut().push(apertiph_core::fsx::name_of(&files[i])));
        view.grid.emit_by_name::<()>("activate", &[&0u32]);
        o.a_moment().await;
        assert!(o.shows(&t!("albums.missing_one", name = "away.png")) && opened.borrow().is_empty());
        // The one after it opens as itself.
        view.grid.emit_by_name::<()>("activate", &[&1u32]);
        assert_eq!(*opened.borrow(), ["p03.png"]);
        // Nothing is offered that needs the file.
        o.choose(1);
        o.a_moment().await;
        assert!(view.menu_for().rotate && view.rotate.reveals_child());
        o.choose(0);
        o.a_moment().await;
        let menu = view.menu_for();
        assert!(menu.missing && !menu.rotate && !menu.edit && !view.rotate.reveals_child());
        // What needs the file says that it is missing, and what doesn't works.
        o.choose(0);
        o.a_moment().await;
        o.act("trash");
        o.a_moment().await;
        assert!(o.window.visible_dialog().is_none());
        assert!(o.shows(&t!("albums.missing_one", name = "away.png")));
        o.act("rate-4");
        o.a_moment().await;
        assert_eq!(library::marks(&view.conn, &away).unwrap().unwrap().rating, 4);

        // Pointed out: another file, in its place; and back. (With nothing but the album to be known by.)
        o.act("rate-0");
        o.a_moment().await;
        view.organiser.point_to(away.clone(), out.join("replacement.png"));
        o.a_moment().await;
        assert_eq!(o.names(), ["p03.png", "replacement.png"]);
        // (Long enough for the scanner to watch that one instead.)
        glib::timeout_future(Duration::from_secs(4)).await;
        o.undo().await;
        assert_eq!((o.names(), view.pictures.n_items()), (vec!["p03.png".to_string()], 2));
        glib::timeout_future(Duration::from_secs(2)).await;
        // It is there again.
        std::fs::write(&away, bytes).unwrap();
        o.until(|| o.names() == ["away.png", "p03.png"]).await;
        // Taken out, and the album deleted: the files are where they were.
        o.choose(0);
        o.a_moment().await;
        o.act("remove-from-album");
        o.a_moment().await;
        assert_eq!(o.names(), ["p03.png"]);
        o.album_act("delete-album", "Trip");
        o.a_moment().await;
        o.press(&t!("albums.delete")).await;
        assert!(library::albums(&view.conn).unwrap().is_empty());
        assert!(away.exists() && o.paths.iter().all(|p| p.exists()));
    });
}

#[test]
fn window_albums_save_what_wont_last_first() {
    with_the_grid(async |o| {
        let view = &o.view;
        let cache = glib::user_cache_dir().join("viewer");
        std::fs::create_dir_all(&cache).unwrap();
        let cache = cache.canonicalize().unwrap();
        let temporary = cache.join("p00.png"); // the library has another with that name
        picture(&temporary, 150);
        let plan = Plan { album: "Trip".into(), files: vec![temporary.clone(), o.paths[1].clone()] };
        let said: Rc<RefCell<Vec<String>>> = Rc::default();
        let add = |plan: &Plan| {
            let said = said.clone();
            view.organiser.add_to_album(
                plan.clone(),
                Some(Box::new(move |r| said.borrow_mut().push(r.map_or_else(|e| e, |(text, _)| text)))),
            );
        };
        add(&plan);
        o.a_moment().await;
        assert!(o.shows(&t!("albums.temporary_one", name = "p00.png")));
        o.press(&t!("common.cancel")).await;
        assert_eq!(said.take(), [t!("albums.cancelled")]);
        assert!(library::albums(&view.conn).unwrap().is_empty());

        let library_folder = o.paths[0].parent().unwrap().to_path_buf();
        let own = std::fs::read(&o.paths[0]).unwrap();
        view.organiser.save_then_add(plan.clone(), vec![temporary.clone()], library_folder.clone(), None);
        o.a_moment().await;
        view.show_album("Trip").unwrap();
        o.a_moment().await;
        assert_eq!(o.names(), ["p00 (2).png", "p01.png"]);
        let copy = library_folder.join("p00 (2).png");
        assert!(std::fs::read(&copy).unwrap() == std::fs::read(&temporary).unwrap());
        assert!(std::fs::read(&o.paths[0]).unwrap() == own, "never over another");
        // The album first, then the copy that was saved for it.
        o.undo().await;
        assert!(library::albums(&view.conn).unwrap().is_empty() && copy.exists());
        o.undo().await;
        assert!(!copy.exists() && temporary.exists());
    });
}

/// The question before the trash says what else the file is in; its place is kept for Undo.
#[test]
fn window_albums_the_trash_says_how_many() {
    with_the_grid(async |o| {
        let view = &o.view;
        for album in ["One", "Two"] {
            let plan = Plan { album: album.into(), files: o.paths[..3].to_vec() };
            view.organiser.add_to_album(plan, None);
        }
        o.a_moment().await;
        view.show_album("One").unwrap();
        o.choose(1);
        o.a_moment().await;
        o.act("trash");
        o.a_moment().await;
        assert!(o.shows(&tn!("files.trash_one_in_albums", 2)));
        o.press(&tn!("menu.trash", 1)).await;
        assert_eq!((o.names().len(), view.pictures.n_items()), (2, 2), "not shown as missing");
        o.undo().await;
        assert_eq!(o.names(), ["p00.png", "p01.png", "p02.png"]);
        assert_eq!(library::marks(&view.conn, &o.paths[1]).unwrap().unwrap().albums, ["One", "Two"]);
    });
}

/// Albums in an album: made there, listed below it, their pictures shown in it, moved, and deleted with
/// the one around them.
#[test]
fn window_albums_in_albums() {
    with_the_grid(async |o| {
        let view = &o.view;
        let rows = || {
            let model = view.sidebar_sel.model().and_downcast::<gtk::TreeListModel>().unwrap();
            let rows = (0..model.n_items()).filter_map(|i| model.row(i));
            rows.map(|r| (r.depth(), place_of(r.upcast_ref()).unwrap().label())).collect::<Vec<_>>()
        };
        let row = |depth, name: &str| (depth, name.to_string());
        // What the button above the pictures says, and its menu.
        let narrowing = || {
            let menu = view.narrow.menu_model().filter(|_| view.narrow.is_visible())?;
            let label = |i| menu.item_attribute_value(i, gio::MENU_ATTRIBUTE_LABEL, None)?.get::<String>();
            Some((
                view.narrow.label()?.to_string(),
                (0..menu.n_items()).filter_map(label).collect::<Vec<_>>(),
            ))
        };
        let count_of = |way| library::album_named(&view.conn, way).unwrap().unwrap().count;
        let shown = || view.title.title().to_string();
        let name_it = async |name: &str| {
            let entry = find(o.window.upcast_ref(), &|w| w.is_mapped() && w.is::<gtk::Entry>());
            entry.and_downcast::<gtk::Entry>().expect("a place for the name").set_text(name);
            o.press(&t!("albums.make")).await;
        };
        let choose_album = async |way: &str| {
            let is_it = |w: &gtk::Widget| {
                w.is_mapped() && w.downcast_ref::<adw::ActionRow>().is_some_and(|r| r.title() == way)
            };
            let row = find(o.window.upcast_ref(), &is_it).and_downcast::<adw::ActionRow>();
            let button = row.and_then(|r| r.activatable_widget()).and_downcast::<gtk::Button>();
            button.unwrap_or_else(|| panic!("a row “{way}”")).emit_clicked();
            o.a_moment().await;
        };
        for (album, pictures) in [("Comics", 0..1), ("Hero", 1..4)] {
            let plan = Plan { album: album.into(), files: o.paths[pictures].to_vec() };
            view.organiser.add_to_album(plan, None);
        }
        o.a_moment().await;
        view.show_album("Comics").unwrap();
        o.a_moment().await;
        assert_eq!(rows(), [row(0, "Comics"), row(0, "Hero")]);

        // A new one in the album shown: it shows, below the one it is in.
        o.album_act("new-sub-album", "Comics");
        o.a_moment().await;
        assert!(o.shows(&t!("albums.new_sub_title", name = "Comics")));
        name_it("Zorro").await;
        assert_eq!(
            (shown(), rows()),
            ("Zorro".into(), vec![row(0, "Comics"), row(1, "Zorro"), row(0, "Hero")])
        );

        // One there was before goes in too.
        o.album_act("move-album", "Hero");
        o.a_moment().await;
        assert!(!o.shows(&t!("albums.in_none")), "it is in none already");
        choose_album("Comics").await;
        view.show_album("Comics").unwrap();
        o.a_moment().await;
        assert_eq!(rows(), [row(0, "Comics"), row(1, "Hero"), row(1, "Zorro")]);
        assert_eq!(o.names(), ["p00.png", "p01.png", "p02.png", "p03.png"], "those of the albums in it too");
        assert_eq!((view.tile_count(), view.title.subtitle()), (0, tn!("count.pictures", 4).into()));
        view.page.activate_action("library.select-all", None).unwrap();
        assert_eq!(view.selected_paths(), o.paths[..4]);
        // Out of the outer one: out of the inner too, or it would still show. And back with Undo.
        o.choose(1);
        o.a_moment().await;
        o.act("remove-from-album");
        o.a_moment().await;
        assert_eq!((o.names().len(), count_of("Hero")), (3, 2));
        assert!(o.shows(&t!("marks.taken_out_of_albums", pictures = t!("count.named", name = "p01.png"))));
        o.undo().await;
        assert_eq!((o.names().len(), count_of("Hero")), (4, 3));

        // Narrowed down to one of them, and back: the button stays, the sidebar follows.
        let all = t!("albums.all_in", name = "Comics");
        let choices = vec![all.clone(), "Hero".into(), "Zorro".into()];
        assert_eq!(narrowing(), Some((all.clone(), choices.clone())));
        let id = |way| library::album_named(&view.conn, way).unwrap().unwrap().id;
        let go = |action: &str, way| view.page.activate_action(action, Some(&id(way).to_variant())).unwrap();
        go("library.narrow-to", "Hero");
        o.a_moment().await;
        assert_eq!(
            (shown(), o.names().len(), narrowing()),
            ("Hero".into(), 3, Some(("Hero".into(), choices)))
        );
        assert_eq!(view.selected_place().unwrap().label(), "Hero");
        assert_eq!(view.narrow_action.state().unwrap().get(), Some(id("Hero")));
        // Its menu stays open while the library changes.
        view.narrow.popup();
        o.a_moment().await;
        view.refresh();
        o.a_moment().await;
        assert!(view.narrow.popover().unwrap().is_mapped());
        view.narrow.popdown();
        o.a_moment().await;
        go("library.narrow-to", "Comics");
        o.a_moment().await;
        assert_eq!((shown(), narrowing().unwrap().0), ("Comics".into(), all));
        // From a picture to the album it was put in, where it is still chosen.
        o.choose(0);
        o.a_moment().await;
        assert!(view.albums_to_go_to().is_empty(), "only in the one shown");
        o.choose(2);
        o.a_moment().await;
        assert_eq!(view.albums_to_go_to().iter().map(|a| a.way()).collect::<Vec<_>>(), ["Comics › Hero"]);
        go("library.go-to-album", "Hero");
        o.a_moment().await;
        assert_eq!((shown(), view.selected_paths()), ("Hero".into(), o.paths[2..3].to_vec()));
        view.show_view(View::All, t!("place.all"));
        o.a_moment().await;
        assert_eq!(narrowing(), None);
        view.show_album("Hero").unwrap();
        o.a_moment().await;
        // Renamed from the outside: the one shown stays.
        let zorro = library::album_named(&view.conn, "Zorro").unwrap().unwrap().id;
        view.rename_album(zorro, "Zorro 2".into());
        o.a_moment().await;
        assert_eq!((shown(), rows()[2].clone()), ("Hero".into(), row(1, "Zorro 2")));

        // Deleted while one in it shows: both go, the pictures stay, and the one around them shows.
        o.album_act("new-sub-album", "Hero");
        o.a_moment().await;
        name_it("Inner").await;
        assert_eq!((shown(), rows()[2].clone()), ("Inner".into(), row(2, "Inner")));
        o.album_act("delete-album", "Hero");
        o.a_moment().await;
        assert!(o.shows(&tn!("albums.delete_those_in_it", 1)));
        assert!(o.shows(&t!("albums.delete_keeps_in", name = "Comics")));
        o.press(&t!("albums.delete")).await;
        assert_eq!((shown(), rows()), ("Comics".into(), vec![row(0, "Comics"), row(1, "Zorro 2")]));
        assert_eq!(o.names().len(), 4);
        // Without pictures or one around it, nothing is said of them.
        o.album_act("delete-album", "Zorro 2");
        o.a_moment().await;
        assert!(!o.shows(&t!("albums.delete_keeps_in", name = "Comics")));
        assert!(!o.shows(&tn!("albums.delete_those_in_it", 1)));
        o.press(&t!("albums.delete")).await;
        o.album_act("delete-album", "Comics");
        o.a_moment().await;
        o.press(&t!("albums.delete")).await;
        assert_eq!((shown(), rows()), (Tab::Albums.title(), vec![]), "no album is left");
        view.show_view(View::All, t!("place.all"));
        o.a_moment().await;
        assert_eq!(o.names().len(), o.paths.len(), "every picture is in the library still");
        for (album, pictures) in [("Hero", 1..4), ("Zorro 2", 0..0)] {
            let id = library::create_album_in(&view.conn, album, None).unwrap().unwrap();
            library::add_to_album(&view.conn, id, &o.paths[pictures]).unwrap();
        }
        view.refresh();
        view.show_album("Hero").unwrap();
        o.a_moment().await;

        // And out of one again.
        o.album_act("move-album", "Zorro 2");
        o.a_moment().await;
        choose_album("Hero").await;
        o.album_act("move-album", "Zorro 2");
        o.a_moment().await;
        assert!(o.shows(&t!("albums.now_in", name = "Hero")));
        choose_album(&t!("albums.in_none")).await;
        assert_eq!(rows(), [row(0, "Hero"), row(0, "Zorro 2")]);

        // The same name in two albums; asked for by name, the user is told the ways.
        for album in ["Hero", "Zorro 2"] {
            o.album_act("new-sub-album", album);
            o.a_moment().await;
            name_it("Covers").await;
            assert_eq!(shown(), "Covers");
        }
        assert_eq!(rows(), [row(0, "Hero"), row(1, "Covers"), row(0, "Zorro 2"), row(1, "Covers")]);
        assert!(view.show_album("Covers").unwrap_err().contains("Hero › Covers, Zorro 2 › Covers"));
        view.show_album("Hero/Covers").unwrap();
        o.album_act("move-album", "Hero/Covers");
        o.a_moment().await;
        choose_album("Zorro 2").await;
        assert!(o.shows(&t!("albums.name_taken_in", to = "Zorro 2", name = "Covers")));
        // Picked in the list, pictures go into that one.
        view.show_album("Hero").unwrap();
        o.choose(0);
        o.a_moment().await;
        o.act("add-to-album");
        o.a_moment().await;
        choose_album("Zorro 2 › Covers").await;
        let count = |way| library::album_named(&view.conn, way).unwrap().unwrap().count;
        assert_eq!(["Hero/Covers", "Zorro 2/Covers", "Zorro 2"].map(count), [0, 1, 1]);
        // Deleted, it leaves its picture to the one around it, and the question says so.
        o.album_act("delete-album", "Zorro 2/Covers");
        o.a_moment().await;
        assert!(o.shows(&t!("albums.delete_keeps_in", name = "Zorro 2")));
        o.press(&t!("albums.delete")).await;
        assert_eq!((shown(), count("Zorro 2")), ("Hero".into(), 1));
        assert!(o.paths.iter().all(|p| p.exists()));
    });
}
