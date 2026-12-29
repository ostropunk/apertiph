//! The window: the library page, with the viewer page on top of it while a picture is open, and
//! the edit page on top of either while one is edited.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::editor::Editor;
use crate::grid::LibraryPage;
use crate::organise::{AddToAlbumResultFn, Organiser};
use crate::ui;
use crate::viewer::Viewer;
use apertiph_core::cli::{Request, SlideshowSource};

/// Called once with the result of a request: the text for the user and how many pictures were added, or why
/// it failed.
pub type ReplyFn = AddToAlbumResultFn;

pub struct Window {
    pub adw_window: adw::ApplicationWindow,
    navigation: adw::NavigationView,
    pub viewer: Rc<Viewer>,
    /// This is the reference that keeps it alive. Everything else holds it weakly.
    pub library_page: Rc<LibraryPage>,
    pub organiser: Rc<Organiser>,
    pub editor: Rc<Editor>,
}

/// Whether the focused widget is off the screen only for a moment, because the layout is changing. When the
/// window gets narrower or wider than a breakpoint, libadwaita hides what is in a `BreakpointBin` for a frame
/// and shows it again in its new layout.
fn is_changing_layout(window: &adw::ApplicationWindow) -> bool {
    let mut widget = GtkWindowExt::focus(window);
    while let Some(unmapped) = widget.filter(|widget| !widget.is_mapped()) {
        widget = unmapped.parent();
        if widget.as_ref().is_some_and(|parent| parent.is::<adw::BreakpointBin>() && parent.is_mapped()) {
            return true;
        }
    }
    false
}

