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
    let organiser = Organiser::new(conn.clone(), &window, &toasts);
    let editor = Editor::new(&window, &nav, conn, organiser);
    nav.add(&adw::NavigationPage::builder().title(t!("library.pictures")).child(&adw::Bin::new()).build());
    window.set_default_size(900, 700);
    window.present();
    editor.open(path.clone());
    for _ in 0..500 {
        if editor.widgets.canvas.placement().is_some_and(|p| p.2 > 0.0) && editor.now().is_some() {
            break;
        }
        glib::timeout_future(Duration::from_millis(20)).await;
    }
    assert!(editor.now().is_some(), "the picture is open");
    (editor, path)
}

/// In little room the bars take more lines: nothing is cut off, and the window needn't grow.
#[test]
fn window_edit_page_fits_in_little_room() {
    let folder = TempDir::new("edit-room");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let (e, _) = open(app, &path, (300, 200)).await;
        for (tool, _) in tools::TOOLS {
            e.page.activate_action(&format!("edit.{tool}"), None).unwrap();
            let (least, ..) = e.page.measure(gtk::Orientation::Horizontal, -1);
            assert!(least <= 440, "{tool}: {least}");
        }
    });
}
