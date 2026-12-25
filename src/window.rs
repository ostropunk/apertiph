//! The window: the library page, with the viewer page on top of it while a picture is open.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::contract::cli::{Request, Show};
use crate::grid::LibraryView;
use crate::organise::{BringDone, Organiser};
use crate::ui;
use crate::viewer::Viewer;

/// Told how a request ended: what to say (and how many pictures were added), or why it failed.
pub type Reply = BringDone;

pub struct Window {
    pub window: adw::ApplicationWindow,
    nav: adw::NavigationView,
    pub viewer: Rc<Viewer>,
    /// Held here: everything else only holds it weakly.
    pub library: Rc<LibraryView>,
    pub organiser: Rc<Organiser>,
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
        // A library file that can't be opened (locked, damaged): the viewer still works, on an
        // empty library kept in memory, and says why.
        let (conn, failed) = match crate::library::open(&db) {
            Ok(c) => (c, None),
            Err(e) => (crate::library::open_in_memory().expect("a library in memory"), Some(e)),
        };
        let conn = Rc::new(conn);
        let organiser = Organiser::new(conn.clone(), &window, &toasts);
        if let Some(e) = failed {
            glib::g_warning!("snaps", "library {}: {e}", db.display());
            organiser.tell(&t!("library.couldnt_open", error = e));
        }
        let library = LibraryView::new(&window, conn.clone(), &db, organiser.clone());
        let viewer = Viewer::new(&window, &nav, conn, organiser.clone());
        nav.add(&library.page);

        let weak = Rc::downgrade(&viewer);
        library.connect_open(move |files, index| {
            let Some(v) = weak.upgrade() else { return };
            v.open_list(files, index);
        });

        // Under the viewer, the library page is out of Tab's way: in full screen Tab went on from
        // the bar into it, where nothing can be seen.
        let wl = Rc::downgrade(&library);
        nav.connect_visible_page_notify(move |nav| {
            if let Some(l) = wl.upgrade() {
                l.page.set_can_focus(nav.visible_page().as_ref() == Some(&l.page));
            }
        });
        let (wv, wl, w) = (Rc::downgrade(&viewer), Rc::downgrade(&library), window.clone());
        nav.connect_popped(move |_, page| {
            if let (Some(v), Some(l)) = (wv.upgrade(), wl.upgrade()) {
                if page == &v.page {
                    l.page.set_can_focus(true);
                    let last = v.current();
                    v.leave();
                    w.set_title(Some("Snaps"));
                    l.come_back_to(last.as_deref());
                }
            }
        });

        // Messages leave the tabs along the bottom free.
        let are_tabs_below = Rc::new(Cell::new(false));
        let (t, below, n, page) =
            (toasts.clone(), are_tabs_below.clone(), nav.downgrade(), library.page.downgrade());
        let make_room = Rc::new(move || {
            let is_in_library = n.upgrade().and_then(|n| n.visible_page()) == page.upgrade();
            if below.get() && is_in_library {
                t.add_css_class("snaps-above-tabs");
            } else {
                t.remove_css_class("snaps-above-tabs");
            }
        });
        let make = make_room.clone();
        library.connect_tabs_at_bottom(move |below| {
            are_tabs_below.set(below);
            make();
        });
        nav.connect_visible_page_notify(move |_| make_room());

        let (wv, wl) = (Rc::downgrade(&viewer), Rc::downgrade(&library));
        let to_page = move || {
            if let (Some(v), Some(l)) = (wv.upgrade(), wl.upgrade()) {
                if v.showing() { v.focus_page() } else { l.focus_grid() }
            }
        };
        crate::keys::stop_repeats(&window);
        toasts.add_controller(crate::keys::toast_keys(&nav, to_page.clone()));
        // What had the focus went away (a toast whose Undo was pressed), or left it in something that
        // isn't on screen (a menu closed, and the picture it was opened from isn't in the list's part on
        // screen any more): back to the page, where the keys work.
        let has_focus = |w: &adw::ApplicationWindow| GtkWindowExt::focus(w).is_some_and(|f| f.is_mapped());
        window.connect_focus_widget_notify(move |w| {
            if has_focus(w) {
                return;
            }
            let (w, to_page) = (w.clone(), to_page.clone());
            // Once GTK has had its say: it is often nowhere for a moment.
            glib::idle_add_local_full(glib::Priority::LOW, move || {
                if !has_focus(&w) && w.is_visible() && w.visible_dialog().is_none() {
                    to_page();
                }
                glib::ControlFlow::Break
            });
        });

