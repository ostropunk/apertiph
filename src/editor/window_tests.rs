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
        if editor.widgets.canvas.width() > 100 && editor.now().is_some() {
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

impl Editor {
    /// Drags from one point of the picture to another, as the pointer or a finger does.
    fn drag(self: &Rc<Self>, from: (f64, f64), to: (f64, f64), is_touch: bool) {
        let (left, top, scale) = self.widgets.canvas.placement().unwrap();
        let mut drag = self.drag_from(left + from.0 * scale, top + from.1 * scale, is_touch).unwrap();
        let way =
            input::Way { to: Point::new(to.0, to.1), by: (to.0 - from.0, to.1 - from.1), scale, even: false };
        self.preview_drag(&mut drag, &way);
        self.end_drag(drag, &way);
    }
}

#[test]
fn window_edit_crop_is_dragged() {
    let folder = TempDir::new("edit-crop");
    let path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let (e, _) = open(app, &path, (600, 400)).await;
        let choose = |what: &str, to: &str| {
            e.page.activate_action(&format!("edit.{what}"), Some(&to.to_variant())).unwrap();
        };
        let crop = || e.now().unwrap().shown();
        choose("tool", "crop");
        // All of it: a drag from inside makes a new one, its own corners size it.
        e.drag((100.0, 100.0), (400.0, 300.0), false);
        assert_eq!(crop(), Area { x: 100, y: 100, w: 300, h: 200 });
        e.drag((400.0, 300.0), (500.0, 350.0), false);
        assert_eq!(crop(), Area { x: 100, y: 100, w: 400, h: 250 });
        e.drag((300.0, 200.0), (900.0, 190.0), false);
        assert_eq!(crop(), Area { x: 200, y: 90, w: 400, h: 250 });
        // A finger that is 20 of the screen's pixels off takes the corner too, a pointer doesn't.
        let off = 20.0 / e.widgets.canvas.placement().unwrap().2;
        e.drag((200.0 + off, 90.0 + off), (100.0, 40.0), true);
        assert_eq!(crop(), Area { x: 100, y: 40, w: 500, h: 300 });
        e.drag((100.0 + off, 40.0 + off), (90.0 + off, 40.0 + off), false);
        assert_eq!(crop(), Area { x: 90, y: 40, w: 500, h: 300 }, "moved");
        // The shapes are cut from what was dragged, not from each other.
        choose("crop-shape", "1:1");
        assert_eq!(crop(), Area { x: 190, y: 40, w: 300, h: 300 });
        choose("crop-shape", "16:9");
        assert_eq!(crop(), Area { x: 90, y: 49, w: 500, h: 281 });
        // Outside it, a new one; standing if dragged so.
        choose("crop-shape", "3:2");
        e.drag((10.0, 390.0), (30.0, 330.0), false);
        assert_eq!(crop(), Area { x: 10, y: 330, w: 40, h: 60 });
        // Drawn on what it takes away, or hidden there, nothing changes in it.
        choose("tool", "hide");
        e.drag((300.0, 100.0), (400.0, 200.0), false);
        assert_eq!((crop(), e.now().unwrap().items.len()), (Area { x: 10, y: 330, w: 40, h: 60 }, 1));
    });
}
