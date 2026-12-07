//! The viewer page: one picture at a time, stepping through a folder or the grid's list.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::canvas::Canvas;
use crate::info::Info;
use crate::organise::{self, Change, Organiser};
use crate::{decode, folder, info, library, zoom};
use rusqlite::Connection;

/// Keys for each action. Arrow keys are handled apart: they pan a zoomed picture.
/// `viewer.*` work while the viewer page has the focus; `win.*` everywhere.
pub const ACCELS: &[(&str, &[&str])] = &[
    ("win.open", &["<Ctrl>o"]),
    ("win.open-folder", &["<Ctrl><Shift>o"]),
    ("viewer.next", &["space", "Page_Down"]),
    ("viewer.previous", &["BackSpace", "Page_Up"]),
    ("viewer.first", &["Home"]),
    ("viewer.last", &["End"]),
    ("viewer.zoom-in", &["plus", "equal", "KP_Add", "<Ctrl>plus", "<Ctrl>equal"]),
    ("viewer.zoom-out", &["minus", "KP_Subtract", "<Ctrl>minus"]),
    ("viewer.zoom-fit", &["0", "KP_0"]),
    ("viewer.zoom-original", &["1", "KP_1"]),
    ("viewer.rotate-right", &["r"]),
    ("viewer.rotate-left", &["<Shift>r"]),
    ("viewer.fullscreen", &["F11", "f"]),
    ("viewer.info", &["i", "<Alt>Return"]),
    ("win.shortcuts", &["question", "<Ctrl>question"]),
    ("win.slideshow", &["F5"]),
    ("win.close", &["<Ctrl>w", "q"]),
];

/// The window's keys go to the application; GTK reaches only window actions that way.
pub fn set_accels(app: &adw::Application) {
    for (action, keys) in ACCELS.iter().filter(|(a, _)| a.starts_with("win.")) {
        app.set_accels_for_action(action, keys);
    }
}

/// The viewer's keys, on the viewer page: they work while the focus is in it.
fn page_shortcuts() -> gtk::ShortcutController {
    let c = gtk::ShortcutController::new();
    for (action, keys) in ACCELS.iter().filter(|(a, _)| a.starts_with("viewer.")) {
        for key in *keys {
            if let Some(trigger) = gtk::ShortcutTrigger::parse_string(key) {
                c.add_shortcut(gtk::Shortcut::new(Some(trigger), Some(gtk::NamedAction::new(action))));
            }
        }
    }
    c
}

/// "Slideshow" and its interval, for a page's menu (`win.slideshow`, `win.slideshow-interval`).
pub fn slideshow_menu() -> gio::Menu {
    let section = gio::Menu::new();
    section.append(Some("Slideshow"), Some("win.slideshow"));
    let every = gio::Menu::new();
    for &secs in crate::settings::INTERVALS {
        let item = gio::MenuItem::new(Some(&format!("{secs} seconds")), None);
        item.set_action_and_target_value(Some("win.slideshow-interval"), Some(&secs.to_variant()));
        every.append_item(&item);
    }
    section.append_submenu(Some("Slideshow Interval"), &every);
    section
}

/// Told the picture on screen.
type CurrentFn = Box<dyn Fn(Option<&Path>)>;

struct Loaded {
    frames: Vec<(gdk::Texture, u32)>,
    info: Info,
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
    loading: RefCell<HashSet<PathBuf>>,
    /// Bumped whenever another picture is shown; a running animation stops when it changes.
    shown: Cell<u64>,
    pending_scroll: Cell<(Option<f64>, Option<f64>)>,
    pointer: Cell<Option<(f64, f64)>>,
    wheel: Cell<f64>,
    /// The running slideshow: seconds per picture, and its timer (None while paused).
    slideshow: Cell<Option<u32>>,
    slideshow_timer: RefCell<Option<glib::SourceId>>,
    /// Told the picture on screen whenever it changes (None: none).
    on_current: RefCell<Vec<CurrentFn>>,
}

