//! The viewer page: one picture at a time, stepping through a folder or the grid's list.
//! Here: its state, opening, showing and stepping; the rest is in viewer/: `build` (widgets),
//! `loading`, `zooming`, `slideshow`, `info_panel`, `input`.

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
use crate::fsx::name_of;
use crate::info::Info;
use crate::organise::{self, Change, Organiser};
use crate::turn_log::{TurnLog, Turns};
use crate::{decode, folder, info, keys, library, ui, zoom};
use rusqlite::Connection;

/// A key pressed sooner than this after a slideshow went on was meant for the picture before.
const SEEN_AFTER: Duration = Duration::from_millis(500);

/// Told the picture on screen.
type CurrentFn = Box<dyn Fn(Option<&Path>)>;

/// A file's date and size: with others, it is another picture.
type Stamp = Option<(std::time::SystemTime, u64)>;

#[derive(Clone)]
struct Loaded {
    /// Every pixel: one frame, or an animation's, each with how long it shows (ms). Empty while
    /// only `fitted` is kept.
    frames: Vec<(gdk::Texture, u32)>,
    /// As large as the screen shows it when it is fitted (a still picture larger than that).
    fitted: Option<gdk::Texture>,
    /// In pixels, all of them.
    size: (u32, u32),
    /// An animation too big to keep: only its first frame is here, the rest is read as it plays.
    long: bool,
    info: Info,
    /// Shown with its quick edits.
    edited: bool,
    /// Something to say about them, once.
    note: RefCell<Option<String>>,
    /// The turns its file had had when `fitted` (or the whole picture) was read, and the file then.
    turns: Turns,
    stamp: Stamp,
}

impl Loaded {
    fn is_animated(&self) -> bool {
        self.long || self.frames.len() > 1
    }
}

enum Entry {
    Ready(Rc<Loaded>),
    Failed(String, Info),
}

