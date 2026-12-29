//! What the viewer's window tests share (see `testutil::in_a_window`), and tests of its file list.

use super::*;
use crate::testutil::{TempDir, in_a_window};

/// A viewer showing the first of `count` small pictures made in `folder`.
pub async fn open_viewer(app: &adw::Application, folder: &Path, count: usize) -> (Rc<Viewer>, Vec<PathBuf>) {
    open_viewer_with_size(app, folder, count, (30, 20)).await
}

async fn open_viewer_with_size(
    app: &adw::Application,
    folder: &Path,
    count: usize,
    (w, h): (u32, u32),
) -> (Rc<Viewer>, Vec<PathBuf>) {
    let files: Vec<PathBuf> = (0..count).map(|i| folder.join(format!("p{i}.png"))).collect();
    for path in &files {
        image::RgbImage::new(w, h).save(path).unwrap();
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
        if viewer.on_screen_showing_id.get() == viewer.showing_id.get() {
            break;
        }
        glib::timeout_future(Duration::from_millis(20)).await;
    }
    (viewer, files)
}

/// Thousands of files are renamed or deleted while the list is open. It must not take long: each file is
/// found through a map, without searching the list.
#[test]
fn window_viewer_many_files_change_in_no_time() {
    let folder = TempDir::new("many");
    in_a_window(async move |app| {
        let (viewer, shown_files) = open_viewer(app, folder.path(), 1).await;
        let path_named =
            |name: &str, i: usize| PathBuf::from(format!("/pictures/of/somewhere/{name}{i:05}.jpg"));
        let paths_named = |name: &'static str| (0..20_000).map(move |i| path_named(name, i));
        viewer.files.borrow_mut().extend(paths_named("a"));
        let started_at = Instant::now();
        let moved: Vec<(PathBuf, PathBuf)> = paths_named("a").zip(paths_named("b")).take(10_000).collect();
        viewer.follow_file_changes(&moved, &[]);
        assert_eq!(viewer.files.borrow()[1], path_named("b", 0));
        // The shown picture gets its new name, and the one before it is removed.
        viewer.current_index.set(5);
        viewer.follow_file_changes(&[(path_named("b", 4), path_named("c", 4))], &[path_named("b", 0)]);
        assert_eq!((viewer.current_index.get(), viewer.current_path()), (4, Some(path_named("c", 4))));
        viewer.follow_file_changes(&[], &paths_named("b").take(10_000).collect::<Vec<_>>());
        // (Of the first ten thousand only the renamed one is left.)
        assert_eq!(viewer.files.borrow().len(), 1 + 1 + 10_000);
        assert_eq!(viewer.files.borrow()[0], shown_files[0]);
        eprintln!("{:?}", started_at.elapsed());
        assert!(started_at.elapsed().as_secs() < 5, "{:?}", started_at.elapsed());
    });
}

/// The edit page lies over the viewer while the picture goes in the trash (a slow disk, or Undo of a
/// copy): the edit page stays, and what the viewer shows under it is the picture its actions are for.
#[test]
fn window_viewer_under_the_edit_page_follows_its_files() {
    let folder = TempDir::new("under");
    in_a_window(async move |app| {
        let (viewer, files) = open_viewer(app, folder.path(), 2).await;
        let edit_page =
            adw::NavigationPage::builder().title(t!("viewer.picture")).child(&adw::Bin::new()).build();
        viewer.nav.push(&edit_page);
        let is_edit_page_up = || viewer.nav.visible_page().as_ref() == Some(&edit_page);
        assert!(is_edit_page_up());
        for (gone_path, title) in [(&files[0], name_of(&files[1])), (&files[1], "Apertiph".to_string())] {
            viewer.follow_file_changes(&[], std::slice::from_ref(gone_path));
            assert!(is_edit_page_up(), "without a question about its edits it would be gone");
            assert_eq!(viewer.title.title(), title);
        }
    });
}

/// A picture is turned on screen, and deleted before its file is turned: the file is turned first, and
/// then goes in the trash.
#[test]
fn window_viewer_a_picture_deleted_just_after_a_turn_is_turned() {
    let folder = TempDir::new("turn-delete");
    in_a_window(async move |app| {
        let (viewer, files) = open_viewer(app, folder.path(), 2).await;
        viewer.page.activate_action("pic.turn-right", None).unwrap();
        viewer.page.activate_action("pic.trash", None).unwrap();
        let is_trash_button = |widget: &gtk::Widget| {
            let button = widget.downcast_ref::<gtk::Button>();
            button.is_some_and(|button| button.label() == Some(tn!("menu.trash", 1).into()))
        };
        for _ in 0..200 {
            if let Some(button) = crate::testutil::find_widget(viewer.window.upcast_ref(), &is_trash_button) {
                button.downcast::<gtk::Button>().unwrap().emit_clicked();
                break;
            }
            glib::timeout_future(Duration::from_millis(20)).await;
        }
        glib::timeout_future(Duration::from_secs(2)).await;
        viewer.organiser.wait_until_idle().await;
        assert!(!files[0].exists() && files[1].exists());
        let trashed = glib::user_data_dir().join("Trash/files/p0.png");
        assert_eq!(image::image_dimensions(trashed).unwrap(), (20, 30));
        assert_eq!(image::image_dimensions(&files[1]).unwrap(), (30, 20));
    });
}

/// The neighbours of a large picture are kept only as large as the screen shows them. After a step to one, the
/// menu has Edit all the same.
#[test]
fn window_viewer_a_large_picture_can_be_edited_after_a_step() {
    let folder = TempDir::new("large-step");
    in_a_window(async move |app| {
        let (viewer, files) = open_viewer_with_size(app, folder.path(), 2, (6000, 4000)).await;
        let is_kept_small =
            || viewer.loaded_picture(&files[1]).is_some_and(|picture| picture.frames.is_empty());
        // (That needs a picture larger than the screen.)
        for _ in 0..500 {
            if is_kept_small() {
                break;
            }
            glib::timeout_future(Duration::from_millis(20)).await;
        }
        assert!(is_kept_small(), "the neighbour isn't read, or it is kept in full size");
        viewer.go_to_index(1);
        assert!(viewer.menu_state.get().can_edit);
    });
}
