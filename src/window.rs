//! The window: the library page, with the viewer page on top of it while a picture is open.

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
        let (conn, failed) = match crate::library::open_to_read(&db) {
            Ok(c) => (c, None),
            Err(e) => (crate::library::open_in_memory().expect("a library in memory"), Some(e)),
        };
        let conn = Rc::new(conn);
        let organiser =
            Organiser::new(conn.clone(), crate::library::Writer::start(db.clone()), &window, &toasts);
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

        // Closed: the picture on screen gets its turns first, and work on files goes on to its end.
        let (wv, o) = (Rc::downgrade(&viewer), organiser.clone());
        window.connect_close_request(move |_| {
            if let Some(v) = wv.upgrade() {
                v.flush_turns();
            }
            if o.hide_until_done() { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::bring::{How, Plan};
    use crate::testutil::TempDir;
    use std::time::Duration;

    /// Runs Snaps with a window, does `then` once it is there, and comes back when Snaps has ended.
    fn session(then: impl FnOnce(Rc<Window>) + 'static) {
        let app = adw::Application::builder()
            .application_id("org.example.SnapsTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        let (kept, then) = (Rc::new(std::cell::RefCell::new(None)), std::cell::Cell::new(Some(then)));
        app.connect_activate(move |app| {
            let w = Window::new(app);
            w.present();
            *kept.borrow_mut() = Some(w.clone());
            then.take().expect("activated once")(w);
        });
        glib::timeout_add_seconds_local_once(60, || panic!("Snaps didn't end"));
        app.run_with_args::<&str>(&[]);
    }

    /// Closing the window at once after turning a picture, and in the middle of a move from
    /// another disk. Needs a display and a home of its own: tests/closing.sh gives it both.
    #[test]
    fn closing_waits_for_the_work() {
        if std::env::var_os("SNAPS_TEST_WINDOW").is_none() {
            eprintln!("no display for tests (tests/closing.sh has one): skipped");
            return;
        }
        gio::resources_register_include!("snaps.gresource").unwrap();
        let d = TempDir::new("closing");
        let picture = d.path().join("a.png");
        image::RgbImage::new(30, 20).save(&picture).unwrap();
        let p = picture.clone();
        session(move |w| {
            w.viewer.open(&[p]);
            glib::timeout_add_local(Duration::from_millis(20), move || {
                // Refused until the picture is on screen.
                if !w.viewer.picture_is_up() {
                    return glib::ControlFlow::Continue;
                }
                w.viewer.page.activate_action("pic.turn-right", None).unwrap();
                w.window.close();
                glib::ControlFlow::Break
            });
        });
        assert_eq!(image::image_dimensions(&picture).unwrap(), (20, 30), "turned before the end");

        let Some(card) = TempDir::on_another_disk("closing") else { return };
        let lib = d.path().join("Pictures");
        std::fs::create_dir(&lib).unwrap();
        crate::library::add_root(&crate::library::open(&crate::library::default_path()).unwrap(), &lib)
            .unwrap();
        let files: Vec<PathBuf> = (0..12u8)
            .map(|n| {
                let p = card.path().join(format!("{n}.bmp"));
                image::RgbImage::from_pixel(1500, 1000, image::Rgb([n; 3])).save(&p).unwrap();
                p
            })
            .collect();
        let plan =
            Plan { album: "Trip".into(), files: files.clone(), how: Some(How::Move), to: Some(lib.clone()) };
        session(move |w| {
            w.organiser.bring_in(plan, None);
            w.window.close();
        });
        assert!(files.iter().all(|f| !f.exists()), "every picture was moved");
        assert_eq!(std::fs::read_dir(&lib).unwrap().count(), 12, "no part left");
        let conn = crate::library::open(&crate::library::default_path()).unwrap();
        assert_eq!(crate::library::album_named(&conn, "Trip").unwrap().unwrap().count, 12);

        // Rated again and again, and closed at once: the sidecar has the last rating.
        crate::settings::set_sidecars(true);
        let rated = lib.join("0.bmp");
        let given = rated.clone();
        session(move |w| {
            w.viewer.open(&[given]);
            for rating in [1, 4, 2, 5, 3] {
                w.viewer.page.activate_action(&format!("pic.rate-{rating}"), None).unwrap();
            }
            w.window.close();
        });
        let rating = crate::library::marks(&conn, &rated).unwrap().unwrap().rating;
        let sidecar = std::fs::read_to_string(crate::xmp::sidecar(&rated)).unwrap();
        assert_eq!((rating, sidecar.contains("Rating=\"3\"")), (3, true), "{sidecar}");

        // Undo right after a rating takes that back, not what was done before it.
        let given = rated.clone();
        session(move |w| {
            w.viewer.open(&[given]);
            for action in ["favourite", "rate-5", "undo"] {
                w.viewer.page.activate_action(&format!("pic.{action}"), None).unwrap();
            }
            w.window.close();
        });
        let marks = crate::library::marks(&conn, &rated).unwrap().unwrap();
        assert_eq!((marks.favourite, marks.rating), (true, 3));
    }
}