pub struct Viewer {
    pub page: adw::NavigationPage,
    window: adw::ApplicationWindow,
    nav: adw::NavigationView,
    actions: gio::SimpleActionGroup,
    conn: Rc<Connection>,
    organiser: Rc<Organiser>,
    /// Just opened: the picture takes the focus as soon as it is shown, wherever GTK put it meanwhile.
    wants_focus: Rc<Cell<bool>>,
    title: adw::WindowTitle,
    toolbar: adw::ToolbarView,
    stack: gtk::Stack,
    scroller: gtk::ScrolledWindow,
    canvas: Canvas,
    error_page: adw::StatusPage,
    split: adw::OverlaySplitView,
    info_box: gtk::Box,
    zoom_button: gtk::Button,
    files: RefCell<Vec<PathBuf>>,
    index: Cell<usize>,
    cache: RefCell<HashMap<PathBuf, Entry>>,
    /// The pictures being read, each with its number of `reads`: what comes with another number
    /// is not wanted any more.
    loading: RefCell<HashMap<PathBuf, u64>>,
    reads: Cell<u64>,
    /// The values of `shown` for which the picture is on screen, and has been for a moment.
    displayed: Cell<u64>,
    /// When it was asked for, until it is on screen.
    shown_at: Cell<Option<Instant>>,
    looked_at: Cell<u64>,
    /// The way of the last step: -1 back, 1 on, 0 none yet.
    last_step: Cell<i8>,
    /// Bumped whenever another picture is shown.
    shown: Cell<u64>,
    animation: RefCell<Option<animation::Animation>>,
    pending_scroll: Cell<(Option<f64>, Option<f64>)>,
    pointer: Cell<Option<(f64, f64)>>,
    wheel: Cell<f64>,
    /// The running slideshow: seconds per picture, its timer, and whether it is paused.
    slideshow: Cell<Option<u32>>,
    slideshow_timer: RefCell<Option<glib::SourceId>>,
    is_slideshow_paused: Cell<bool>,
    /// When the slideshow last went on by itself.
    went_on_at: Cell<Option<Instant>>,
    /// Told the picture on screen whenever it changes (None: none).
    on_current: RefCell<Vec<CurrentFn>>,
    /// Turning the picture on screen (see `turning`).
    turns: turning::TurnsOnScreen,
    /// The bar over the picture (see `controls`).
    overlay: gtk::Overlay,
    controls: controls::Controls,
    header: build::Header,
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
            split,
            info_box,
            zoom_button,
            actions,
            overlay,
            controls,
            header,
        } = build::widgets();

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
            split,
            info_box,
            zoom_button,
            files: RefCell::default(),
            index: Cell::new(0),
            cache: RefCell::default(),
            loading: RefCell::default(),
            reads: Cell::new(0),
            displayed: Cell::new(0),
            shown_at: Cell::new(None),
            looked_at: Cell::new(0),
            last_step: Cell::new(0),
            shown: Cell::new(0),
            animation: RefCell::default(),
            pending_scroll: Cell::new((None, None)),
            pointer: Cell::new(None),
            wheel: Cell::new(0.0),
            slideshow: Cell::new(None),
            slideshow_timer: RefCell::default(),
            is_slideshow_paused: Cell::new(false),
            went_on_at: Cell::new(None),
            on_current: RefCell::default(),
            turns: turning::TurnsOnScreen::default(),
            overlay,
            controls,
            header,
            menu_state: Cell::default(),
        });
        viewer.add_actions();
        viewer.add_picture_actions();
        viewer.connect_controls();
        // When the page has slid in, the focus may have gone elsewhere (the grid that had it
        // was hidden, and GTK moved it on, to a toast for one): into the page, where its keys work.
        let weak = Rc::downgrade(&viewer);
        nav.connect_pushed(move |nav| {
            if let Some(v) = weak.upgrade().filter(|v| nav.visible_page().as_ref() == Some(&v.page)) {
                v.focus_page();
            }
        });
        viewer.connect_input();
        viewer.update_zoom_label();
        viewer.show_current();
        viewer
    }

    /// Before another picture is opened: unless the page is showing, nothing of the picture shown
    /// last is left on it, so the focus comes to the picture's own place, by its own name.
    fn clear_page(&self) {
        if self.showing() {
            return;
        }
        self.canvas.set_texture(None);
        self.stack.set_visible_child_name("picture");
        // Its controls show at first, then fade.
        self.greet_controls();
    }

    /// Brings the viewer page up, unless it is already showing.
    fn show_page(self: &Rc<Self>) {
        if !self.showing() {
            self.nav.push(&self.page);
        }
        // The viewer's keys work while the focus is in it: bring it here once the page is up.
        self.wants_focus.set(true);
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(v) = weak.upgrade() else { return };
            v.focus_page();
        });
    }

    fn focus_in_page(&self) -> bool {
        gtk::prelude::GtkWindowExt::focus(&self.window).is_some_and(|f| f.is_ancestor(&self.page))
    }

    /// The focus is on the picture, or on what shows in its place.
    fn is_focus_in_stack(&self) -> bool {
        gtk::prelude::GtkWindowExt::focus(&self.window).is_some_and(|f| f.is_ancestor(&self.stack))
    }

    /// Something that can be seen has the focus.
    fn is_focus_on_screen(&self) -> bool {
        gtk::prelude::GtkWindowExt::focus(&self.window).is_some_and(|f| f.is_mapped())
    }

    /// The picture takes the focus; without one, what says why; else the first control of the page.
    pub fn focus_page(&self) {
        let taken = match self.stack.visible_child_name().as_deref() {
            Some("picture") => self.canvas.grab_focus(),
            Some("error") => self.error_page.child_focus(gtk::DirectionType::TabForward),
            _ => false,
        };
        if taken {
            return;
        }
        if !self.focus_in_page() {
            self.page.child_focus(gtk::DirectionType::TabForward);
        }
    }

    /// The page was left: stop animations, leave full screen and let go of the pictures.
    pub fn leave(self: &Rc<Self>) {
        self.settle_turns();
        self.stop_slideshow();
        self.end_animation();
        self.tell_current(None);
        self.wants_focus.set(false);
        self.shown.set(self.shown.get() + 1);
        if self.window.is_fullscreen() {
            self.window.unfullscreen();
        }
        self.forget_pictures();
        self.canvas.set_texture(None);
    }

    /// Lets go of the pictures read, and of those being read.
    fn forget_pictures(&self) {
        self.cache.borrow_mut().clear();
        self.loading.borrow_mut().clear();
        self.last_step.set(0);
    }

    /// Shows `files[index]`, stepping through `files` in that order (from the grid).
    pub fn open_list(self: &Rc<Self>, files: Vec<PathBuf>, index: usize) {
        self.forget_pictures();
        *self.files.borrow_mut() = files;
        self.index.set(index);
        self.clear_page();
        self.show_current();
        self.show_page();
    }

    // --- opening -------------------------------------------------------------------------

    pub fn open(self: &Rc<Self>, paths: &[PathBuf]) {
        self.clear_page();
        match folder::open(paths) {
            Ok(o) => {
                self.forget_pictures();
                *self.files.borrow_mut() = o.files;
                self.index.set(o.index);
                if self.files.borrow().is_empty() && !paths.is_empty() {
                    self.show_error_page(&t!("empty.here"), &paths[0].display().to_string());
                } else {
                    self.show_current();
                }
            }
            Err(e) => {
                let what = paths.first().map(|p| p.display().to_string()).unwrap_or_default();
                self.files.borrow_mut().clear();
                self.show_error_page(
                    &t!("viewer.cant_open"),
                    &t!("viewer.what_error", what = what, error = e),
                );
            }
        }
        self.show_page();
    }

    /// Asks for a picture or folder; `open` gets the one chosen.
    pub fn open_dialog(self: &Rc<Self>, want_folder: bool, open: impl Fn(Vec<PathBuf>) + 'static) {
        let dialog = gtk::FileDialog::builder()
            .title(if want_folder { t!("viewer.open_folder") } else { t!("viewer.open_picture") })
            .modal(true)
            .build();
        if let Some(dir) = self.current().and_then(|p| p.parent().map(Path::to_path_buf)) {
            dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
        }
        if !want_folder {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some(&t!("library.pictures")));
            for ext in folder::EXTENSIONS.iter().chain(crate::raw::EXTENSIONS) {
                filter.add_suffix(ext);
            }
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            dialog.set_filters(Some(&filters));
            dialog.set_default_filter(Some(&filter));
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(v) = weak.upgrade() else { return };
            let res = if want_folder {
                dialog.select_folder_future(Some(&v.window)).await
            } else {
                dialog.open_future(Some(&v.window)).await
            };
            if let Some(path) = res.ok().and_then(|f| f.path()) {
                open(vec![path]);
            }
        });
    }

    // --- showing -------------------------------------------------------------------------

    pub fn current(&self) -> Option<PathBuf> {
        self.files.borrow().get(self.index.get()).cloned()
    }

    /// Whether the viewer page is up.
    pub fn showing(&self) -> bool {
        self.nav.visible_page().as_ref() == Some(&self.page)
    }

    /// Whether the picture itself is on screen (not still being read).
    #[cfg(test)]
    pub fn picture_is_up(&self) -> bool {
        self.canvas.image_size().is_some()
    }

    /// `f` is told the picture on screen each time it changes (None: the viewer was left).
    pub fn connect_current(&self, f: impl Fn(Option<&Path>) + 'static) {
        self.on_current.borrow_mut().push(Box::new(f));
    }

    fn tell_current(&self, path: Option<&Path>) {
        for f in self.on_current.borrow().iter() {
            f(path);
        }
    }

    /// "3 of 9"
    fn count(&self) -> String {
        t!("viewer.of", index = self.index.get() + 1, count = self.files.borrow().len())
    }

    fn show_count(&self, edited: bool) {
        let count = self.count();
        self.title.set_subtitle(&if edited { t!("viewer.edited", count = count) } else { count });
    }

    fn announce(&self, text: &str) {
        ui::announce(&self.window, text);
    }

    fn show_error_page(self: &Rc<Self>, title: &str, detail: &str) {
        self.shown.set(self.shown.get() + 1);
        self.title.set_title("Snaps");
        self.title.set_subtitle("");
        self.page.set_title(&t!("viewer.picture"));
        self.explain_error(title, detail);
        self.set_info(None);
    }

    /// The error page, saying what is wrong: on screen, and read out, as the name of what gets the
    /// focus there, else by itself.
    fn explain_error(self: &Rc<Self>, title: &str, detail: &str) {
        let text = t!("sentence.then", text = title, more = detail);
        self.error_page.set_title(title);
        self.error_page.set_description(Some(&glib::markup_escape_text(detail)));
        // (The page is a scrolled window inside, which is what takes the focus.)
        if let Some(inner) = self.error_page.first_child() {
            inner.update_property(&[gtk::accessible::Property::Label(&text)]);
        }
        self.end_animation();
        self.update_animation_button();
        let has_focus = self.is_focus_in_stack();
        let had_focus = has_focus && self.stack.visible_child_name().as_deref() == Some("error");
        self.stack.set_visible_child_name("error");
        self.set_picture_actions(false);
        if !had_focus && (has_focus || self.wants_focus.get() || !self.is_focus_on_screen()) {
            // It gets the focus, now or once the page is up: a screen reader says its name then.
            self.wants_focus.set(!self.error_page.child_focus(gtk::DirectionType::TabForward));
        } else {
            self.announce(&text);
        }
    }

    fn show_current(self: &Rc<Self>) {
        self.controls.close_picture_menu();
        self.settle_turns();
        self.end_animation();
        self.shown.set(self.shown.get() + 1);
        self.shown_at.set(Some(Instant::now()));
        self.tell_current(self.current().as_deref());
        self.schedule_slide();
        let Some(path) = self.current() else {
            self.title.set_title("Snaps");
            self.title.set_subtitle("");
            self.page.set_title(&t!("viewer.picture"));
            self.stack.set_visible_child_name("empty");
            self.set_picture_actions(false);
            self.set_info(None);
            return;
        };
        let name = name_of(&path);
        let count = self.count();
        self.title.set_title(&name);
        self.title.set_subtitle(&count);
        self.page.set_title(&name);
        self.canvas.update_property(&[
            gtk::accessible::Property::Label(&name),
            gtk::accessible::Property::Description(""),
        ]);
        self.announce(&t!("cell.and", text = name, more = count));
        self.begin_turns(&path);
        self.canvas.set_turns(0);
        self.canvas.set_zoom(None);

        self.forget_if_turned(&path);
        if self.cache.borrow().contains_key(&path) {
            self.display(&path);
        } else {
            // A spinner only if the picture takes a moment; a quick one just appears.
            let (weak, shown, p) = (Rc::downgrade(self), self.shown.get(), path.clone());
            glib::timeout_add_local_once(Duration::from_millis(150), move || {
                let still_loading =
                    |v: &Rc<Viewer>| v.shown.get() == shown && !v.cache.borrow().contains_key(&p);
                if let Some(v) = weak.upgrade().filter(still_loading) {
                    // The picture hides: keep the focus in the page (else GTK drops it anywhere,
                    // and the page's keys stop working), and give it back to the picture later.
                    let had_focus = v.focus_in_page();
                    if v.is_focus_in_stack() {
                        v.wants_focus.set(true);
                    }
                    v.stack.set_visible_child_name("loading");
                    v.set_picture_actions(false);
                    if had_focus && !v.focus_in_page() {
                        v.page.child_focus(gtk::DirectionType::TabForward);
                    }
                }
            });
        }
        self.tidy_cache();
        self.load_next();
    }

    /// Zoom and turn only make sense with a picture on screen.
    fn set_picture_actions(self: &Rc<Self>, on: bool) {
        for name in ["zoom-in", "zoom-out", "zoom-fit", "zoom-original", "zoom-toggle"] {
            ui::enable(&self.actions, name, on);
        }
        self.update_chrome(on);
    }

    /// Only what can be done shows: stepping and the slideshow with more than one picture,
    /// zoom and rotating with one shown, the rest with one open.
    fn update_chrome(self: &Rc<Self>, shown: bool) {
        // A picture that takes a moment: what was there stays meanwhile (no flicker).
        if self.stack.visible_child_name().as_deref() == Some("loading") {
            return;
        }
        let file = self.current().is_some();
        let many = self.files.borrow().len() > 1;
        let h = &self.header;
        h.zoom.set_visible(shown);
        h.fullscreen.set_visible(file);
        h.info.set_visible(file);
        if !file {
            self.split.set_show_sidebar(false);
        }
        let misnamed = self.current().is_some_and(|p| organise::any_misnamed(&[p]));
        let still = self.shown_picture().is_some_and(|l| l.frames.len() == 1);
        let state = build::MenuState { file, shown, many, misnamed, edit: shown && still };
        if self.menu_state.replace(state) != state {
            h.menu.set_menu_model(Some(&build::menu(state)));
        }
        self.update_bar(shown, many, file);
    }

    // --- moving --------------------------------------------------------------------------

    fn go_to(self: &Rc<Self>, index: usize) {
        let n = self.files.borrow().len();
        if n == 0 {
            return;
        }
        if index >= n || index == self.index.get() {
            self.window.error_bell();
            self.announce(&if index >= n { t!("viewer.last") } else { t!("viewer.already_there") });
            return;
        }
        self.last_step.set(if index < self.index.get() { -1 } else { 1 });
        self.index.set(index);
        self.show_current();
    }

    fn step(self: &Rc<Self>, delta: isize) {
        let i = self.index.get();
        match i.checked_add_signed(delta) {
            Some(j) if j < self.files.borrow().len() => self.go_to(j),
            _ => {
                self.window.error_bell();
                self.announce(&if delta < 0 { t!("viewer.first") } else { t!("viewer.last") });
            }
        }
    }

    fn add_picture_actions(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let pic = self
            .organiser
            .actions(move || weak.upgrade().map_or_else(|| Ok(vec![]), |v| v.turned_targets()), || None);
        self.override_turn_actions(&pic);
        // The turns on screen are the file's before it is edited.
        pic.add_action(&ui::action_once("edit", self, |v| {
            let Some(path) = v.current() else { return };
            v.stop_slideshow();
            v.flush_turns();
            v.organiser.edit(vec![path]);
        }));
        self.page.insert_action_group("pic", Some(&pic));
        self.page.add_controller(keys::page_keys("pic."));
        let weak = Rc::downgrade(self);
        self.organiser.connect_changed(move |change| {
            let Some(v) = weak.upgrade() else { return };
            match change {
                Change::Marks | Change::Library => v.refresh_info(),
                Change::Files { moved, removed } => v.files_changed(moved, removed),
                Change::Deleted(removed) => v.files_changed(&[], removed),
                Change::Undone { moved, .. } => {
                    v.files_changed(moved, &[]);
                    v.refresh_info();
                }
                Change::Outside => {}
                Change::Edited(path) => v.edited(path),
                Change::Turned { done, after, failed, by, viewer } => {
                    v.files_turned(done, after, failed, *by, *viewer)
                }
            }
        });
    }

    /// The picture an action is for. Err: what to say instead of doing it, when a slideshow has
    /// just gone on to another one than the user saw.
    fn target_paths(&self) -> Result<Vec<PathBuf>, String> {
        let Some(path) = self.current() else { return Ok(vec![]) };
        if self.went_on_at.take().is_some_and(|t| t.elapsed() < SEEN_AFTER) {
            return Err(t!("slideshow.just_went_on", name = name_of(&path)));
        }
        Ok(vec![path])
    }

    /// The same, with the turns on screen on their way to the file: what is deleted, sent or copied is
    /// the picture as it shows.
    fn turned_targets(self: &Rc<Self>) -> Result<Vec<PathBuf>, String> {
        self.flush_turns();
        self.target_paths()
    }

    /// The picture as read before is out of date, also one being read now.
    fn forget(&self, path: &Path) {
        self.cache.borrow_mut().remove(path);
        self.loading.borrow_mut().remove(path);
    }

    /// The picture on screen, if it is read.
    fn shown_picture(&self) -> Option<Rc<Loaded>> {
        self.ready(&self.current()?)
    }

    /// A picture's quick edits changed: read again with them.
    fn edited(self: &Rc<Self>, path: &Path) {
        self.forget(path);
        if self.current().as_deref() == Some(path) && self.page.parent().is_some() {
            self.show_current();
        }
    }

    /// Snaps moved, renamed or trashed files: the list follows.
    fn files_changed(self: &Rc<Self>, moved: &[(PathBuf, PathBuf)], removed: &[PathBuf]) {
        let current = self.current();
        // (Of many, each is looked up, not looked for.)
        let moved: HashMap<&PathBuf, &PathBuf> = moved.iter().map(|(from, to)| (from, to)).collect();
        let removed: HashSet<&PathBuf> = removed.iter().collect();
        let mut files = self.files.borrow_mut();
        for f in files.iter_mut() {
            if let Some(to) = moved.get(f) {
                *f = to.to_path_buf();
            }
        }
        let before = files.len();
        files.retain(|f| !removed.contains(f));
        let gone_current = current.as_ref().is_some_and(|c| removed.contains(c));
        // Keep the place: the picture after a trashed one takes its index.
        let current_now = current.as_ref().map(|c| moved.get(c).copied().unwrap_or(c));
        let index = files
            .iter()
            .position(|f| Some(f) == current_now)
            .unwrap_or(self.index.get().min(files.len().saturating_sub(1)));
        let changed = before != files.len() || !moved.is_empty();
        drop(files);
        if !changed {
            return;
        }
        self.index.set(index);
        self.cache.borrow_mut().retain(|k, _| !removed.contains(k) && !moved.contains_key(k));
        if gone_current || current.as_ref().is_some_and(|c| moved.contains_key(c)) {
            if self.showing() && self.files.borrow().is_empty() {
                self.nav.pop();
            } else if self.page.parent().is_some() {
                // (Under the edit page too.)
                self.show_current();
            }
        } else {
            // Only "3 of 9" changes.
            self.show_count(self.shown_picture().is_some_and(|l| l.edited));
        }
    }
}