        let add = |name: &str, f: fn(&Rc<Viewer>)| {
            window.add_action(&ui::action(name, &viewer, f));
        };
        add("open", |v| v.open_dialog(false));
        add("open-folder", |v| v.open_dialog(true));
        let shortcuts = gio::SimpleAction::new("shortcuts", None);
        let w = window.clone();
        shortcuts.connect_activate(move |_, _| crate::keys::shortcuts_dialog().present(Some(&w)));
        window.add_action(&shortcuts);
        // F5: a slideshow of what is shown (the viewer's pictures, or the grid's), or its end.
        let slideshow = gio::SimpleAction::new("slideshow", None);
        let (wv, wl) = (Rc::downgrade(&viewer), Rc::downgrade(&library));
        slideshow.connect_activate(move |_, _| {
            let (Some(v), Some(l)) = (wv.upgrade(), wl.upgrade()) else { return };
            if v.slideshow_running() {
                v.stop_slideshow();
                return;
            }
            if !v.showing() {
                let (files, start) = l.shown_pictures();
                if files.is_empty() {
                    return;
                }
                v.open_list(files, start);
            }
            v.start_slideshow(crate::settings::slideshow_interval());
        });
        window.add_action(&slideshow);
        let interval = gio::SimpleAction::new_stateful(
            "slideshow-interval",
            Some(glib::VariantTy::UINT32),
            &crate::settings::slideshow_interval().to_variant(),
        );
        interval.connect_change_state(|a, value| {
            if let Some(secs) = value.and_then(|v| v.get::<u32>()) {
                crate::settings::set_slideshow_interval(secs);
                a.set_state(&secs.to_variant());
            }
        });
        window.add_action(&interval);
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

        Rc::new(Window { window, nav, viewer, library, organiser })
    }

    /// Back to the library page (from the viewer).
    fn to_library(&self) {
        if self.nav.visible_page().as_ref() != Some(&self.library.page) {
            self.nav.pop_to_page(&self.library.page);
        }
    }

    /// Does what the command line or D-Bus asked.
    pub fn handle(self: &Rc<Self>, request: Request, reply: Reply) {
        let ok = |text: &str| Ok((text.to_string(), 0));
        match request {
            Request::Present => {
                self.present();
                reply(ok(""));
            }
            Request::Open(paths) => {
                self.viewer.open(&paths);
                self.present();
                reply(ok(""));
            }
            Request::ShowAlbum(name) => {
                let r = self.library.show_album(&name);
                if r.is_ok() {
                    self.to_library();
                }
                self.present();
                reply(r.map(|_| (String::new(), 0)));
            }
            Request::ShowFolder(path) => {
                // A folder the library doesn't hold is still shown, in the viewer.
                if self.library.show_folder(&path).is_ok() {
                    self.to_library();
                    reply(ok(""));
                } else {
                    self.viewer.open(std::slice::from_ref(&path));
                    reply(ok(&t!("window.not_library_folder")));
                }
                self.present();
            }
            // No album named: asked, in the window.
            Request::AddToAlbum(args) if args.album.is_empty() => {
                self.present();
                // Picked in the window: what came of it is told there too.
                let o = self.organiser.clone();
                let told: Reply = Box::new(move |r| {
                    if let Ok((text, _)) = &r {
                        o.tell(text);
                    }
                    reply(r)
                });
                self.organiser.album_dialog(args.plan(), Some(told));
            }
            Request::AddToAlbum(args) => self.organiser.bring_in(args.plan(), Some(reply)),
            // The app does these, without a window.
            Request::Export(_) | Request::Import(_) => reply(Err(t!("window.not_here"))),
            Request::Slideshow(show, interval) => {
                let secs = interval.unwrap_or_else(crate::settings::slideshow_interval);
                match show {
                    Show::Current if self.viewer.showing() => {}
                    Show::Current => {
                        let (files, start) = self.library.shown_pictures();
                        self.viewer.open_list(files, start);
                    }
                    Show::Paths(paths) => self.viewer.open(&paths),
                    Show::Album(name) => {
                        if let Err(e) = self.library.show_album(&name) {
                            self.present();
                            reply(Err(e));
                            return;
                        }
                        let (files, _) = self.library.shown_pictures();
                        self.viewer.open_list(files, 0);
                    }
                }
                self.present();
                if self.viewer.current().is_none() {
                    reply(Err(t!("slideshow.no_pictures")));
                    return;
                }
                self.viewer.start_slideshow(secs);
                reply(ok(""));
            }
        }
    }

    pub fn present(&self) {
        let first = !self.window.is_visible();
        self.window.present();
        if first && self.nav.visible_page().as_ref() == Some(&self.library.page) {
            let weak = std::rc::Rc::downgrade(&self.library);
            gtk::glib::idle_add_local_once(move || {
                let Some(l) = weak.upgrade() else { return };
                l.take_focus();
            });
        }
    }
}
