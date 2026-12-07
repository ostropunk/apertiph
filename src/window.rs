//! The window: the library page, with the viewer page on top of it while a picture is open.

use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio};

use crate::grid::LibraryView;
use crate::organise::Organiser;
use crate::viewer::Viewer;

pub struct Window {
    pub window: adw::ApplicationWindow,
    nav: adw::NavigationView,
    pub viewer: Rc<Viewer>,
    /// Held here: everything else only holds it weakly.
    pub library: Rc<LibraryView>,
}

impl Window {
    pub fn new(app: &adw::Application) -> Rc<Self> {
        let nav = adw::NavigationView::new();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&nav));
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Snaps")
            .default_width(1200)
            .default_height(800)
            .content(&toasts)
            .build();
        let db = crate::library::default_path();
        let conn = Rc::new(crate::library::open(&db).expect("the library file"));
        let organiser = Organiser::new(conn.clone(), &window, &toasts);
        let library = LibraryView::new(&window, conn.clone(), &db, organiser.clone());
        let viewer = Viewer::new(&window, &nav, conn, organiser);
        nav.add(&library.page);

        let weak = Rc::downgrade(&viewer);
        library.connect_open(move |files, index| {
            if let Some(v) = weak.upgrade() {
                v.open_list(files, index);
            }
        });

        let (wv, wl, w) = (Rc::downgrade(&viewer), Rc::downgrade(&library), window.clone());
        nav.connect_popped(move |_, page| {
            if let (Some(v), Some(l)) = (wv.upgrade(), wl.upgrade()) {
                if page == &v.page {
                    v.leave();
                    w.set_title(Some("Snaps"));
                    l.focus_grid();
                }
            }
        });

        let add = |name: &str, f: fn(&Rc<Viewer>)| {
            let action = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(&viewer);
            action.connect_activate(move |_, _| {
                if let Some(v) = weak.upgrade() {
                    f(&v);
                }
            });
            window.add_action(&action);
        };
        add("open", |v| v.open_dialog(false));
        add("open-folder", |v| v.open_dialog(true));
        add("shortcuts", |v| v.show_shortcuts());
        let close = gio::SimpleAction::new("close", None);
        let w = window.clone();
        close.connect_activate(move |_, _| w.close());
        window.add_action(&close);

        // Drop files or folders onto the window.
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let weak = Rc::downgrade(&viewer);
        drop.connect_drop(move |_, value, _, _| {
            let (Some(v), Ok(list)) = (weak.upgrade(), value.get::<gdk::FileList>()) else { return false };
            let paths: Vec<PathBuf> = list.files().iter().filter_map(|f| f.path()).collect();
            v.open(&paths);
            true
        });
        window.add_controller(drop);

        Rc::new(Window { window, nav, viewer, library })
    }

    pub fn present(&self) {
        let first = !self.window.is_visible();
        self.window.present();
        if first && self.nav.visible_page().as_ref() == Some(&self.library.page) {
            let weak = std::rc::Rc::downgrade(&self.library);
            gtk::glib::idle_add_local_once(move || {
                if let Some(l) = weak.upgrade() {
                    l.take_focus();
                }
            });
        }
    }
}
