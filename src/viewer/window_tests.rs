//! What the viewer's tests in a window share (see `testutil::in_a_window`).

use super::*;

/// A viewer showing the first of `count` pictures made in `folder`.
pub async fn open(app: &adw::Application, folder: &Path, count: usize) -> (Rc<Viewer>, Vec<PathBuf>) {
    let files: Vec<PathBuf> = (0..count).map(|i| folder.join(format!("p{i}.png"))).collect();
    for f in &files {
        image::RgbImage::new(30, 20).save(f).unwrap();
    }
    let (toasts, nav) = (adw::ToastOverlay::new(), adw::NavigationView::new());
    toasts.set_child(Some(&nav));
    let window = adw::ApplicationWindow::builder().application(app).content(&toasts).build();
    let conn = Rc::new(library::open_in_memory().unwrap());
    let organiser = Organiser::new(conn.clone(), &window, &toasts);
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