impl Window {
    pub fn new(app: &adw::Application) -> Rc<Self> {
        let navigation = adw::NavigationView::new();
        let toast_overlay = adw::ToastOverlay::new();
        toast_overlay.set_child(Some(&navigation));
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Apertiph")
            .default_width(1200)
            .default_height(800)
            .content(&toast_overlay)
            .build();
        let library_path = apertiph_core::library::default_path();
        // If the library file can't be opened (locked, damaged), the viewer still works, on an empty library
        // in memory, and a toast says why. If it is damaged, the scanner reports it once there is a window to
        // ask in: see `Organiser::handle_damaged_library`.
        let (conn, open_error) = match apertiph_core::library::TABLES.open_to_read(&library_path) {
            Ok(conn) => (conn, None),
            Err(e) => {
                (apertiph_core::library::TABLES.open_in_memory().expect("a library in memory"), Some(e))
            }
        };
        let conn = Rc::new(conn);
        let organiser = Organiser::new(
            conn.clone(),
            apertiph_core::library::Writer::start(&apertiph_core::library::TABLES, library_path.clone()),
            &window,
            &toast_overlay,
        );
        if let Some(e) = open_error.filter(|e| !apertiph_core::library::backup::is_damage(e)) {
            glib::g_warning!("apertiph", "library {}: {e}", library_path.display());
            organiser.tell_user(&t!("library.couldnt_open", error = e));
        }
        let library_page = LibraryPage::new(&window, conn.clone(), &library_path, organiser.clone());
        let viewer = Viewer::new(&window, &navigation, conn.clone(), organiser.clone());
        let editor = Editor::new(&window, &navigation, conn, organiser.clone());
        let weak = Rc::downgrade(&editor);
        organiser.connect_open_editor(move |path| {
            if let Some(editor) = weak.upgrade() {
                editor.open(path);
            }
        });
        let weak = Rc::downgrade(&editor);
        window.connect_close_request(move |window| {
            let Some(editor) = weak.upgrade().filter(|editor| editor.has_unfinished_edits()) else {
                return glib::Propagation::Proceed;
            };
            let window = window.clone();
            editor.leave_and_then(move || window.close());
            glib::Propagation::Stop
        });
        navigation.add(&library_page.page);

        // The window's title follows the page it shows: the picture's name, or just Apertiph on the library
        // page.
        let (titled_window, library_navigation_page) = (window.clone(), library_page.page.clone());
        let update_title = move |navigation: &adw::NavigationView| {
            let title = navigation
                .visible_page()
                .filter(|page| *page != library_navigation_page)
                .map(|page| page.title());
            titled_window.set_title(Some(
                &title.map_or("Apertiph".to_string(), |name| t!("viewer.window_title", name = name)),
            ));
        };
        navigation.connect_visible_page_notify(update_title.clone());
        for page in [&viewer.page, &editor.page] {
            let (weak_navigation, update_title) = (navigation.downgrade(), update_title.clone());
            page.connect_title_notify(move |_| {
                if let Some(navigation) = weak_navigation.upgrade() {
                    update_title(&navigation);
                }
            });
        }

        let weak = Rc::downgrade(&viewer);
        library_page.connect_open(move |pictures, index| {
            let Some(viewer) = weak.upgrade() else { return };
            viewer.open_list(pictures, index);
        });

        // Tab must not reach a page that lies under another. In full screen, Tab went on from the viewer's
        // bar into the library, which can't be seen.
        let pages = [library_page.page.downgrade(), viewer.page.downgrade()];
        navigation.connect_visible_page_notify(move |navigation| {
            for page in pages.iter().filter_map(|page| page.upgrade()) {
                page.set_can_focus(navigation.visible_page().as_ref() == Some(&page));
            }
        });
        let (weak_viewer, weak_library_page, weak_editor) =
            (Rc::downgrade(&viewer), Rc::downgrade(&library_page), Rc::downgrade(&editor));
        navigation.connect_popped(move |_, page| {
            if let (Some(viewer), Some(library_page)) = (weak_viewer.upgrade(), weak_library_page.upgrade()) {
                if page == &viewer.page {
                    library_page.page.set_can_focus(true);
                    let last_picture = viewer.current_path();
                    viewer.release_pictures();
                    library_page.return_from_viewer(last_picture.as_deref());
                } else if let Some(editor) = weak_editor.upgrade().filter(|editor| page == &editor.page) {
                    editor.release_picture();
                    if viewer.is_page_showing() {
                        viewer.page.set_can_focus(true);
                        viewer.focus_page();
                    } else {
                        library_page.page.set_can_focus(true);
                        library_page.return_from_viewer(None);
                    }
                }
            }
        });

        // Toasts are shown above the tabs at the bottom and above the edit page's bars, not over them.
        let are_tabs_at_bottom = Rc::new(Cell::new(false));
        let (overlay, has_tabs_at_bottom, weak_navigation) =
            (toast_overlay.clone(), are_tabs_at_bottom.clone(), navigation.downgrade());
        let (weak_library_navigation_page, weak_editor_page) =
            (library_page.page.downgrade(), editor.page.downgrade());
        let update_toast_classes = Rc::new(move || {
            let page = weak_navigation.upgrade().and_then(|navigation| navigation.visible_page());
            let toast_classes = [
                (
                    "apertiph-above-tabs",
                    has_tabs_at_bottom.get() && page == weak_library_navigation_page.upgrade(),
                ),
                ("apertiph-above-edit-bars", page == weak_editor_page.upgrade()),
            ];
            for (class, is_wanted) in toast_classes {
                if is_wanted { overlay.add_css_class(class) } else { overlay.remove_css_class(class) }
            }
        });
        let update_classes = update_toast_classes.clone();
        library_page.connect_tabs_at_bottom(move |are_at_bottom| {
            are_tabs_at_bottom.set(are_at_bottom);
            update_classes();
        });
        navigation.connect_visible_page_notify(move |_| update_toast_classes());

        let (weak_viewer, weak_library_page, weak_editor) =
            (Rc::downgrade(&viewer), Rc::downgrade(&library_page), Rc::downgrade(&editor));
        let focus_shown_page = move || {
            let (Some(viewer), Some(library_page), Some(editor)) =
                (weak_viewer.upgrade(), weak_library_page.upgrade(), weak_editor.upgrade())
            else {
                return;
            };
            if editor.is_page_showing() {
                editor.focus_page();
            } else if viewer.is_page_showing() {
                viewer.focus_page();
            } else {
                library_page.focus_grid();
            }
        };
        crate::keys::block_unwanted_repeats(&window);
        toast_overlay
            .add_controller(crate::keys::toast_key_controller(&navigation, focus_shown_page.clone()));
        // Put the focus back on the page, where the keys work, when it is lost. Either the focused widget is
        // gone (a toast whose Undo was pressed), or it isn't on screen (a menu closed, and the picture it was
        // opened from has been scrolled out of sight).
        let has_visible_focus = |window: &adw::ApplicationWindow| {
            GtkWindowExt::focus(window).is_some_and(|widget| widget.is_mapped())
        };
        window.connect_focus_widget_notify(move |window| {
            if has_visible_focus(window) {
                return;
            }
            let (window, focus_shown_page) = (window.clone(), focus_shown_page.clone());
            let refocus_if_lost = move |window: &adw::ApplicationWindow| {
                if !has_visible_focus(window) && window.is_visible() && window.visible_dialog().is_none() {
                    focus_shown_page();
                }
            };
            // Wait until GTK has moved the focus itself: there is often no focus for a moment.
            glib::idle_add_local_full(glib::Priority::LOW, move || {
                if !is_changing_layout(&window) {
                    refocus_if_lost(&window);
                    return glib::ControlFlow::Break;
                }
                let (refocus_if_lost, frame_count) = (refocus_if_lost.clone(), Cell::new(0));
                window.add_tick_callback(move |window, _| {
                    frame_count.set(frame_count.get() + 1);
                    if frame_count.get() < 3 {
                        return glib::ControlFlow::Continue;
                    }
                    refocus_if_lost(window);
                    glib::ControlFlow::Break
                });
                glib::ControlFlow::Break
            });
        });

        // On the edit page, first ask what to do with unfinished edits.
        let (weak_viewer, weak_editor) = (Rc::downgrade(&viewer), Rc::downgrade(&editor));
        let open_pictures = Rc::new(move |paths: Vec<PathBuf>| {
            let (Some(viewer), Some(editor)) = (weak_viewer.upgrade(), weak_editor.upgrade()) else { return };
            editor.leave_and_then(move || viewer.open_paths(&paths));
        });
        for (name, is_folder) in [("open", false), ("open-folder", true)] {
            let open_pictures = open_pictures.clone();
            window.add_action(&ui::new_action(name, &viewer, move |viewer| {
                let open_pictures = open_pictures.clone();
                viewer.show_open_dialog(is_folder, move |paths| open_pictures(paths));
            }));
        }
        let shortcuts_action = gio::SimpleAction::new("shortcuts", None);
        let parent_window = window.clone();
        shortcuts_action
            .connect_activate(move |_, _| crate::keys::shortcuts_dialog().present(Some(&parent_window)));
        window.add_action(&shortcuts_action);
        // F5 starts a slideshow of the pictures shown (the viewer's or the grid's), or stops the one that
        // runs.
        let slideshow_action = gio::SimpleAction::new("slideshow", None);
        let (weak_viewer, weak_library_page) = (Rc::downgrade(&viewer), Rc::downgrade(&library_page));
        let toggle_slideshow = move || {
            let (Some(viewer), Some(library_page)) = (weak_viewer.upgrade(), weak_library_page.upgrade())
            else {
                return;
            };
            if viewer.is_slideshow_on() {
                viewer.stop_slideshow();
                return;
            }
            if !viewer.is_page_showing() {
                let (pictures, start_index) = library_page.shown_pictures_and_start_index();
                if pictures.is_empty() {
                    return;
                }
                viewer.open_list(pictures, start_index);
            }
            viewer.start_slideshow(apertiph_core::settings::slideshow_interval());
        };
        let (toggle_slideshow, weak) = (Rc::new(toggle_slideshow), Rc::downgrade(&editor));
        slideshow_action.connect_activate(move |_, _| {
            let (Some(editor), toggle_slideshow) = (weak.upgrade(), toggle_slideshow.clone()) else { return };
            editor.leave_and_then(move || toggle_slideshow());
        });
        window.add_action(&slideshow_action);
        let interval_action = gio::SimpleAction::new_stateful(
            "slideshow-interval",
            Some(glib::VariantTy::UINT32),
            &apertiph_core::settings::slideshow_interval().to_variant(),
        );
        interval_action.connect_change_state(|action, value| {
            if let Some(seconds) = value.and_then(|value| value.get::<u32>()) {
                apertiph_core::settings::set_slideshow_interval(seconds);
                action.set_state(&seconds.to_variant());
            }
        });
        window.add_action(&interval_action);
        let close_action = gio::SimpleAction::new("close", None);
        let window_to_close = window.clone();
        close_action.connect_activate(move |_, _| window_to_close.close());
        window.add_action(&close_action);

        // When the window is closed, first start turning the file of the picture on screen, if it was turned
        // only there. If work on files is going on, only hide the window.
        let (weak_viewer, closing_organiser) = (Rc::downgrade(&viewer), organiser.clone());
        window.connect_close_request(move |_| {
            if let Some(viewer) = weak_viewer.upgrade() {
                viewer.turn_file_as_shown();
            }
            if closing_organiser.hide_if_working() {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });

        // Drop files or folders onto the window.
        let drop_target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        drop_target.connect_drop(move |_, value, _, _| {
            let Ok(file_list) = value.get::<gdk::FileList>() else { return false };
            open_pictures(file_list.files().iter().filter_map(|file| file.path()).collect());
            true
        });
        window.add_controller(drop_target);

        Rc::new(Window { adw_window: window, navigation, viewer, library_page, organiser, editor })
    }

    /// Back to the library page (from the viewer).
    fn show_library_page(&self) {
        if self.navigation.visible_page().as_ref() != Some(&self.library_page.page) {
            self.navigation.pop_to_page(&self.library_page.page);
        }
    }

    /// Does what the command line or D-Bus asked.
    pub fn handle_request(self: &Rc<Self>, request: Request, reply: ReplyFn) {
        // These requests leave the picture being edited, so first ask what to do with unfinished edits.
        let shows_other_picture = matches!(
            request,
            Request::Open(_) | Request::ShowAlbum(_) | Request::ShowFolder(_) | Request::Slideshow(..)
        );
        if shows_other_picture && self.editor.is_page_showing() {
            self.present();
            let window = self.clone();
            self.editor.ask_and_leave(move |has_left| {
                if has_left {
                    window.handle_request(request, reply)
                } else {
                    reply(Err(t!("edit.unfinished")))
                }
            });
            return;
        }
        let ok_answer = |text: &str| Ok((text.to_string(), 0));
        match request {
            Request::PresentWindow => {
                self.present();
                reply(ok_answer(""));
            }
            Request::Open(paths) => {
                self.viewer.open_paths(&paths);
                self.present();
                reply(ok_answer(""));
            }
            Request::ShowAlbum(name) => {
                let result = self.library_page.show_album(&name);
                if result.is_ok() {
                    self.show_library_page();
                }
                self.present();
                reply(result.map(|_| (String::new(), 0)));
            }
            Request::ShowFolder(path) => {
                // A folder the library doesn't hold is still shown, in the viewer.
                if self.library_page.show_folder(&path).is_ok() {
                    self.show_library_page();
                    reply(ok_answer(""));
                } else {
                    self.viewer.open_paths(std::slice::from_ref(&path));
                    reply(ok_answer(&t!("window.not_library_folder")));
                }
                self.present();
            }
            // No album named: asked, in the window.
            Request::AddToAlbum(plan)
                if plan.album == apertiph_core::library::add_to_album::AlbumChoice::AskUser =>
            {
                self.present();
                // The user chooses the album in the window, so the result is shown there too.
                let organiser = self.organiser.clone();
                let reply_and_tell: ReplyFn = Box::new(move |answer| {
                    if let Ok((text, _)) = &answer {
                        organiser.tell_user(text);
                    }
                    reply(answer)
                });
                self.organiser.open_add_to_album_dialog(plan.files, Some(reply_and_tell));
            }
            Request::AddToAlbum(plan) => self.organiser.add_to_album(plan, Some(reply)),
            // The app does these, without a window.
            Request::Export(_) | Request::Import(_) | Request::ListBackups | Request::Restore(_) => {
                reply(Err(t!("window.not_here")))
            }
            Request::Slideshow(source, interval) => {
                let seconds = interval.unwrap_or_else(apertiph_core::settings::slideshow_interval);
                match source {
                    SlideshowSource::CurrentView if self.viewer.is_page_showing() => {}
                    SlideshowSource::CurrentView => {
                        let (pictures, start_index) = self.library_page.shown_pictures_and_start_index();
                        self.viewer.open_list(pictures, start_index);
                    }
                    SlideshowSource::Paths(paths) => self.viewer.open_paths(&paths),
                    SlideshowSource::Album(name) => {
                        if let Err(e) = self.library_page.show_album(&name) {
                            self.present();
                            reply(Err(e));
                            return;
                        }
                        let (pictures, _) = self.library_page.shown_pictures_and_start_index();
                        self.viewer.open_list(pictures, 0);
                    }
                }
                self.present();
                if self.viewer.current_path().is_none() {
                    reply(Err(t!("slideshow.no_pictures")));
                    return;
                }
                self.viewer.start_slideshow(seconds);
                reply(ok_answer(""));
            }
        }
    }

    pub fn present(&self) {
        let was_hidden = !self.adw_window.is_visible();
        self.adw_window.present();
        if was_hidden && self.navigation.visible_page().as_ref() == Some(&self.library_page.page) {
            let weak = std::rc::Rc::downgrade(&self.library_page);
            gtk::glib::idle_add_local_once(move || {
                let Some(library_page) = weak.upgrade() else { return };
                library_page.focus_at_start();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use apertiph_core::library::add_to_album::AddToAlbumPlan;
    use std::path::Path;
    use std::time::Duration;

    /// Runs Apertiph with a window, calls `on_window` with it, and returns when Apertiph has ended.
    fn run_until_window_closes(on_window: impl FnOnce(Rc<Window>) + 'static) {
        let app = adw::Application::builder()
            .application_id("org.example.ApertiphTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        let (kept_window, on_window) =
            (Rc::new(std::cell::RefCell::new(None)), std::cell::Cell::new(Some(on_window)));
        app.connect_activate(move |app| {
            let window = Window::new(app);
            window.present();
            *kept_window.borrow_mut() = Some(window.clone());
            on_window.take().expect("activated once")(window);
        });
        glib::timeout_add_seconds_local_once(60, || panic!("Apertiph didn't end"));
        app.run_with_args::<&str>(&[]);
    }

    /// The window is closed right after an action: turning, moving from another disk, adding to an album,
    /// rating, editing, Undo. Each is still completed. Needs a display and a home of its own: tests/grid.sh
    /// gives both.
    #[test]
    fn window_closing_waits_for_the_work() {
        if std::env::var_os("APERTIPH_TEST_WINDOW").is_none() {
            eprintln!("no display for tests (tests/grid.sh has one): skipped");
            return;
        }
        gio::resources_register_include!("apertiph.gresource").unwrap();
        let temp_dir = TempDir::new("closing");
        let picture = temp_dir.path().join("a.png");
        image::RgbImage::new(30, 20).save(&picture).unwrap();
        let picture_to_open = picture.clone();
        run_until_window_closes(move |window| {
            window.viewer.open_paths(&[picture_to_open]);
            glib::timeout_add_local(Duration::from_millis(20), move || {
                // Refused until the picture is on screen.
                if !window.viewer.is_picture_on_screen() {
                    return glib::ControlFlow::Continue;
                }
                window.viewer.page.activate_action("pic.turn-right", None).unwrap();
                window.adw_window.close();
                glib::ControlFlow::Break
            });
        });
        assert_eq!(image::image_dimensions(&picture).unwrap(), (20, 30), "turned before the end");

        let Some(other_disk) = TempDir::on_another_disk("closing") else { return };
        let library_folder = temp_dir.path().join("Pictures");
        std::fs::create_dir(&library_folder).unwrap();
        apertiph_core::library::add_root(
            &apertiph_core::library::open(&apertiph_core::library::default_path()).unwrap(),
            &library_folder,
        )
        .unwrap();
        let pictures: Vec<PathBuf> = (0..12u8)
            .map(|number| {
                let path = other_disk.path().join(format!("{number}.bmp"));
                image::RgbImage::from_pixel(1500, 1000, image::Rgb([number; 3])).save(&path).unwrap();
                path
            })
            .collect();
        let (pictures_to_move, destination) = (pictures.clone(), library_folder.clone());
        run_until_window_closes(move |window| {
            window.organiser.copy_or_move_pictures(pictures_to_move, destination, true);
            window.adw_window.close();
        });
        assert!(pictures.iter().all(|file| !file.exists()), "every picture was moved");
        assert_eq!(std::fs::read_dir(&library_folder).unwrap().count(), 12, "no part left");
        let moved_pictures =
            pictures.iter().map(|file| library_folder.join(file.file_name().unwrap())).collect();
        run_until_window_closes(move |window| {
            window
                .organiser
                .add_to_album(AddToAlbumPlan { album: "Trip".into(), files: moved_pictures }, None);
            window.adw_window.close();
        });
        let conn = apertiph_core::library::open(&apertiph_core::library::default_path()).unwrap();
        assert_eq!(apertiph_core::library::album_named(&conn, "Trip").unwrap().unwrap().count, 12);

        // Rated again and again, and closed at once: the sidecar has the last rating.
        apertiph_core::settings::set_writes_sidecars(true);
        let rated_picture = library_folder.join("0.bmp");
        let picture_to_open = rated_picture.clone();
        run_until_window_closes(move |window| {
            window.viewer.open_paths(&[picture_to_open]);
            for rating in [1, 4, 2, 5, 3] {
                window.viewer.page.activate_action(&format!("pic.rate-{rating}"), None).unwrap();
            }
            window.adw_window.close();
        });
        let rating = apertiph_core::library::marks_of(&conn, &rated_picture).unwrap().unwrap().rating;
        let sidecar = std::fs::read_to_string(apertiph_core::xmp::sidecar_path(&rated_picture)).unwrap();
        assert_eq!((rating, sidecar.contains("Rating=\"3\"")), (3, true), "{sidecar}");

        // Edit, turn and move the picture, and close the window at once each time: the edits' sidecar
        // follows.
        let mut edits = apertiph_core::edits::Edits::new((1500, 1000));
        edits.set_crop(apertiph_core::edits::PixelRect { x: 0, y: 0, w: 300, h: 200 });
        let fingerprint = apertiph_core::library::whole_file_fingerprint(&rated_picture);
        let saved_edits = apertiph_core::library::SavedEdits { svg: edits.to_svg(None), fingerprint };
        let read_edits_sidecar =
            |picture: &Path| std::fs::read_to_string(apertiph_core::edits::sidecar_path(picture));
        let picture_to_edit = rated_picture.clone();
        run_until_window_closes(move |window| {
            window.organiser.save_edits(&picture_to_edit, Some(saved_edits), |_| {});
            window.adw_window.close();
        });
        let svg = read_edits_sidecar(&rated_picture).unwrap();
        assert!(svg.contains("href=\"0.bmp\"") && svg.contains("viewBox=\"0 0 300 200\""), "{svg}");
        let picture_to_turn = rated_picture.clone();
        run_until_window_closes(move |window| {
            window.organiser.turn_files(vec![picture_to_turn], 1, None);
            window.adw_window.close();
        });
        let svg = read_edits_sidecar(&rated_picture).unwrap();
        assert!(svg.contains("viewBox=\"800 0 200 300\""), "{svg}");
        let (picture_to_move, subfolder) = (rated_picture.clone(), library_folder.join("moved"));
        std::fs::create_dir(&subfolder).unwrap();
        let destination = subfolder.clone();
        run_until_window_closes(move |window| {
            window.organiser.copy_or_move_pictures(vec![picture_to_move], destination, true);
            window.adw_window.close();
        });
        assert!(read_edits_sidecar(&rated_picture).is_err());
        assert_eq!(read_edits_sidecar(&subfolder.join("0.bmp")).unwrap(), svg);
        let (picture_to_move, destination) = (subfolder.join("0.bmp"), library_folder.clone());
        run_until_window_closes(move |window| {
            window.organiser.copy_or_move_pictures(vec![picture_to_move.clone()], destination, true);
            window.adw_window.close();
        });
        // The edits are removed, and so is their sidecar.
        let picture_to_edit = rated_picture.clone();
        run_until_window_closes(move |window| {
            window.organiser.save_edits(&picture_to_edit, None, |_| {});
            window.adw_window.close();
        });
        assert!(read_edits_sidecar(&rated_picture).is_err());

        // Undo right after a rating takes that back, not what was done before it.
        let picture_to_open = rated_picture.clone();
        run_until_window_closes(move |window| {
            window.viewer.open_paths(&[picture_to_open]);
            for action_name in ["favourite", "rate-5", "undo"] {
                window.viewer.page.activate_action(&format!("pic.{action_name}"), None).unwrap();
            }
            window.adw_window.close();
        });
        let marks = apertiph_core::library::marks_of(&conn, &rated_picture).unwrap().unwrap();
        assert_eq!((marks.is_favourite, marks.rating), (true, 3));
    }

    /// Edited from the grid: back there, the picture shows with its edits.
    #[test]
    fn window_grid_shows_what_was_edited_from_it() {
        if std::env::var_os("APERTIPH_TEST_WINDOW").is_none() {
            eprintln!("no display for tests (tests/grid.sh has one): skipped");
            return;
        }
        gio::resources_register_include!("apertiph.gresource").unwrap();
        let temp_dir = TempDir::new("edited-from-grid");
        let folder = temp_dir.path().canonicalize().unwrap();
        let picture = folder.join("a.png");
        image::RgbImage::new(200, 100).save(&picture).unwrap();
        let mut conn = apertiph_core::library::open(&apertiph_core::library::default_path()).unwrap();
        apertiph_core::library::add_root(&conn, &folder).unwrap();
        apertiph_core::library::scan(&mut conn, true).unwrap();
        run_until_window_closes(move |window| {
            glib::spawn_future_local(async move {
                let wait_until = async |awaited: &str, condition: &dyn Fn() -> bool| {
                    for _ in 0..100 {
                        if condition() {
                            return;
                        }
                        glib::timeout_future(Duration::from_millis(100)).await;
                    }
                    panic!("not in ten seconds: {awaited}");
                };
                wait_until("the thumbnail", &|| {
                    window.library_page.kept_thumbnail_size(&picture) == Some((200, 100))
                })
                .await;
                window.editor.open(picture.clone());
                wait_until("the edit page", &|| window.editor.copy_to_save().is_some()).await;
                let mut edits = apertiph_core::edits::Edits::new((200, 100));
                edits.set_crop(apertiph_core::edits::PixelRect { x: 0, y: 0, w: 50, h: 40 });
                let fingerprint = apertiph_core::library::whole_file_fingerprint(&picture);
                let saved_edits = apertiph_core::library::SavedEdits { svg: edits.to_svg(None), fingerprint };
                window.organiser.save_edits(&picture, Some(saved_edits), |_| {});
                window.organiser.wait_until_idle().await;
                window.navigation.pop();
                wait_until("the edited one", &|| {
                    window.library_page.kept_thumbnail_size(&picture) == Some((50, 40))
                })
                .await;
                window.adw_window.close();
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
        let temp_dir = TempDir::new("closing-copies");
        let folder = temp_dir.path().canonicalize().unwrap();
        let picture = folder.join("a.png");
        image::RgbImage::new(3000, 2000).save(&picture).unwrap();
        let mut conn = apertiph_core::library::open(&apertiph_core::library::default_path()).unwrap();
        apertiph_core::library::add_root(&conn, &folder).unwrap();
        apertiph_core::library::scan(&mut conn, true).unwrap();
        let mut edits = apertiph_core::edits::Edits::new((3000, 2000));
        edits.crop = Some(apertiph_core::edits::PixelRect { x: 0, y: 0, w: 2900, h: 1900 });
        let saved_edits = apertiph_core::library::SavedEdits {
            svg: edits.to_svg(None),
            fingerprint: apertiph_core::library::whole_file_fingerprint(&picture),
        };
        apertiph_core::library::set_edits(&conn, &picture, Some(&saved_edits)).unwrap();
        let config_folder = glib::user_config_dir().join("apertiph");
        std::fs::create_dir_all(&config_folder).unwrap();
        std::fs::write(config_folder.join("settings.toml"), "share-command = [\"true\", \"{uris}\"]")
            .unwrap();

        let (picture_to_send, picture_to_edit) = (picture.clone(), picture.clone());
        run_until_window_closes(move |window| {
            window.viewer.open_paths(&[picture_to_send]);
            window.viewer.page.activate_action("pic.send-to", None).unwrap();
            window.adw_window.close();
        });
        let sent_folder = glib::user_cache_dir().join("apertiph/sent");
        let is_edited_copy =
            |path: &Path| image::image_dimensions(path).is_ok_and(|size| size == (2900, 1900));
        let first_entry_in = |path: &Path| std::fs::read_dir(path).unwrap().next().unwrap().unwrap().path();
        assert!(
            sent_folder.exists() && is_edited_copy(&first_entry_in(&sent_folder).join("0/a.png")),
            "sent"
        );

        let copy_path = folder.join("copy.png");
        let destination = copy_path.clone();
        run_until_window_closes(move |window| {
            window.editor.open(picture_to_edit);
            glib::timeout_add_local(Duration::from_millis(20), move || {
                let Some(copy) = window.editor.copy_to_save() else { return glib::ControlFlow::Continue };
                window.editor.save_copy_as(copy, destination.clone());
                window.adw_window.close();
                glib::ControlFlow::Break
            });
        });
        assert!(is_edited_copy(&copy_path), "the copy");

        let marks_file = folder.join("marks.toml");
        let destination = marks_file.clone();
        run_until_window_closes(move |window| {
            window.library_page.export_library(destination);
            window.adw_window.close();
        });
        assert!(marks_file.exists(), "the library's marks");
    }
}
