//! The window: the library page, with the viewer page on top of it while a picture is open, and
//! the edit page on top of either while one is edited.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::editor::Editor;
use crate::grid::LibraryView;
use crate::organise::{AddDone, Organiser};
use crate::ui;
use crate::viewer::Viewer;
use apertiph_core::cli::{Request, Show};

/// Told how a request ended: what to say (and how many pictures were added), or why it failed.
pub type Reply = AddDone;

pub struct Window {
    pub window: adw::ApplicationWindow,
    nav: adw::NavigationView,
    pub viewer: Rc<Viewer>,
    /// Held here: everything else only holds it weakly.
    pub library: Rc<LibraryView>,
    pub organiser: Rc<Organiser>,
    pub editor: Rc<Editor>,
}

/// What has the focus is off the screen for a frame, because the window got narrower or wider than a
/// breakpoint: libadwaita takes away what is in a `BreakpointBin` and shows it again in its new layout.
fn is_changing_layout(window: &adw::ApplicationWindow) -> bool {
    let mut widget = GtkWindowExt::focus(window);
    while let Some(w) = widget.filter(|w| !w.is_mapped()) {
        widget = w.parent();
        if widget.as_ref().is_some_and(|p| p.is::<adw::BreakpointBin>() && p.is_mapped()) {
            return true;
        }
    }
    false
}

