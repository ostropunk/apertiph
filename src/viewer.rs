//! The viewer page: one picture at a time, stepping through a folder or the grid's list.
//! Here: its state, opening, showing and stepping. The rest is in viewer/: `build` (widgets),
//! `controls` (the bar over the picture), `loading`, `animation`, `zooming`, `turning`, `slideshow`,
//! `info_panel`, `input`.

mod animation;
mod build;
mod controls;
mod info_panel;
mod input;
mod loading;
mod slideshow;
mod turning;
#[cfg(test)]
mod window_tests;
mod zooming;

pub use slideshow::slideshow_menu;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::canvas::Canvas;
use crate::organise::{self, Change, Organiser};
use crate::{keys, ui};
use apertiph_core::fsx::name_of;
use apertiph_core::info::PictureInfo;
use apertiph_core::turn_log::{TurnLog, Turns};
use apertiph_core::{decode, folder, info, library, zoom};
use rusqlite::Connection;

/// A key pressed sooner than this after the slideshow went on was meant for the picture before.
const NEW_SLIDE_SEEN_AFTER: Duration = Duration::from_millis(500);

/// Gets the path of the picture on screen (None: none).
type CurrentPictureHandler = Box<dyn Fn(Option<&Path>)>;

/// A file's change date and size. If they differ, another program has changed the file.
type FileStamp = Option<(std::time::SystemTime, u64)>;

#[derive(Clone)]
struct LoadedPicture {
    /// All its pixels: one frame, or an animation's, each with how long it shows (ms). Empty while
    /// only `fitted_texture` is kept.
    frames: Vec<(gdk::Texture, u32)>,
    /// The picture as large as the screen shows it when it is fitted. Only for a still picture that is
    /// larger than that.
    fitted_texture: Option<gdk::Texture>,
    /// The whole picture's size in pixels.
    size: (u32, u32),
    /// An animation too big to keep: only its first frame is here, the rest is read while it plays.
    is_long_animation: bool,
    info: PictureInfo,
    /// Shown with its quick edits.
    has_edits: bool,
    /// Something to tell the user about the edits, once.
    edits_note: RefCell<Option<String>>,
    /// The turns its file had had when the picture was read, and the file's date and size then.
    turns: Turns,
    stamp: FileStamp,
}

impl LoadedPicture {
    fn is_animated(&self) -> bool {
        self.is_long_animation || self.frames.len() > 1
    }
}

enum CacheEntry {
    Ready(Rc<LoadedPicture>),
    Failed(String, PictureInfo),
}

pub struct Viewer {
    pub page: adw::NavigationPage,
    window: adw::ApplicationWindow,
    nav: adw::NavigationView,
    actions: gio::SimpleActionGroup,
    conn: Rc<Connection>,
    organiser: Rc<Organiser>,
    /// The picture takes the focus as soon as it is shown, wherever GTK put the focus meanwhile. Set when
    /// the page opens.
    wants_focus: Rc<Cell<bool>>,
    title: adw::WindowTitle,
    toolbar: adw::ToolbarView,
    stack: gtk::Stack,
    scroller: gtk::ScrolledWindow,
    canvas: Canvas,
    error_page: adw::StatusPage,
    info_split_view: adw::OverlaySplitView,
    info_box: gtk::Box,
    zoom_button: gtk::Button,
    files: RefCell<Vec<PathBuf>>,
    current_index: Cell<usize>,
    cache: RefCell<HashMap<PathBuf, CacheEntry>>,
    /// The pictures being read, each with the number of its reading. If a part comes with another number,
    /// it is not wanted any more.
    load_numbers: RefCell<HashMap<PathBuf, u64>>,
    last_load_number: Cell<u64>,
    /// The `showing_id` of the picture that is on screen. (While another is being read, it differs from
    /// `showing_id`.)
    on_screen_showing_id: Cell<u64>,
    /// When the picture was asked for. None once it is on screen.
    show_requested_at: Cell<Option<Instant>>,
    /// The `showing_id` of the picture that has been on screen for a moment: all its pixels are read.
    looked_at_showing_id: Cell<u64>,
    /// The direction of the last step: -1 back, 1 on, 0 none yet.
    last_step_direction: Cell<i8>,
    /// Goes up by one whenever another picture is shown.
    showing_id: Cell<u64>,
    animation: RefCell<Option<animation::Animation>>,
    pending_scroll: Cell<(Option<f64>, Option<f64>)>,
    pointer_position: Cell<Option<(f64, f64)>>,
    wheel_distance: Cell<f64>,
    slideshow: RefCell<slideshow::Slideshow>,
    /// When the slideshow last went on by itself.
    slideshow_advanced_at: Cell<Option<Instant>>,
    /// Called with the picture on screen whenever it changes (None: none).
    current_picture_handlers: RefCell<Vec<CurrentPictureHandler>>,
    /// Turning the picture on screen (see `turning`).
    turns_on_screen: turning::TurnsOnScreen,
    /// Lies over the picture and holds the bar with the controls (see `controls`).
    overlay: gtk::Overlay,
    controls: controls::Controls,
    optional_controls: build::OptionalControls,
    /// What the ☰ menu was last made for.
    menu_state: Cell<build::MenuState>,
}

