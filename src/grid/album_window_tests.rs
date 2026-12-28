//! Albums in the window: pictures outside the library's folders, missing ones, and those that won't
//! last. No file is touched. (Run by tests/grid.sh, as `window_tests`.)

use super::window_tests::{Opened, with_the_grid};
use super::*;
use crate::library::add_to_album::Plan;
use crate::testutil::{TempDir, find};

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

    fn shows(&self, text: &str) -> bool {
        let is_it = |w: &gtk::Widget| {
            w.is_mapped() && w.downcast_ref::<gtk::Label>().is_some_and(|l| l.label().contains(text))
        };
        find(self.window.upcast_ref(), &is_it).is_some()
    }

    fn names(&self) -> Vec<String> {
        self.view.shown_pictures().0.iter().map(|p| crate::fsx::name_of(p)).collect()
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
        view.connect_open(move |files, i| log.borrow_mut().push(crate::fsx::name_of(&files[i])));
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
        view.page.activate_action("library.delete-album", None).unwrap();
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