impl Window {
    pub fn new(app: &adw::Application) -> Rc<Self> {
        let nav = adw::NavigationView::new();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&nav));
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Apertiph")
            .default_width(1200)
            .default_height(800)
            .content(&toasts)
            .build();
        let db = apertiph_core::library::default_path();
        // A library file that can't be opened (locked, damaged): the viewer still works, on an
        // empty library kept in memory, and says why. (Of a damaged one the scanner tells, once the
        // window is there to ask in: see `Organiser::library_is_damaged`.)
        let (conn, failed) = match apertiph_core::library::TABLES.open_to_read(&db) {
            Ok(c) => (c, None),
            Err(e) => {
                (apertiph_core::library::TABLES.open_in_memory().expect("a library in memory"), Some(e))
            }
        };
        let conn = Rc::new(conn);
        let organiser = Organiser::new(
            conn.clone(),
            apertiph_core::library::Writer::start(&apertiph_core::library::TABLES, db.clone()),
            &window,
            &toasts,
        );
        if let Some(e) = failed.filter(|e| !apertiph_core::library::backup::is_damage(e)) {
            glib::g_warning!("apertiph", "library {}: {e}", db.display());
            organiser.tell(&t!("library.couldnt_open", error = e));
        }
        let library = LibraryView::new(&window, conn.clone(), &db, organiser.clone());
        let viewer = Viewer::new(&window, &nav, conn.clone(), organiser.clone());
        let editor = Editor::new(&window, &nav, conn, organiser.clone());
        let weak = Rc::downgrade(&editor);
        organiser.connect_edit(move |path| {
            if let Some(e) = weak.upgrade() {
                e.open(path);
            }
        });
        let weak = Rc::downgrade(&editor);
        window.connect_close_request(move |w| {
            let Some(e) = weak.upgrade().filter(|e| e.unfinished()) else {
                return glib::Propagation::Proceed;
            };
            let w = w.clone();
            e.leave_then(move || w.close());
            glib::Propagation::Stop
        });
        nav.add(&library.page);

        // The window is named after the page it shows: the picture's, or just Apertiph.
        let (w, home) = (window.clone(), library.page.clone());
        let name_window = move |nav: &adw::NavigationView| {
            let title = nav.visible_page().filter(|p| *p != home).map(|p| p.title());
            w.set_title(Some(
                &title.map_or("Apertiph".to_string(), |name| t!("viewer.window_title", name = name)),
            ));
        };
        nav.connect_visible_page_notify(name_window.clone());
        for page in [&viewer.page, &editor.page] {
            let (n, name_window) = (nav.downgrade(), name_window.clone());
            page.connect_title_notify(move |_| {
                if let Some(nav) = n.upgrade() {
                    name_window(&nav);
                }
            });
        }

        let weak = Rc::downgrade(&viewer);
        library.connect_open(move |files, index| {
            let Some(v) = weak.upgrade() else { return };
            v.open_list(files, index);
        });

        // A page under another is out of Tab's way: in full screen Tab went on from the viewer's bar
        // into the library, where nothing can be seen.
        let pages = [library.page.downgrade(), viewer.page.downgrade()];
        nav.connect_visible_page_notify(move |nav| {
            for page in pages.iter().filter_map(|p| p.upgrade()) {
                page.set_can_focus(nav.visible_page().as_ref() == Some(&page));
            }
        });
        let (wv, wl, we) = (Rc::downgrade(&viewer), Rc::downgrade(&library), Rc::downgrade(&editor));
        nav.connect_popped(move |_, page| {
            if let (Some(v), Some(l)) = (wv.upgrade(), wl.upgrade()) {
                if page == &v.page {
                    l.page.set_can_focus(true);
                    let last = v.current();
                    v.leave();
                    l.come_back_to(last.as_deref());
                } else if let Some(e) = we.upgrade().filter(|e| page == &e.page) {
                    e.leave();
                    if v.showing() {
                        v.page.set_can_focus(true);
                        v.focus_page();
                    } else {
                        l.page.set_can_focus(true);
                        l.come_back_to(None);
                    }
                }
            }
        });

        // Messages leave the tabs along the bottom free, and the edit page's bars.
        let are_tabs_below = Rc::new(Cell::new(false));
        let (t, below, n) = (toasts.clone(), are_tabs_below.clone(), nav.downgrade());
        let (grid, edit) = (library.page.downgrade(), editor.page.downgrade());
        let make_room = Rc::new(move || {
            let page = n.upgrade().and_then(|n| n.visible_page());
            let bars = [
                ("apertiph-above-tabs", below.get() && page == grid.upgrade()),
                ("apertiph-above-edit-bars", page == edit.upgrade()),
            ];
            for (class, is_wanted) in bars {
                if is_wanted { t.add_css_class(class) } else { t.remove_css_class(class) }
            }
        });
        let make = make_room.clone();
        library.connect_tabs_at_bottom(move |below| {
            are_tabs_below.set(below);
            make();
        });
        nav.connect_visible_page_notify(move |_| make_room());

        let (wv, wl, we) = (Rc::downgrade(&viewer), Rc::downgrade(&library), Rc::downgrade(&editor));
        let to_page = move || {
            let (Some(v), Some(l), Some(e)) = (wv.upgrade(), wl.upgrade(), we.upgrade()) else { return };
            if e.showing() {
                e.focus_page();
            } else if v.showing() {
                v.focus_page();
            } else {
                l.focus_grid();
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
            let look = move |w: &adw::ApplicationWindow| {
                if !has_focus(w) && w.is_visible() && w.visible_dialog().is_none() {
                    to_page();
                }
            };
            // Once GTK has had its say: it is often nowhere for a moment.
            glib::idle_add_local_full(glib::Priority::LOW, move || {
                if !is_changing_layout(&w) {
                    look(&w);
                    return glib::ControlFlow::Break;
                }
                let (look, frames) = (look.clone(), Cell::new(0));
                w.add_tick_callback(move |w, _| {
                    frames.set(frames.get() + 1);
                    if frames.get() < 3 {
                        return glib::ControlFlow::Continue;
                    }
                    look(w);
                    glib::ControlFlow::Break
                });
                glib::ControlFlow::Break
            });
        });

        // From the edit page, its unfinished edits are settled first.
        let (wv, we) = (Rc::downgrade(&viewer), Rc::downgrade(&editor));
        let open = Rc::new(move |paths: Vec<PathBuf>| {
            let (Some(v), Some(e)) = (wv.upgrade(), we.upgrade()) else { return };
            e.leave_then(move || v.open(&paths));
        });
        for (name, folder) in [("open", false), ("open-folder", true)] {
            let open = open.clone();
            window.add_action(&ui::action(name, &viewer, move |v| {
                let open = open.clone();
                v.open_dialog(folder, move |paths| open(paths));
            }));
        }
        let shortcuts = gio::SimpleAction::new("shortcuts", None);
        let w = window.clone();
        shortcuts.connect_activate(move |_, _| crate::keys::shortcuts_dialog().present(Some(&w)));
        window.add_action(&shortcuts);
        // F5: a slideshow of what is shown (the viewer's pictures, or the grid's), or its end.
        let slideshow = gio::SimpleAction::new("slideshow", None);
        let (wv, wl) = (Rc::downgrade(&viewer), Rc::downgrade(&library));
        let toggle = move || {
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
            v.start_slideshow(apertiph_core::settings::slideshow_interval());
        };
        let (toggle, weak) = (Rc::new(toggle), Rc::downgrade(&editor));
        slideshow.connect_activate(move |_, _| {
            let (Some(e), toggle) = (weak.upgrade(), toggle.clone()) else { return };
            e.leave_then(move || toggle());
        });
        window.add_action(&slideshow);
        let interval = gio::SimpleAction::new_stateful(
            "slideshow-interval",
            Some(glib::VariantTy::UINT32),
            &apertiph_core::settings::slideshow_interval().to_variant(),
        );
        interval.connect_change_state(|a, value| {
            if let Some(secs) = value.and_then(|v| v.get::<u32>()) {
                apertiph_core::settings::set_slideshow_interval(secs);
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
        drop.connect_drop(move |_, value, _, _| {
            let Ok(list) = value.get::<gdk::FileList>() else { return false };
            open(list.files().iter().filter_map(|f| f.path()).collect());
            true
        });
        window.add_controller(drop);

        Rc::new(Window { window, nav, viewer, library, organiser, editor })
    }

    /// Back to the library page (from the viewer).
    fn to_library(&self) {
        if self.nav.visible_page().as_ref() != Some(&self.library.page) {
            self.nav.pop_to_page(&self.library.page);
        }
    }

    /// Does what the command line or D-Bus asked.
    pub fn handle(self: &Rc<Self>, request: Request, reply: Reply) {
        // These show something else than the picture being edited: that is settled first.
        let elsewhere = matches!(
            request,
            Request::Open(_) | Request::ShowAlbum(_) | Request::ShowFolder(_) | Request::Slideshow(..)
        );
        if elsewhere && self.editor.showing() {
            self.present();
            let w = self.clone();
            self.editor.finish_first(move |left| {
                if left { w.handle(request, reply) } else { reply(Err(t!("edit.unfinished"))) }
            });
            return;
        }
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
            Request::AddToAlbum(plan)
                if plan.album == apertiph_core::library::add_to_album::AlbumChoice::Ask =>
            {
                self.present();
                // Picked in the window: what came of it is told there too.
                let o = self.organiser.clone();
                let told: Reply = Box::new(move |r| {
                    if let Ok((text, _)) = &r {
                        o.tell(text);
                    }
                    reply(r)
                });
                self.organiser.album_dialog(plan.files, Some(told));
            }
            Request::AddToAlbum(plan) => self.organiser.add_to_album(plan, Some(reply)),
            // The app does these, without a window.
            Request::Export(_) | Request::Import(_) | Request::ListBackups | Request::Restore(_) => {
                reply(Err(t!("window.not_here")))
            }
            Request::Slideshow(show, interval) => {
                let secs = interval.unwrap_or_else(apertiph_core::settings::slideshow_interval);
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
    use crate::testutil::TempDir;
    use apertiph_core::library::add_to_album::Plan;
    use std::path::Path;
    use std::time::Duration;

    /// Runs Apertiph with a window, does `then` once it is there, and comes back when Apertiph has ended.
    fn session(then: impl FnOnce(Rc<Window>) + 'static) {
        let app = adw::Application::builder()
            .application_id("org.example.ApertiphTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        let (kept, then) = (Rc::new(std::cell::RefCell::new(None)), std::cell::Cell::new(Some(then)));
        app.connect_activate(move |app| {
            let w = Window::new(app);
            w.present();
            *kept.borrow_mut() = Some(w.clone());
            then.take().expect("activated once")(w);
        });
        glib::timeout_add_seconds_local_once(60, || panic!("Apertiph didn't end"));
        app.run_with_args::<&str>(&[]);
    }

    /// Closing the window at once after turning a picture, and in the middle of a move from
    /// another disk. Needs a display and a home of its own: tests/grid.sh gives it both.
    #[test]
    fn window_closing_waits_for_the_work() {
        if std::env::var_os("APERTIPH_TEST_WINDOW").is_none() {
            eprintln!("no display for tests (tests/grid.sh has one): skipped");
            return;
        }
        gio::resources_register_include!("apertiph.gresource").unwrap();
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
        apertiph_core::library::add_root(
            &apertiph_core::library::open(&apertiph_core::library::default_path()).unwrap(),
            &lib,
        )
        .unwrap();
        let files: Vec<PathBuf> = (0..12u8)
            .map(|n| {
                let p = card.path().join(format!("{n}.bmp"));
                image::RgbImage::from_pixel(1500, 1000, image::Rgb([n; 3])).save(&p).unwrap();
                p
            })
            .collect();
        let (given, to) = (files.clone(), lib.clone());
        session(move |w| {
            w.organiser.place_all(given, to, true);
            w.window.close();
        });
        assert!(files.iter().all(|f| !f.exists()), "every picture was moved");
        assert_eq!(std::fs::read_dir(&lib).unwrap().count(), 12, "no part left");
        let there = files.iter().map(|f| lib.join(f.file_name().unwrap())).collect();
        session(move |w| {
            w.organiser.add_to_album(Plan { album: "Trip".into(), files: there }, None);
            w.window.close();
        });
        let conn = apertiph_core::library::open(&apertiph_core::library::default_path()).unwrap();
        assert_eq!(apertiph_core::library::album_named(&conn, "Trip").unwrap().unwrap().count, 12);

        // Rated again and again, and closed at once: the sidecar has the last rating.
        apertiph_core::settings::set_sidecars(true);
        let rated = lib.join("0.bmp");
        let given = rated.clone();
        session(move |w| {
            w.viewer.open(&[given]);
            for rating in [1, 4, 2, 5, 3] {
                w.viewer.page.activate_action(&format!("pic.rate-{rating}"), None).unwrap();
            }
            w.window.close();
        });
        let rating = apertiph_core::library::marks(&conn, &rated).unwrap().unwrap().rating;
        let sidecar = std::fs::read_to_string(apertiph_core::xmp::sidecar(&rated)).unwrap();
        assert_eq!((rating, sidecar.contains("Rating=\"3\"")), (3, true), "{sidecar}");

        // Edited, turned and renamed, and closed at once: the drawing next to it has all of that.
        let mut edits = apertiph_core::edits::Edits::new((1500, 1000));
        edits.set_crop(apertiph_core::edits::Area { x: 0, y: 0, w: 300, h: 200 });
        let fingerprint = apertiph_core::library::whole_fingerprint_now(&rated);
        let saved = apertiph_core::library::SavedEdits { svg: edits.to_svg(None), fingerprint };
        let drawing = |of: &Path| std::fs::read_to_string(apertiph_core::edits::sidecar(of));
        let given = rated.clone();
        session(move |w| {
            w.organiser.keep_edits(&given, Some(saved), |_| {});
            w.window.close();
        });
        let svg = drawing(&rated).unwrap();
        assert!(svg.contains("href=\"0.bmp\"") && svg.contains("viewBox=\"0 0 300 200\""), "{svg}");
        let given = rated.clone();
        session(move |w| {
            w.organiser.turn(vec![given], 1, None);
            w.window.close();
        });
        let svg = drawing(&rated).unwrap();
        assert!(svg.contains("viewBox=\"800 0 200 300\""), "{svg}");
        let (given, album) = (rated.clone(), lib.join("moved"));
        std::fs::create_dir(&album).unwrap();
        let to = album.clone();
        session(move |w| {
            w.organiser.place_all(vec![given], to, true);
            w.window.close();
        });
        assert!(drawing(&rated).is_err());
        assert_eq!(drawing(&album.join("0.bmp")).unwrap(), svg);
        let (given, to) = (album.join("0.bmp"), lib.clone());
        session(move |w| {
            w.organiser.place_all(vec![given.clone()], to, true);
            w.window.close();
        });
        // Taken away: so is the drawing.
        let given = rated.clone();
        session(move |w| {
            w.organiser.keep_edits(&given, None, |_| {});
            w.window.close();
        });
        assert!(drawing(&rated).is_err());

        // Undo right after a rating takes that back, not what was done before it.
        let given = rated.clone();
        session(move |w| {
            w.viewer.open(&[given]);
            for action in ["favourite", "rate-5", "undo"] {
                w.viewer.page.activate_action(&format!("pic.{action}"), None).unwrap();
            }
            w.window.close();
        });
        let marks = apertiph_core::library::marks(&conn, &rated).unwrap().unwrap();
        assert_eq!((marks.favourite, marks.rating), (true, 3));
    }

    /// Edited from the grid: back there, the picture shows with its edits.
    #[test]
    fn window_grid_shows_what_was_edited_from_it() {
        if std::env::var_os("APERTIPH_TEST_WINDOW").is_none() {
            eprintln!("no display for tests (tests/grid.sh has one): skipped");
            return;
        }
        gio::resources_register_include!("apertiph.gresource").unwrap();
        let d = TempDir::new("edited-from-grid");
        let folder = d.path().canonicalize().unwrap();
        let picture = folder.join("a.png");
        image::RgbImage::new(200, 100).save(&picture).unwrap();
        let mut conn = apertiph_core::library::open(&apertiph_core::library::default_path()).unwrap();
        apertiph_core::library::add_root(&conn, &folder).unwrap();
        apertiph_core::library::scan(&mut conn, true).unwrap();
        session(move |w| {
            glib::spawn_future_local(async move {
                let until = async |what: &str, is_so: &dyn Fn() -> bool| {
                    for _ in 0..100 {
                        if is_so() {
                            return;
                        }
                        glib::timeout_future(Duration::from_millis(100)).await;
                    }
                    panic!("not in ten seconds: {what}");
                };
                until("the thumbnail", &|| w.library.thumbnail_size(&picture) == Some((200, 100))).await;
                w.editor.open(picture.clone());
                until("the edit page", &|| w.editor.copy_to_save().is_some()).await;
                let mut edits = apertiph_core::edits::Edits::new((200, 100));
                edits.set_crop(apertiph_core::edits::Area { x: 0, y: 0, w: 50, h: 40 });
                let fingerprint = apertiph_core::library::whole_fingerprint_now(&picture);
                let saved = apertiph_core::library::SavedEdits { svg: edits.to_svg(None), fingerprint };
                w.organiser.keep_edits(&picture, Some(saved), |_| {});
                w.organiser.all_done().await;
                w.nav.pop();
                until("the edited one", &|| w.library.thumbnail_size(&picture) == Some((50, 40))).await;
                w.window.close();
            });
        });
    }

    /// Closing the window at once after Send To…, Save a Copy and the library's Export: each is made
    /// first. (Apertiph's process ends with the window.)
    #[test]
    fn window_closing_waits_for_copies() {
        if std::env::var_os("APERTIPH_TEST_WINDOW").is_none() {
            eprintln!("no display for tests (tests/grid.sh has one): skipped");
            return;
        }
        gio::resources_register_include!("apertiph.gresource").unwrap();
        let d = TempDir::new("closing-copies");
        let folder = d.path().canonicalize().unwrap();
        let picture = folder.join("a.png");
        image::RgbImage::new(3000, 2000).save(&picture).unwrap();
        let mut conn = apertiph_core::library::open(&apertiph_core::library::default_path()).unwrap();
        apertiph_core::library::add_root(&conn, &folder).unwrap();
        apertiph_core::library::scan(&mut conn, true).unwrap();
        let mut edits = apertiph_core::edits::Edits::new((3000, 2000));
        edits.crop = Some(apertiph_core::edits::Area { x: 0, y: 0, w: 2900, h: 1900 });
        let saved = apertiph_core::library::SavedEdits {
            svg: edits.to_svg(None),
            fingerprint: apertiph_core::library::whole_fingerprint_now(&picture),
        };
        apertiph_core::library::set_edits(&conn, &picture, Some(&saved)).unwrap();
        let config = glib::user_config_dir().join("apertiph");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("settings.toml"), "share-command = [\"true\", \"{uris}\"]").unwrap();

        let (to_send, to_edit) = (picture.clone(), picture.clone());
        session(move |w| {
            w.viewer.open(&[to_send]);
            w.viewer.page.activate_action("pic.send-to", None).unwrap();
            w.window.close();
        });
        let sent = glib::user_cache_dir().join("apertiph/sent");
        let is_copy = |p: &Path| image::image_dimensions(p).is_ok_and(|size| size == (2900, 1900));
        let folder_in = |p: &Path| std::fs::read_dir(p).unwrap().next().unwrap().unwrap().path();
        assert!(sent.exists() && is_copy(&folder_in(&sent).join("0/a.png")), "sent");

        let copy = folder.join("copy.png");
        let to = copy.clone();
        session(move |w| {
            w.editor.open(to_edit);
            glib::timeout_add_local(Duration::from_millis(20), move || {
                let Some(copy) = w.editor.copy_to_save() else { return glib::ControlFlow::Continue };
                w.editor.save_copy_as(copy, to.clone());
                w.window.close();
                glib::ControlFlow::Break
            });
        });
        assert!(is_copy(&copy), "the copy");

        let marks = folder.join("marks.toml");
        let to = marks.clone();
        session(move |w| {
            w.library.export_library(to);
            w.window.close();
        });
        assert!(marks.exists(), "the library's marks");
    }
}