impl Viewer {
    pub fn new(
        window: &adw::ApplicationWindow,
        nav: &adw::NavigationView,
        conn: Rc<Connection>,
        organiser: Rc<Organiser>,
    ) -> Rc<Self> {
        let build::Widgets {
            page,
            title,
            toolbar,
            stack,
            scroller,
            canvas,
            error_page,
            info_split_view,
            info_box,
            zoom_button,
            actions,
            overlay,
            controls,
            optional_controls,
        } = build::build_widgets();

        let viewer = Rc::new(Viewer {
            page,
            window: window.clone(),
            nav: nav.clone(),
            actions,
            conn,
            organiser,
            wants_focus: Rc::default(),
            title,
            toolbar,
            stack,
            scroller,
            canvas,
            error_page,
            info_split_view,
            info_box,
            zoom_button,
            files: RefCell::default(),
            current_index: Cell::new(0),
            cache: RefCell::default(),
            load_numbers: RefCell::default(),
            last_load_number: Cell::new(0),
            on_screen_showing_id: Cell::new(0),
            show_requested_at: Cell::new(None),
            looked_at_showing_id: Cell::new(0),
            last_step_direction: Cell::new(0),
            showing_id: Cell::new(0),
            animation: RefCell::default(),
            pending_scroll: Cell::new((None, None)),
            pointer_position: Cell::new(None),
            wheel_distance: Cell::new(0.0),
            slideshow: RefCell::default(),
            slideshow_advanced_at: Cell::new(None),
            current_picture_handlers: RefCell::default(),
            turns_on_screen: turning::TurnsOnScreen::default(),
            overlay,
            controls,
            optional_controls,
            menu_state: Cell::default(),
        });
        viewer.add_actions();
        viewer.add_picture_actions();
        viewer.connect_controls();
        // When the page has slid in, the focus may be elsewhere: the grid that had it was hidden, and
        // GTK moved it on, for example to a toast. Move it into the page, where its keys work.
        let weak = Rc::downgrade(&viewer);
        nav.connect_pushed(move |nav| {
            if let Some(viewer) =
                weak.upgrade().filter(|viewer| nav.visible_page().as_ref() == Some(&viewer.page))
            {
                viewer.focus_page();
            }
        });
        viewer.connect_input();
        viewer.update_zoom_label();
        viewer.show_current_picture();
        viewer
    }

    /// Called before another picture is opened. Unless the page is showing, it removes the last picture
    /// from it, so that a screen reader doesn't read the old name when the focus comes to the picture.
    fn clear_hidden_page(&self) {
        if self.is_page_showing() {
            return;
        }
        self.canvas.set_texture(None);
        self.stack.set_visible_child_name("picture");
        // Its controls show with the next picture, then fade.
        self.show_controls_with_next_picture();
    }

