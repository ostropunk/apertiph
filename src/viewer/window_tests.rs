//! What the viewer's tests in a window share (see `testutil::in_a_window`).

use super::*;
use crate::testutil::{TempDir, in_a_window};

/// A viewer showing the first of `count` pictures made in `folder`.
pub async fn open(app: &adw::Application, folder: &Path, count: usize) -> (Rc<Viewer>, Vec<PathBuf>) {
    let files: Vec<PathBuf> = (0..count).map(|i| folder.join(format!("p{i}.png"))).collect();
    for f in &files {
        image::RgbImage::new(30, 20).save(f).unwrap();
    }
    let (toasts, nav) = (adw::ToastOverlay::new(), adw::NavigationView::new());
    toasts.set_child(Some(&nav));
    let window = adw::ApplicationWindow::builder().application(app).content(&toasts).build();
    let conn = Rc::new(library::TABLES.open_in_memory().unwrap());
    let organiser = Organiser::new(
        conn.clone(),
        library::Writer::start(&library::TABLES, library::default_path()),
        &window,
        &toasts,
    );
    let viewer = Viewer::new(&window, &nav, conn, organiser);
    nav.add(&adw::NavigationPage::builder().title(t!("library.pictures")).child(&adw::Bin::new()).build());
    viewer.open_list(files.clone(), 0);
    window.present();
    for _ in 0..200 {
        if viewer.displayed.get() == viewer.shown.get() {
            break;
        }
        glib::timeout_future(Duration::from_millis(20)).await;
    }
    (viewer, files)
}

/// Thousands of files renamed or deleted, with the list still open: each is looked up, not looked for.
#[test]
fn window_viewer_many_files_change_in_no_time() {
    let folder = TempDir::new("many");
    in_a_window(async move |app| {
        let (v, shown) = open(app, folder.path(), 1).await;
        let named = |name: &str, i: usize| PathBuf::from(format!("/pictures/of/somewhere/{name}{i:05}.jpg"));
        let many = |name: &'static str| (0..20_000).map(move |i| named(name, i));
        v.files.borrow_mut().extend(many("a"));
        let start = Instant::now();
        let moved: Vec<(PathBuf, PathBuf)> = many("a").zip(many("b")).take(10_000).collect();
        v.files_changed(&moved, &[]);
        assert_eq!(v.files.borrow()[1], named("b", 0));
        // The one shown goes along with its new name, and the one before it goes.
        v.index.set(5);
        v.files_changed(&[(named("b", 4), named("c", 4))], &[named("b", 0)]);
        assert_eq!((v.index.get(), v.current()), (4, Some(named("c", 4))));
        v.files_changed(&[], &many("b").take(10_000).collect::<Vec<_>>());
        // (Of the first ten thousand the renamed one is left.)
        assert_eq!(v.files.borrow().len(), 1 + 1 + 10_000);
        assert_eq!(v.files.borrow()[0], shown[0]);
        eprintln!("{:?}", start.elapsed());
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    });
}

/// The edit page lies over the viewer while the picture goes in the trash (a slow disk, or Undo of a
/// copy): the edit page stays, and what the viewer shows under it is the picture its actions are for.
#[test]
fn window_viewer_under_the_edit_page_follows_its_files() {
    let folder = TempDir::new("under");
    in_a_window(async move |app| {
        let (v, files) = open(app, folder.path(), 2).await;
        let edit_page =
            adw::NavigationPage::builder().title(t!("viewer.picture")).child(&adw::Bin::new()).build();
        v.nav.push(&edit_page);
        let is_edit_page_up = || v.nav.visible_page().as_ref() == Some(&edit_page);
        assert!(is_edit_page_up());
        for (gone, title) in [(&files[0], name_of(&files[1])), (&files[1], "Apertiph".to_string())] {
            v.files_changed(&[], std::slice::from_ref(gone));
            assert!(is_edit_page_up(), "without a question about its edits it would be gone");
            assert_eq!(v.title.title(), title);
        }
    });
}

/// Turned, and deleted before the file had its turn: it is turned, and then goes in the trash.
#[test]
fn window_viewer_a_picture_deleted_just_after_a_turn_is_turned() {
    let folder = TempDir::new("turn-delete");
    in_a_window(async move |app| {
        let (v, files) = open(app, folder.path(), 2).await;
        v.page.activate_action("pic.turn-right", None).unwrap();
        v.page.activate_action("pic.trash", None).unwrap();
        let is_answer = |w: &gtk::Widget| {
            let button = w.downcast_ref::<gtk::Button>();
            button.is_some_and(|b| b.label() == Some(tn!("menu.trash", 1).into()))
        };
        for _ in 0..200 {
            if let Some(button) = crate::testutil::find(v.window.upcast_ref(), &is_answer) {
                button.downcast::<gtk::Button>().unwrap().emit_clicked();
                break;
            }
            glib::timeout_future(Duration::from_millis(20)).await;
        }
        glib::timeout_future(Duration::from_secs(2)).await;
        v.organiser.all_done().await;
        assert!(!files[0].exists() && files[1].exists());
        let trashed = glib::user_data_dir().join("Trash/files/p0.png");
        assert_eq!(image::image_dimensions(trashed).unwrap(), (20, 30));
        assert_eq!(image::image_dimensions(&files[1]).unwrap(), (30, 20));
    });
}