fn icon_button(icon: &str, label: &str, action: &str) -> gtk::Button {
    let b = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(label)
        .action_name(action)
        .focus_on_click(false)
        .build();
    b.update_property(&[gtk::accessible::Property::Label(label)]);
    b
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

impl Viewer {
    pub fn new(
        window: &adw::ApplicationWindow,
        nav: &adw::NavigationView,
        conn: Rc<Connection>,
        organiser: Rc<Organiser>,
    ) -> Rc<Self> {
        let title = adw::WindowTitle::new("Snaps", "");
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        header.pack_start(&icon_button("document-open-symbolic", "Open picture", "win.open"));
        header.pack_start(&icon_button("snaps-folder-open-symbolic", "Open folder", "win.open-folder"));
        let steps = gtk::Box::builder().css_classes(["linked"]).build();
        steps.append(&icon_button("go-previous-symbolic", "Previous picture", "viewer.previous"));
        steps.append(&icon_button("go-next-symbolic", "Next picture", "viewer.next"));
        header.pack_start(&steps);

        let info_toggle = gtk::ToggleButton::builder()
            .icon_name("snaps-info-symbolic")
            .tooltip_text("Information")
            .focus_on_click(false)
            .build();
        info_toggle.update_property(&[gtk::accessible::Property::Label("Information")]);
        let menu = organise::picture_menu(false);
        menu.append_section(None, &slideshow_menu());
        let other = gio::Menu::new();
        other.append(Some("Keyboard Shortcuts"), Some("win.shortcuts"));
        menu.append_section(None, &other);
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text("Picture Menu")
            .menu_model(&menu)
            .primary(true)
            .build();
        menu_button.update_property(&[gtk::accessible::Property::Label("Picture menu")]);
        header.pack_end(&menu_button);
        header.pack_end(&info_toggle);
        header.pack_end(&icon_button("view-fullscreen-symbolic", "Full screen", "viewer.fullscreen"));
        let zoom_box = gtk::Box::builder().css_classes(["linked"]).build();
        let zoom_button = gtk::Button::builder()
            .label("100%")
            .action_name("viewer.zoom-toggle")
            .focus_on_click(false)
            .width_request(64)
            .build();
        zoom_box.append(&icon_button("zoom-out-symbolic", "Zoom out", "viewer.zoom-out"));
        zoom_box.append(&zoom_button);
        zoom_box.append(&icon_button("zoom-in-symbolic", "Zoom in", "viewer.zoom-in"));
        header.pack_end(&zoom_box);

        let canvas = Canvas::default();
        canvas.set_focusable(true);
        let scroller = gtk::ScrolledWindow::builder().child(&canvas).hexpand(true).vexpand(true).build();

        let empty = adw::StatusPage::builder()
            .icon_name("snaps-picture-symbolic")
            .title("No picture open")
            .description("Open a picture or a folder, or drop one here.")
            .build();
        let open_button = gtk::Button::builder()
            .label("Open Picture…")
            .action_name("win.open")
            .halign(gtk::Align::Center)
            .css_classes(["pill", "suggested-action"])
            .build();
        empty.set_child(Some(&open_button));
        let error_page = adw::StatusPage::builder()
            .icon_name("snaps-picture-missing-symbolic")
            .title("Can't show this picture")
            .build();
        let spinner = adw::Spinner::builder().width_request(48).height_request(48).build();
        spinner.upcast_ref::<gtk::Widget>().update_property(&[gtk::accessible::Property::Label("Loading")]);

        let stack = gtk::Stack::new();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&scroller, Some("picture"));
        stack.add_named(&error_page, Some("error"));
        stack.add_named(&spinner, Some("loading"));

        let info_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        let info_scroller =
            gtk::ScrolledWindow::builder().child(&info_box).hscrollbar_policy(gtk::PolicyType::Never).build();
        let split = adw::OverlaySplitView::builder()
            .content(&stack)
            .sidebar(&info_scroller)
            .sidebar_position(gtk::PackType::End)
            .show_sidebar(false)
            .min_sidebar_width(280.0)
            .build();
        info_toggle.bind_property("active", &split, "show-sidebar").bidirectional().sync_create().build();

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&split));

        let page = adw::NavigationPage::builder().title("Picture").tag("viewer").child(&toolbar).build();
        let actions = gio::SimpleActionGroup::new();
        page.insert_action_group("viewer", Some(&actions));
        page.add_controller(page_shortcuts());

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
            shown: Cell::new(0),
            pending_scroll: Cell::new((None, None)),
            pointer: Cell::new(None),
            wheel: Cell::new(0.0),
            slideshow: Cell::new(None),
            slideshow_timer: RefCell::default(),
            on_current: RefCell::default(),
        });
        viewer.add_actions();
        viewer.add_picture_actions();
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

    /// Brings the viewer page up, unless it is already showing.
    fn show_page(self: &Rc<Self>) {
        if self.nav.visible_page().as_ref() != Some(&self.page) {
            self.nav.push(&self.page);
        }
        // The viewer's keys work while the focus is in it: bring it here once the page is up.
        self.wants_focus.set(true);
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(v) = weak.upgrade() {
                v.focus_page();
            }
        });
    }

    fn focus_in_page(&self) -> bool {
        gtk::prelude::GtkWindowExt::focus(&self.window).is_some_and(|f| f.is_ancestor(&self.page))
    }

    /// The picture takes the focus; without one, the first control of the page does.
    fn focus_page(&self) {
        if self.stack.visible_child_name().as_deref() == Some("picture") && self.canvas.grab_focus() {
            return;
        }
        if !self.focus_in_page() {
            self.page.child_focus(gtk::DirectionType::TabForward);
        }
    }

    /// The page was left: stop animations, leave full screen and let go of the pictures.
    pub fn leave(&self) {
        self.stop_slideshow();
        self.tell_current(None);
        self.wants_focus.set(false);
        self.shown.set(self.shown.get() + 1);
        if self.window.is_fullscreen() {
            self.window.unfullscreen();
        }
        self.cache.borrow_mut().clear();
        self.canvas.set_texture(None);
    }

    /// Shows `files[index]`, stepping through `files` in that order (from the grid).
    pub fn open_list(self: &Rc<Self>, files: Vec<PathBuf>, index: usize) {
        self.cache.borrow_mut().clear();
        *self.files.borrow_mut() = files;
        self.index.set(index);
        self.show_page();
        self.show_current();
    }

    // --- opening -------------------------------------------------------------------------

    pub fn open(self: &Rc<Self>, paths: &[PathBuf]) {
        self.show_page();
        match folder::open(paths) {
            Ok(o) => {
                self.cache.borrow_mut().clear();
                *self.files.borrow_mut() = o.files;
                self.index.set(o.index);
                if self.files.borrow().is_empty() && !paths.is_empty() {
                    self.show_error_page("No pictures here", &paths[0].display().to_string());
                    return;
                }
                self.show_current();
            }
            Err(e) => {
                let what = paths.first().map(|p| p.display().to_string()).unwrap_or_default();
                self.files.borrow_mut().clear();
                self.show_error_page("Can't open this", &format!("{what}: {e}"));
            }
        }
    }

    pub fn open_dialog(self: &Rc<Self>, want_folder: bool) {
        let dialog = gtk::FileDialog::builder()
            .title(if want_folder { "Open Folder" } else { "Open Picture" })
            .modal(true)
            .build();
        if let Some(dir) = self.current().and_then(|p| p.parent().map(Path::to_path_buf)) {
            dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
        }
        if !want_folder {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Pictures"));
            for ext in folder::EXTENSIONS {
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
                v.open(&[path]);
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

    /// `f` is told the picture on screen each time it changes (None: the viewer was left).
    pub fn connect_current(&self, f: impl Fn(Option<&Path>) + 'static) {
        self.on_current.borrow_mut().push(Box::new(f));
    }

    fn tell_current(&self, path: Option<&Path>) {
        for f in self.on_current.borrow().iter() {
            f(path);
        }
    }

    // --- slideshow -----------------------------------------------------------------------

    pub fn slideshow_running(&self) -> bool {
        self.slideshow.get().is_some()
    }

    /// Starts a slideshow of the pictures open now, from the one shown, `secs` seconds each:
    /// full screen, round and round. Space pauses, Escape (or F5) stops it.
    pub fn start_slideshow(self: &Rc<Self>, secs: u32) {
        if self.files.borrow().is_empty() {
            self.announce("No pictures for a slideshow");
            return;
        }
        self.show_page();
        self.slideshow.set(Some(secs.max(1)));
        self.window.fullscreen();
        self.schedule_slide();
        let n = self.files.borrow().len();
        self.announce(&format!(
            "Slideshow of {n} pictures, every {secs} seconds. Space pauses, Escape stops."
        ));
    }

    pub fn stop_slideshow(&self) {
        if self.slideshow.take().is_none() {
            return;
        }
        if let Some(t) = self.slideshow_timer.take() {
            t.remove();
        }
        if self.window.is_fullscreen() {
            self.window.unfullscreen();
        }
        self.announce("Slideshow stopped");
    }

    fn toggle_pause(self: &Rc<Self>) {
        if let Some(t) = self.slideshow_timer.take() {
            t.remove();
            self.announce("Slideshow paused");
        } else {
            self.schedule_slide();
            self.announce("Slideshow goes on");
        }
    }

    /// The next picture in `secs` (again from now: a step by hand starts the count again).
    fn schedule_slide(self: &Rc<Self>) {
        let Some(secs) = self.slideshow.get() else { return };
        if let Some(t) = self.slideshow_timer.take() {
            t.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_seconds_local_once(secs, move || {
            let Some(v) = weak.upgrade() else { return };
            v.slideshow_timer.take();
            let n = v.files.borrow().len();
            if n == 0 {
                v.stop_slideshow();
                return;
            }
            v.index.set((v.index.get() + 1) % n);
            v.show_current();
        });
        *self.slideshow_timer.borrow_mut() = Some(id);
    }

    fn announce(&self, text: &str) {
        self.window.upcast_ref::<gtk::Widget>().announce(text, gtk::AccessibleAnnouncementPriority::Medium);
    }

    fn show_error_page(&self, title: &str, detail: &str) {
        self.shown.set(self.shown.get() + 1);
        self.title.set_title("Snaps");
        self.title.set_subtitle("");
        self.page.set_title("Picture");
        self.error_page.set_title(title);
        self.error_page.set_description(Some(&glib::markup_escape_text(detail)));
        self.stack.set_visible_child_name("error");
        self.set_picture_actions(false);
        self.set_info(None);
        self.announce(&format!("{title}. {detail}"));
    }

    fn show_current(self: &Rc<Self>) {
        self.shown.set(self.shown.get() + 1);
        self.tell_current(self.current().as_deref());
        self.schedule_slide();
        let Some(path) = self.current() else {
            self.title.set_title("Snaps");
            self.title.set_subtitle("");
            self.page.set_title("Picture");
            self.stack.set_visible_child_name("empty");
            self.set_picture_actions(false);
            self.set_info(None);
            return;
        };
        let name = file_name(&path);
        let count = format!("{} of {}", self.index.get() + 1, self.files.borrow().len());
        self.title.set_title(&name);
        self.title.set_subtitle(&count);
        self.page.set_title(&name);
        self.window.set_title(Some(&format!("{name} – Snaps")));
        self.announce(&format!("{name}, {count}"));
        self.canvas.set_turns(0);
        self.canvas.set_zoom(None);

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
                    v.stack.set_visible_child_name("loading");
                    v.set_picture_actions(false);
                    if had_focus && !v.focus_in_page() {
                        v.wants_focus.set(true);
                        v.page.child_focus(gtk::DirectionType::TabForward);
                    }
                }
            });
            self.load(path);
        }
        self.preload();
    }

    fn display(self: &Rc<Self>, path: &Path) {
        let cache = self.cache.borrow();
        let Some(entry) = cache.get(path) else { return };
        match entry {
            Entry::Ready(l) => {
                let l = l.clone();
                drop(cache);
                self.canvas.set_texture(Some(&l.frames[0].0));
                let name = file_name(path);
                self.canvas.update_property(&[gtk::accessible::Property::Label(&name)]);
                if let Some(dims) = l.info.get("Dimensions") {
                    self.canvas.update_property(&[gtk::accessible::Property::Description(dims)]);
                }
                let had_focus = self.focus_in_page();
                self.stack.set_visible_child_name("picture");
                self.set_picture_actions(true);
                if (had_focus || self.wants_focus.get()) && !self.canvas.has_focus() {
                    // Once the picture is on screen (a widget that isn't shown can't take it).
                    let canvas = self.canvas.clone();
                    let wants = self.wants_focus.clone();
                    glib::idle_add_local_once(move || {
                        if canvas.grab_focus() {
                            wants.set(false);
                        }
                    });
                }
                self.set_info(Some(&l.info));
                self.update_zoom_label();
                if l.frames.len() > 1 {
                    self.animate(self.shown.get(), l, 0);
                }
            }
            Entry::Failed(e, info) => {
                let (e, info) = (e.clone(), info.clone());
                drop(cache);
                self.canvas.set_texture(None);
                self.error_page.set_title("Can't show this picture");
                self.error_page.set_description(Some(&glib::markup_escape_text(&e)));
                self.stack.set_visible_child_name("error");
                self.set_picture_actions(false);
                self.set_info(Some(&info));
            }
        }
    }

    fn animate(self: &Rc<Self>, shown: u64, l: Rc<Loaded>, frame: usize) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(l.frames[frame].1 as u64), move || {
            let Some(v) = weak.upgrade().filter(|v| v.shown.get() == shown) else { return };
            let next = (frame + 1) % l.frames.len();
            v.canvas.set_texture(Some(&l.frames[next].0));
            v.animate(shown, l, next);
        });
    }

    /// Zoom and turn only make sense with a picture on screen.
    fn set_picture_actions(&self, on: bool) {
        for name in
            ["zoom-in", "zoom-out", "zoom-fit", "zoom-original", "zoom-toggle", "rotate-right", "rotate-left"]
        {
            if let Some(a) =
                self.actions.lookup_action(name).and_then(|a| a.downcast::<gio::SimpleAction>().ok())
            {
                a.set_enabled(on);
            }
        }
    }

    fn set_info(&self, info: Option<&Info>) {
        while let Some(c) = self.info_box.first_child() {
            self.info_box.remove(&c);
        }
        if let (Some(path), Some(_)) = (self.current(), info) {
            let marks_group = adw::PreferencesGroup::builder().title("In the Library").build();
            match library::marks(&self.conn, &path).ok().flatten() {
                Some(m) => {
                    let row = |k: &str, v: String| {
                        adw::ActionRow::builder()
                            .title(k)
                            .subtitle(glib::markup_escape_text(&v))
                            .subtitle_selectable(true)
                            .css_classes(["property"])
                            .build()
                    };
                    let rating = match m.rating {
                        0 => "None".to_string(),
                        1 => "1 star".to_string(),
                        r => format!("{r} stars"),
                    };
                    marks_group.add(&row("Rating", rating));
                    marks_group.add(&row("Favourite", if m.favourite { "Yes" } else { "No" }.into()));
                    marks_group
                        .add(&row("Tags", if m.tags.is_empty() { "None".into() } else { m.tags.join(", ") }));
                    marks_group.add(&row(
                        "Albums",
                        if m.albums.is_empty() { "None".into() } else { m.albums.join(", ") },
                    ));
                }
                None => marks_group.set_description(Some(
                    "Not in the library: add its folder to rate it, tag it or put it in an album.",
                )),
            }
            self.info_box.append(&marks_group);
        }
        let group = adw::PreferencesGroup::builder().title("Information").build();
        match info {
            Some(info) => {
                for (k, v) in &info.fields {
                    let row = adw::ActionRow::builder()
                        .title(k)
                        .subtitle(glib::markup_escape_text(v))
                        .subtitle_selectable(true)
                        .css_classes(["property"])
                        .build();
                    group.add(&row);
                }
            }
            None => group.set_description(Some("No picture open.")),
        }
        self.info_box.append(&group);
    }

    // --- loading -------------------------------------------------------------------------

    /// Pictures worth keeping decoded: the one shown and its neighbours.
    fn wanted(&self) -> Vec<PathBuf> {
        let files = self.files.borrow();
        let i = self.index.get();
        [i.checked_sub(1), Some(i), Some(i + 1)]
            .into_iter()
            .flatten()
            .filter_map(|j| files.get(j).cloned())
            .collect()
    }

    fn preload(self: &Rc<Self>) {
        let wanted = self.wanted();
        self.cache.borrow_mut().retain(|k, _| wanted.contains(k));
        for p in wanted {
            if !self.cache.borrow().contains_key(&p) {
                self.load(p);
            }
        }
    }

    fn load(self: &Rc<Self>, path: PathBuf) {
        if !self.loading.borrow_mut().insert(path.clone()) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let p = path.clone();
            let res = gio::spawn_blocking(move || {
                let t = std::time::Instant::now();
                let out = (decode::decode(&p), info::read(&p));
                glib::g_debug!("snaps", "decoded {} in {} ms", p.display(), t.elapsed().as_millis());
                out
            })
            .await;
            let Some(v) = weak.upgrade() else { return };
            v.loading.borrow_mut().remove(&path);
            if !v.wanted().contains(&path) {
                return;
            }
            let entry = match res {
                Ok((Ok(d), mut info)) => {
                    let (w, h) = d.size();
                    info.insert_after("Size", "Dimensions", format!("{w} × {h}"));
                    if let Some(f) = d.format {
                        info.insert_after("Dimensions", "Format", decode::format_name(f));
                    }
                    if d.frames.len() > 1 {
                        info.insert_after("Format", "Frames", d.frames.len().to_string());
                    }
                    let frames = d
                        .frames
                        .into_iter()
                        .map(|f| {
                            let (w, h) = f.image.dimensions();
                            let bytes = glib::Bytes::from_owned(f.image.into_raw());
                            let tex = gdk::MemoryTexture::new(
                                w as i32,
                                h as i32,
                                gdk::MemoryFormat::R8g8b8a8,
                                &bytes,
                                w as usize * 4,
                            );
                            (tex.upcast::<gdk::Texture>(), f.delay_ms)
                        })
                        .collect();
                    Entry::Ready(Rc::new(Loaded { frames, info }))
                }
                Ok((Err(e), info)) => Entry::Failed(e, info),
                Err(_) => Entry::Failed("The decoder stopped unexpectedly.".into(), Info::default()),
            };
            v.cache.borrow_mut().insert(path.clone(), entry);
            if v.current().as_ref() == Some(&path) {
                v.display(&path);
            }
        });
    }

    // --- moving --------------------------------------------------------------------------

    fn go_to(self: &Rc<Self>, index: usize) {
        let n = self.files.borrow().len();
        if n == 0 {
            return;
        }
        if index >= n || index == self.index.get() {
            self.window.error_bell();
            self.announce(if index >= n { "Last picture" } else { "Already there" });
            return;
        }
        self.index.set(index);
        self.show_current();
    }

    fn step(self: &Rc<Self>, delta: isize) {
        let i = self.index.get();
        match i.checked_add_signed(delta) {
            Some(j) if j < self.files.borrow().len() => self.go_to(j),
            _ => {
                self.window.error_bell();
                self.announce(if delta < 0 { "First picture" } else { "Last picture" });
            }
        }
    }

    // --- zoom ----------------------------------------------------------------------------

    fn fit_scale(&self) -> f64 {
        let Some((w, h)) = self.canvas.image_size() else { return 1.0 };
        zoom::fit_scale(w, h, self.scroller.width() as f64, self.scroller.height() as f64)
    }

    fn scale(&self) -> f64 {
        self.canvas.zoom().unwrap_or_else(|| self.fit_scale())
    }

    fn zoomed(&self) -> bool {
        self.canvas.zoom().is_some()
    }

    /// Zooms to `to` (None: fit), keeping the point at `anchor` (view coordinates; default the
    /// centre) where it is.
    fn zoom_to(&self, to: Option<f64>, anchor: Option<(f64, f64)>) {
        let Some((iw, ih)) = self.canvas.image_size() else { return };
        let (vw, vh) = (self.scroller.width() as f64, self.scroller.height() as f64);
        let fit = self.fit_scale();
        // Zooming out past the fit goes back to fit.
        let to = to.map(zoom::clamp).filter(|&s| s > fit + 1e-6 || (s - 1.0).abs() < 1e-6 && fit >= 1.0);
        let (old, new) = (self.scale(), to.unwrap_or(fit));
        let (ax, ay) = anchor.unwrap_or((vw / 2.0, vh / 2.0));
        let (h, v) = (self.scroller.hadjustment(), self.scroller.vadjustment());
        let (cw, ch) = (self.canvas.width() as f64, self.canvas.height() as f64);
        let x = zoom::scroll_for(ax, h.value(), cw.max(vw), iw, old, new, vw);
        let y = zoom::scroll_for(ay, v.value(), ch.max(vh), ih, old, new, vh);
        self.canvas.set_zoom(to);
        if to.is_some() {
            self.pending_scroll.set((Some(x), Some(y)));
            h.set_value(x);
            v.set_value(y);
        }
        self.update_zoom_label();
    }

    fn update_zoom_label(&self) {
        let pct = zoom::percent(self.scale());
        self.zoom_button.set_label(&pct);
        let what = if self.zoomed() {
            format!("Zoom {pct}. Press to fit the window")
        } else {
            format!("Zoom {pct}, fitted to the window. Press for 100%")
        };
        self.zoom_button.set_tooltip_text(Some(&what));
        self.zoom_button.update_property(&[gtk::accessible::Property::Label(&what)]);
    }

    fn pan(&self, dx: f64, dy: f64) {
        let (h, v) = (self.scroller.hadjustment(), self.scroller.vadjustment());
        h.set_value(h.value() + dx * h.page_size() * 0.1);
        v.set_value(v.value() + dy * v.page_size() * 0.1);
    }

    // --- wiring --------------------------------------------------------------------------

    fn add_actions(self: &Rc<Self>) {
        type Handler = fn(&Rc<Viewer>);
        let actions: &[(&str, Handler)] = &[
            ("next", |v| v.step(1)),
            ("previous", |v| v.step(-1)),
            ("first", |v| v.go_to(0)),
            ("last", |v| {
                let n = v.files.borrow().len();
                v.go_to(n.saturating_sub(1))
            }),
            ("zoom-in", |v| v.zoom_to(Some(zoom::step_in(v.scale())), v.pointer.get())),
            ("zoom-out", |v| v.zoom_to(Some(zoom::step_out(v.scale())), v.pointer.get())),
            ("zoom-fit", |v| v.zoom_to(None, None)),
            ("zoom-original", |v| v.zoom_to(Some(1.0), v.pointer.get())),
            ("zoom-toggle", |v| {
                let to = if v.zoomed() { None } else { Some(1.0) };
                v.zoom_to(to, None)
            }),
            ("rotate-right", |v| v.turn(1)),
            ("rotate-left", |v| v.turn(3)),
            ("fullscreen", |v| v.window.set_fullscreened(!v.window.is_fullscreen())),
            ("info", |v| v.split.set_show_sidebar(!v.split.shows_sidebar())),
        ];
        for (name, handler) in actions {
            let action = gio::SimpleAction::new(name, None);
            let (weak, handler) = (Rc::downgrade(self), *handler);
            action.connect_activate(move |_, _| {
                if let Some(v) = weak.upgrade() {
                    handler(&v);
                }
            });
            self.actions.add_action(&action);
        }
    }

    fn add_picture_actions(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let pic = self
            .organiser
            .actions(move || weak.upgrade().and_then(|v| v.current()).into_iter().collect(), || None);
        self.page.insert_action_group("pic", Some(&pic));
        self.page.add_controller(organise::shortcuts(organise::KEYS.iter().copied()));
        let weak = Rc::downgrade(self);
        self.organiser.connect_changed(move |change| {
            let Some(v) = weak.upgrade() else { return };
            match change {
                Change::Marks => v.refresh_info(),
                Change::Files { moved, removed } => v.files_changed(moved, removed),
                Change::Roots(_) => {}
            }
        });
    }

    /// The info panel again (marks may have changed).
    fn refresh_info(&self) {
        let Some(path) = self.current() else { return };
        let info = match self.cache.borrow().get(&path) {
            Some(Entry::Ready(l)) => l.info.clone(),
            Some(Entry::Failed(_, info)) => info.clone(),
            None => return,
        };
        self.set_info(Some(&info));
    }

    /// Snaps moved, renamed or trashed files: the list follows.
    fn files_changed(self: &Rc<Self>, moved: &[(PathBuf, PathBuf)], removed: &[PathBuf]) {
        let current = self.current();
        let mut files = self.files.borrow_mut();
        for (from, to) in moved {
            for f in files.iter_mut().filter(|f| *f == from) {
                *f = to.clone();
            }
        }
        let before = files.len();
        files.retain(|f| !removed.contains(f));
        let gone_current = current.as_ref().is_some_and(|c| removed.contains(c));
        // Keep the place: the picture after a trashed one takes its index.
        let index = files
            .iter()
            .position(|f| {
                current.as_ref().is_some_and(|c| c == f || moved.iter().any(|(a, b)| a == c && b == f))
            })
            .unwrap_or(self.index.get().min(files.len().saturating_sub(1)));
        let changed = before != files.len() || !moved.is_empty();
        drop(files);
        if !changed {
            return;
        }
        self.index.set(index);
        self.cache.borrow_mut().retain(|k, _| !removed.contains(k) && !moved.iter().any(|(a, _)| a == k));
        if gone_current || moved.iter().any(|(a, _)| Some(a) == current.as_ref()) {
            if self.files.borrow().is_empty() {
                self.nav.pop();
            } else if self.nav.visible_page().as_ref() == Some(&self.page) {
                self.show_current();
            }
        } else {
            // Only "3 of 9" changes.
            let n = self.files.borrow().len();
            self.title.set_subtitle(&format!("{} of {n}", self.index.get() + 1));
        }
    }

    fn turn(&self, by: u32) {
        if self.canvas.image_size().is_none() {
            return;
        }
        self.canvas.set_turns(self.canvas.turns() + by);
        self.canvas.set_zoom(None);
        self.update_zoom_label();
        self.announce(&format!("Turned {} degrees", self.canvas.turns() * 90));
    }

    pub fn show_shortcuts(&self) {
        let dialog = adw::ShortcutsDialog::new();
        let sections: &[(&str, &[(&str, &str)])] = &[
            (
                "Moving",
                &[
                    ("Next picture", "Right space Page_Down"),
                    ("Previous picture", "Left BackSpace Page_Up"),
                    ("First picture", "Home"),
                    ("Last picture", "End"),
                ],
            ),
            (
                "Zoom",
                &[
                    ("Zoom in", "plus"),
                    ("Zoom out", "minus"),
                    ("Fit to window", "0"),
                    ("Show at 100%", "1"),
                    ("Move a zoomed picture", "Left Right Up Down"),
                ],
            ),
            (
                "Library",
                &[
                    ("Open the picture", "Return"),
                    ("Back to the library", "Escape <Alt>Left"),
                    ("Choose more pictures", "<Ctrl>space <Shift>Right"),
                    ("Choose all", "<Ctrl>a"),
                ],
            ),
            (
                "Organising",
                &[
                    ("Rate 1 to 5 stars", "<Ctrl>1 <Ctrl>5"),
                    ("No rating", "<Ctrl>0"),
                    ("Favourite", "<Ctrl>d"),
                    ("Tags", "<Ctrl>t"),
                    ("Add to album", "<Ctrl>l"),
                    ("Rename", "F2"),
                    ("Copy to folder", "<Ctrl><Shift>c"),
                    ("Move to folder", "<Ctrl><Shift>m"),
                    ("Move to trash", "Delete"),
                    ("Picture menu", "F10"),
                ],
            ),
            (
                "Window",
                &[
                    ("Open picture", "<Ctrl>o"),
                    ("Open folder", "<Ctrl><Shift>o"),
                    ("Turn right", "r"),
                    ("Turn left", "<Shift>r"),
                    ("Full screen", "f"),
                    ("Information", "i"),
                    ("Slideshow (again: stop)", "F5"),
                    ("Pause the slideshow", "space"),
                    ("Keyboard shortcuts", "question"),
                    ("Close", "q"),
                ],
            ),
        ];
        for (title, items) in sections {
            let section = adw::ShortcutsSection::new(Some(title));
            for (what, keys) in *items {
                section.add(adw::ShortcutsItem::new(what, keys));
            }
            dialog.add(section);
        }
        dialog.present(Some(&self.window));
    }

    fn connect_input(self: &Rc<Self>) {
        // Arrow keys: step through pictures, or pan one that is zoomed in. Escape leaves full
        // screen, then closes the info panel.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(v) = weak.upgrade() else { return glib::Propagation::Proceed };
            let in_sidebar = gtk::prelude::GtkWindowExt::focus(&v.window)
                .is_some_and(|f| v.split.sidebar().is_some_and(|s| f.is_ancestor(&s) || f == s));
            let mods = gdk::ModifierType::SHIFT_MASK
                | gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SUPER_MASK
                | gdk::ModifierType::META_MASK;
            let plain = !state.intersects(mods);
            if v.slideshow_running() && plain && !in_sidebar {
                if key == gdk::Key::Escape {
                    v.stop_slideshow();
                    return glib::Propagation::Stop;
                }
                if key == gdk::Key::space {
                    v.toggle_pause();
                    return glib::Propagation::Stop;
                }
            }
            if key == gdk::Key::Escape {
                if v.window.is_fullscreen() {
                    v.window.unfullscreen();
                    return glib::Propagation::Stop;
                }
                if v.split.shows_sidebar() {
                    v.split.set_show_sidebar(false);
                    v.canvas.grab_focus();
                    return glib::Propagation::Stop;
                }
                v.nav.pop();
                return glib::Propagation::Stop;
            }
            if in_sidebar || !plain || v.stack.visible_child_name().as_deref() != Some("picture") {
                if !in_sidebar
                    && plain
                    && matches!(key, gdk::Key::Left | gdk::Key::Right)
                    && !v.files.borrow().is_empty()
                {
                    v.step(if key == gdk::Key::Left { -1 } else { 1 });
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }
            let (dx, dy) = match key {
                gdk::Key::Left | gdk::Key::KP_Left => (-1.0, 0.0),
                gdk::Key::Right | gdk::Key::KP_Right => (1.0, 0.0),
                gdk::Key::Up | gdk::Key::KP_Up => (0.0, -1.0),
                gdk::Key::Down | gdk::Key::KP_Down => (0.0, 1.0),
                _ => return glib::Propagation::Proceed,
            };
            if v.zoomed() {
                v.pan(dx, dy);
            } else if dx != 0.0 {
                v.step(dx as isize);
            } else {
                return glib::Propagation::Proceed;
            }
            glib::Propagation::Stop
        });
        self.page.add_controller(keys);

        // Remember the pointer, so keys zoom around it.
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            if let Some(v) = weak.upgrade() {
                v.pointer.set(Some((x, y)));
            }
        });
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            if let Some(v) = weak.upgrade() {
                v.pointer.set(None);
            }
        });
        self.scroller.add_controller(motion);

        // Ctrl + wheel zooms around the pointer; the wheel alone steps through pictures while
        // the picture fits, and scrolls it while zoomed in.
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        wheel.connect_scroll(move |c, _, dy| {
            let Some(v) = weak.upgrade() else { return glib::Propagation::Proceed };
            if c.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                let to = v.scale() * 1.15f64.powf(-dy);
                v.zoom_to(Some(to), v.pointer.get());
                return glib::Propagation::Stop;
            }
            if v.zoomed() {
                return glib::Propagation::Proceed;
            }
            let acc = v.wheel.get() + dy;
            if acc.abs() >= 1.0 {
                v.wheel.set(0.0);
                v.step(if acc > 0.0 { 1 } else { -1 });
            } else {
                v.wheel.set(acc);
            }
            glib::Propagation::Stop
        });
        self.scroller.add_controller(wheel);

        // Pinch to zoom.
        let pinch = gtk::GestureZoom::new();
        let base = Rc::new(Cell::new(1.0));
        let (weak, b) = (Rc::downgrade(self), base.clone());
        pinch.connect_begin(move |_, _| {
            if let Some(v) = weak.upgrade() {
                b.set(v.scale());
            }
        });
        let weak = Rc::downgrade(self);
        pinch.connect_scale_changed(move |g, s| {
            if let Some(v) = weak.upgrade() {
                v.zoom_to(Some(base.get() * s), g.bounding_box_center());
            }
        });
        self.scroller.add_controller(pinch);

        // Drag a zoomed picture around.
        let drag = gtk::GestureDrag::new();
        let start = Rc::new(Cell::new((0.0, 0.0)));
        let (weak, s) = (Rc::downgrade(self), start.clone());
        drag.connect_drag_begin(move |_, _, _| {
            if let Some(v) = weak.upgrade() {
                s.set((v.scroller.hadjustment().value(), v.scroller.vadjustment().value()));
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |_, dx, dy| {
            if let Some(v) = weak.upgrade().filter(|v| v.zoomed()) {
                let (x, y) = start.get();
                v.scroller.hadjustment().set_value(x - dx);
                v.scroller.vadjustment().set_value(y - dy);
                v.scroller.set_cursor_from_name(Some("grabbing"));
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            if let Some(v) = weak.upgrade() {
                v.scroller.set_cursor(None::<&gdk::Cursor>);
            }
        });
        self.scroller.add_controller(drag);

        // Double click: 100% there, or back to fit.
        let click = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |_, n, x, y| {
            if let Some(v) = weak.upgrade().filter(|_| n == 2) {
                let to = if v.zoomed() { None } else { Some(1.0) };
                v.zoom_to(to, Some((x, y)));
            }
        });
        self.scroller.add_controller(click);

        // Scroll positions set before the canvas has grown are applied once it has.
        for horizontal in [true, false] {
            let adj = if horizontal { self.scroller.hadjustment() } else { self.scroller.vadjustment() };
            let weak = Rc::downgrade(self);
            adj.connect_changed(move |a| {
                let Some(v) = weak.upgrade() else { return };
                let (mut x, mut y) = v.pending_scroll.get();
                let p = if horizontal { &mut x } else { &mut y };
                if let Some(want) = *p {
                    a.set_value(want);
                    if a.upper() - a.page_size() >= want - 0.5 {
                        *p = None;
                    }
                    v.pending_scroll.set((x, y));
                }
                v.update_zoom_label();
            });
        }

        let weak = Rc::downgrade(self);
        self.window.connect_fullscreened_notify(move |w| {
            if let Some(v) = weak.upgrade() {
                v.toolbar.set_reveal_top_bars(!w.is_fullscreen());
            }
        });
    }
}