    /// Brings the viewer page up, unless it is already showing.
    fn show_page(self: &Rc<Self>) {
        if !self.is_page_showing() {
            self.nav.push(&self.page);
        }
        // The viewer's keys work while the focus is in it: bring it here once the page is up.
        self.wants_focus.set(true);
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(viewer) = weak.upgrade() else { return };
            viewer.focus_page();
        });
    }

    fn is_focus_in_page(&self) -> bool {
        gtk::prelude::GtkWindowExt::focus(&self.window).is_some_and(|widget| widget.is_ancestor(&self.page))
    }

    /// Whether the focus is on the picture, or on what shows in its place.
    fn is_focus_in_stack(&self) -> bool {
        gtk::prelude::GtkWindowExt::focus(&self.window).is_some_and(|widget| widget.is_ancestor(&self.stack))
    }

    /// Whether something that can be seen has the focus.
    fn is_focus_on_screen(&self) -> bool {
        gtk::prelude::GtkWindowExt::focus(&self.window).is_some_and(|widget| widget.is_mapped())
    }

    /// Gives the focus to the picture; if none shows, to the error page; else to the page's first control.
    pub fn focus_page(&self) {
        let has_taken_focus = match self.stack.visible_child_name().as_deref() {
            Some("picture") => self.canvas.grab_focus(),
            Some("error") => self.error_page.child_focus(gtk::DirectionType::TabForward),
            _ => false,
        };
        if has_taken_focus {
            return;
        }
        if !self.is_focus_in_page() {
            self.page.child_focus(gtk::DirectionType::TabForward);
        }
    }

    /// The page was left: stops animations, leaves full screen and frees the pictures.
    pub fn release_pictures(self: &Rc<Self>) {
        self.finish_turns();
        self.stop_slideshow();
        self.end_animation();
        self.notify_current_picture(None);
        self.wants_focus.set(false);
        self.showing_id.set(self.showing_id.get() + 1);
        if self.window.is_fullscreen() {
            self.window.unfullscreen();
        }
        self.forget_all_pictures();
        self.canvas.set_texture(None);
    }

    /// Frees the pictures that were read, and forgets those being read.
    fn forget_all_pictures(&self) {
        self.cache.borrow_mut().clear();
        self.load_numbers.borrow_mut().clear();
        self.last_step_direction.set(0);
    }

    /// Shows `files[index]`, stepping through `files` in that order (from the grid).
    pub fn open_list(self: &Rc<Self>, files: Vec<PathBuf>, index: usize) {
        self.forget_all_pictures();
        *self.files.borrow_mut() = files;
        self.current_index.set(index);
        self.clear_hidden_page();
        self.show_current_picture();
        self.show_page();
    }

    // --- opening -------------------------------------------------------------------------

    pub fn open_paths(self: &Rc<Self>, paths: &[PathBuf]) {
        self.clear_hidden_page();
        match folder::open_paths(paths) {
            Ok(opened) => {
                self.forget_all_pictures();
                *self.files.borrow_mut() = opened.pictures;
                self.current_index.set(opened.start_index);
                if self.files.borrow().is_empty() && !paths.is_empty() {
                    self.show_open_error(&t!("empty.here"), &paths[0].display().to_string());
                } else {
                    self.show_current_picture();
                }
            }
            Err(e) => {
                let path_text = paths.first().map(|path| path.display().to_string()).unwrap_or_default();
                self.files.borrow_mut().clear();
                self.show_open_error(
                    &t!("viewer.cant_open"),
                    &t!("viewer.what_error", what = path_text, error = e),
                );
            }
        }
        self.show_page();
    }

    /// Asks for a picture or folder; `open_chosen` gets the one chosen.
    pub fn show_open_dialog(
        self: &Rc<Self>,
        is_for_folder: bool,
        open_chosen: impl Fn(Vec<PathBuf>) + 'static,
    ) {
        let dialog = gtk::FileDialog::builder()
            .title(if is_for_folder { t!("viewer.open_folder") } else { t!("viewer.open_picture") })
            .modal(true)
            .build();
        if let Some(folder) = self.current_path().and_then(|path| path.parent().map(Path::to_path_buf)) {
            dialog.set_initial_folder(Some(&gio::File::for_path(folder)));
        }
        if !is_for_folder {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some(&t!("library.pictures")));
            for extension in folder::PICTURE_EXTENSIONS.iter().chain(apertiph_core::raw::EXTENSIONS) {
                filter.add_suffix(extension);
            }
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            dialog.set_filters(Some(&filters));
            dialog.set_default_filter(Some(&filter));
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(viewer) = weak.upgrade() else { return };
            let chosen = if is_for_folder {
                dialog.select_folder_future(Some(&viewer.window)).await
            } else {
                dialog.open_future(Some(&viewer.window)).await
            };
            if let Some(path) = chosen.ok().and_then(|file| file.path()) {
                open_chosen(vec![path]);
            }
        });
    }

    // --- showing -------------------------------------------------------------------------

    pub fn current_path(&self) -> Option<PathBuf> {
        self.files.borrow().get(self.current_index.get()).cloned()
    }

    /// Whether the viewer page is up.
    pub fn is_page_showing(&self) -> bool {
        self.nav.visible_page().as_ref() == Some(&self.page)
    }

    /// Whether the picture itself is on screen (not still being read).
    #[cfg(test)]
    pub fn is_picture_on_screen(&self) -> bool {
        self.canvas.picture_size().is_some()
    }

    /// `handler` gets the picture on screen each time it changes (None: the viewer was left).
    pub fn connect_current_picture_changed(&self, handler: impl Fn(Option<&Path>) + 'static) {
        self.current_picture_handlers.borrow_mut().push(Box::new(handler));
    }

    fn notify_current_picture(&self, path: Option<&Path>) {
        for handler in self.current_picture_handlers.borrow().iter() {
            handler(path);
        }
    }

    /// "3 of 9"
    fn list_position_text(&self) -> String {
        t!("viewer.of", index = self.current_index.get() + 1, count = self.files.borrow().len())
    }

    fn show_list_position(&self, has_edits: bool) {
        let position_text = self.list_position_text();
        self.title.set_subtitle(&if has_edits {
            t!("viewer.edited", count = position_text)
        } else {
            position_text
        });
    }

    fn announce(&self, text: &str) {
        ui::announce(&self.window, text);
    }

    fn show_open_error(self: &Rc<Self>, title: &str, detail: &str) {
        self.showing_id.set(self.showing_id.get() + 1);
        self.title.set_title("Apertiph");
        self.title.set_subtitle("");
        self.page.set_title(&t!("viewer.picture"));
        self.explain_error(title, detail);
        self.update_info_panel(None);
    }

    /// Shows the error page with what is wrong, and has a screen reader say it: as the name of what gets
    /// the focus there, or as an announcement if the focus doesn't move.
    fn explain_error(self: &Rc<Self>, title: &str, detail: &str) {
        let text = t!("sentence.then", text = title, more = detail);
        self.error_page.set_title(title);
        self.error_page.set_description(Some(&glib::markup_escape_text(detail)));
        // (Inside the page is a scrolled window, which takes the focus.)
        if let Some(scrolled_window) = self.error_page.first_child() {
            scrolled_window.update_property(&[gtk::accessible::Property::Label(&text)]);
        }
        self.end_animation();
        self.update_animation_button();
        let has_focus = self.is_focus_in_stack();
        let had_focus = has_focus && self.stack.visible_child_name().as_deref() == Some("error");
        self.stack.set_visible_child_name("error");
        self.set_picture_actions_enabled(false);
        if !had_focus && (has_focus || self.wants_focus.get() || !self.is_focus_on_screen()) {
            // The page gets the focus, now or once it is up; then a screen reader says its name.
            self.wants_focus.set(!self.error_page.child_focus(gtk::DirectionType::TabForward));
        } else {
            self.announce(&text);
        }
    }

    fn show_current_picture(self: &Rc<Self>) {
        self.controls.close_picture_menu();
        self.finish_turns();
        self.end_animation();
        self.showing_id.set(self.showing_id.get() + 1);
        self.show_requested_at.set(Some(Instant::now()));
        self.notify_current_picture(self.current_path().as_deref());
        self.restart_slide_timer();
        let Some(path) = self.current_path() else {
            self.title.set_title("Apertiph");
            self.title.set_subtitle("");
            self.page.set_title(&t!("viewer.picture"));
            self.stack.set_visible_child_name("empty");
            self.set_picture_actions_enabled(false);
            self.update_info_panel(None);
            return;
        };
        let name = name_of(&path);
        let position_text = self.list_position_text();
        self.title.set_title(&name);
        self.title.set_subtitle(&position_text);
        self.page.set_title(&name);
        self.canvas.update_property(&[
            gtk::accessible::Property::Label(&name),
            gtk::accessible::Property::Description(""),
        ]);
        self.announce(&t!("cell.and", text = name, more = position_text));
        self.begin_turns(&path);
        self.canvas.set_quarter_turns(0);
        self.canvas.set_zoom(None);

        self.forget_if_turned(&path);
        if self.cache.borrow().contains_key(&path) {
            self.display_picture(&path);
        } else {
            // A spinner only if the picture takes a moment; a quick one just appears.
            let (weak, showing_id, loading_path) = (Rc::downgrade(self), self.showing_id.get(), path.clone());
            glib::timeout_add_local_once(Duration::from_millis(150), move || {
                let is_still_loading = |viewer: &Rc<Viewer>| {
                    viewer.showing_id.get() == showing_id
                        && !viewer.cache.borrow().contains_key(&loading_path)
                };
                if let Some(viewer) = weak.upgrade().filter(is_still_loading) {
                    // The picture is hidden now. Keep the focus in the page (else GTK moves it
                    // anywhere, and the page's keys stop working), and give it to the picture later.
                    let had_focus = viewer.is_focus_in_page();
                    if viewer.is_focus_in_stack() {
                        viewer.wants_focus.set(true);
                    }
                    viewer.stack.set_visible_child_name("loading");
                    viewer.set_picture_actions_enabled(false);
                    if had_focus && !viewer.is_focus_in_page() {
                        viewer.page.child_focus(gtk::DirectionType::TabForward);
                    }
                }
            });
        }
        self.tidy_cache();
        self.load_next();
    }

    /// Zooming and rotating only make sense with a picture on screen.
    fn set_picture_actions_enabled(self: &Rc<Self>, is_enabled: bool) {
        for name in ["zoom-in", "zoom-out", "zoom-fit", "zoom-original", "zoom-toggle"] {
            ui::set_action_enabled(&self.actions, name, is_enabled);
        }
        self.update_visible_controls(is_enabled);
    }

    /// Shows only the controls that can do something: stepping and the slideshow with more than one
    /// picture, zoom and rotating with a picture on screen, the rest with one open.
    fn update_visible_controls(self: &Rc<Self>, is_picture_shown: bool) {
        // While a picture is being read, the controls stay as they were (no flicker).
        if self.stack.visible_child_name().as_deref() == Some("loading") {
            return;
        }
        let has_picture = self.current_path().is_some();
        let has_many = self.files.borrow().len() > 1;
        let optional_controls = &self.optional_controls;
        optional_controls.zoom_box.set_visible(is_picture_shown);
        optional_controls.fullscreen_button.set_visible(has_picture);
        optional_controls.info_toggle.set_visible(has_picture);
        if !has_picture {
            self.info_split_view.set_show_sidebar(false);
        }
        let is_misnamed = self.current_path().is_some_and(|path| organise::has_misnamed(&[path]));
        let is_still = self.loaded_current_picture().is_some_and(|picture| picture.frames.len() == 1);
        let state = build::MenuState {
            has_picture,
            is_picture_shown,
            has_many,
            is_misnamed,
            can_edit: is_picture_shown && is_still,
        };
        if self.menu_state.replace(state) != state {
            optional_controls.menu_button.set_menu_model(Some(&build::main_menu(state)));
        }
        self.update_bar(is_picture_shown, has_many, has_picture);
    }

    // --- moving --------------------------------------------------------------------------

    fn go_to_index(self: &Rc<Self>, index: usize) {
        let count = self.files.borrow().len();
        if count == 0 {
            return;
        }
        if index >= count || index == self.current_index.get() {
            self.window.error_bell();
            self.announce(&if index >= count { t!("viewer.last") } else { t!("viewer.already_there") });
            return;
        }
        self.last_step_direction.set(if index < self.current_index.get() { -1 } else { 1 });
        self.current_index.set(index);
        self.show_current_picture();
    }

    fn step_by(self: &Rc<Self>, delta: isize) {
        let index = self.current_index.get();
        match index.checked_add_signed(delta) {
            Some(new_index) if new_index < self.files.borrow().len() => self.go_to_index(new_index),
            _ => {
                self.window.error_bell();
                self.announce(&if delta < 0 { t!("viewer.first") } else { t!("viewer.last") });
            }
        }
    }

    fn add_picture_actions(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let picture_actions = self.organiser.picture_actions(
            move || weak.upgrade().map_or_else(|| Ok(vec![]), |viewer| viewer.turn_file_and_get_targets()),
            || None,
        );
        self.override_turn_actions(&picture_actions);
        // The file gets the turns on screen before it is edited.
        picture_actions.add_action(&ui::new_action_no_repeat("edit", self, |viewer| {
            let Some(path) = viewer.current_path() else { return };
            viewer.stop_slideshow();
            viewer.turn_file_as_shown();
            viewer.organiser.edit_picture(vec![path]);
        }));
        self.page.insert_action_group("pic", Some(&picture_actions));
        self.page.add_controller(keys::page_key_controller("pic."));
        let weak = Rc::downgrade(self);
        self.organiser.connect_changed(move |change| {
            let Some(viewer) = weak.upgrade() else { return };
            match change {
                Change::Marks | Change::LibraryReplaced => viewer.refresh_info(),
                Change::Files { moved, removed } => viewer.follow_file_changes(moved, removed),
                Change::Trashed(removed) => viewer.follow_file_changes(&[], removed),
                Change::Undone { moved, .. } => {
                    viewer.follow_file_changes(moved, &[]);
                    viewer.refresh_info();
                }
                Change::OutsideEntriesAdded => {}
                Change::Edited(path) => viewer.reload_edited(path),
                Change::Turned {
                    turned: turned_paths,
                    turns_after,
                    failed: failed_paths,
                    quarter_turns,
                    showing_id,
                } => viewer.follow_turned_files(
                    turned_paths,
                    turns_after,
                    failed_paths,
                    *quarter_turns,
                    *showing_id,
                ),
            }
        });
    }

    /// The picture an action is for. An error if a slideshow has just gone on to a picture that the user
    /// hadn't seen yet: the text to show instead of doing the action.
    fn check_seen_and_get_targets(&self) -> Result<Vec<PathBuf>, String> {
        let Some(path) = self.current_path() else { return Ok(vec![]) };
        if self
            .slideshow_advanced_at
            .take()
            .is_some_and(|advanced_at| advanced_at.elapsed() < NEW_SLIDE_SEEN_AFTER)
        {
            return Err(t!("slideshow.just_went_on", name = name_of(&path)));
        }
        Ok(vec![path])
    }

    /// Turns the file as the picture shows, and gives the same paths: what is deleted, sent or copied is
    /// the picture as it shows.
    fn turn_file_and_get_targets(self: &Rc<Self>) -> Result<Vec<PathBuf>, String> {
        self.turn_file_as_shown();
        self.check_seen_and_get_targets()
    }

    /// Forgets what was read of the picture, and what is being read now: it is out of date.
    fn forget_picture(&self, path: &Path) {
        self.cache.borrow_mut().remove(path);
        self.load_numbers.borrow_mut().remove(path);
    }

    /// The picture on screen, if it is read.
    fn loaded_current_picture(&self) -> Option<Rc<LoadedPicture>> {
        self.loaded_picture(&self.current_path()?)
    }

    /// A picture's quick edits changed: read again with them.
    fn reload_edited(self: &Rc<Self>, path: &Path) {
        self.forget_picture(path);
        if self.current_path().as_deref() == Some(path) && self.page.parent().is_some() {
            self.show_current_picture();
        }
    }

    /// Apertiph moved, renamed or trashed files: updates the list.
    fn follow_file_changes(self: &Rc<Self>, moved: &[(PathBuf, PathBuf)], removed: &[PathBuf]) {
        let current_path = self.current_path();
        // (There may be thousands: a map finds each at once, without searching the list.)
        let moved: HashMap<&PathBuf, &PathBuf> =
            moved.iter().map(|(old_path, new_path)| (old_path, new_path)).collect();
        let removed: HashSet<&PathBuf> = removed.iter().collect();
        let mut files = self.files.borrow_mut();
        for path in files.iter_mut() {
            if let Some(new_path) = moved.get(path) {
                *path = new_path.to_path_buf();
            }
        }
        let count_before = files.len();
        files.retain(|path| !removed.contains(path));
        let is_current_gone = current_path.as_ref().is_some_and(|path| removed.contains(path));
        // Keep the place in the list: the picture after a trashed one takes its index.
        let new_current_path = current_path.as_ref().map(|path| moved.get(path).copied().unwrap_or(path));
        let new_index = files
            .iter()
            .position(|path| Some(path) == new_current_path)
            .unwrap_or(self.current_index.get().min(files.len().saturating_sub(1)));
        let has_changed = count_before != files.len() || !moved.is_empty();
        drop(files);
        if !has_changed {
            return;
        }
        self.current_index.set(new_index);
        self.cache.borrow_mut().retain(|path, _| !removed.contains(path) && !moved.contains_key(path));
        if is_current_gone || current_path.as_ref().is_some_and(|path| moved.contains_key(path)) {
            if self.is_page_showing() && self.files.borrow().is_empty() {
                self.nav.pop();
            } else if self.page.parent().is_some() {
                // (Also while the edit page lies over the viewer.)
                self.show_current_picture();
            }
        } else {
            // Only "3 of 9" changes.
            self.show_list_position(self.loaded_current_picture().is_some_and(|picture| picture.has_edits));
        }
    }
}
