//! The library page: the folders in the library on the left, thumbnails of the chosen one on the
//! right. Choosing a picture opens it in the viewer.

mod actions;
mod build;
mod cells;
mod events;
mod places;
mod thumb_loader;

pub use places::date_text;
use places::{Place, Tab, picture_of, pictures_text, place_of, places};
use thumb_loader::{KEEP_THUMBS, ThumbLoader, ThumbResult};

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use image::RgbaImage;
use rusqlite::Connection;

use crate::library::{self, FolderNode, Picture, View};
use crate::organise::{self, Change, Organiser};
use crate::scanner::{Command, Event, Scanner};
use crate::thumbs;

/// What opens a picture: the list to step through and where in it to start.
type OpenFn = Box<dyn Fn(Vec<PathBuf>, usize)>;

pub struct LibraryView {
    pub page: adw::NavigationPage,
    window: adw::ApplicationWindow,
    conn: Rc<Connection>,
    organiser: Rc<Organiser>,
    scanner: Scanner,
    places: gio::ListStore,
    sidebar_sel: gtk::SingleSelection,
    sidebar_list: gtk::ListView,
    pictures: gio::ListStore,
    grid_sel: gtk::MultiSelection,
    grid: gtk::GridView,
    stack: gtk::Stack,
    content_page: adw::NavigationPage,
    title: adw::WindowTitle,
    busy: adw::Spinner,
    remove_button: gtk::Button,
    remove_action: gio::SimpleAction,
    empty_folder: adw::StatusPage,
    welcome_button: gtk::Button,
    grid_focused: Cell<bool>,
    /// What the grid shows, and its name.
    current: RefCell<(View, String)>,
    sort: Cell<library::Sort>,
    album_actions: [gio::SimpleAction; 2],
    pic_actions: RefCell<Option<gio::SimpleActionGroup>>,
    rebuilding: Cell<bool>,
    loader: ThumbLoader,
    textures: RefCell<(HashMap<PathBuf, gdk::Paintable>, VecDeque<PathBuf>)>,
    bound: RefCell<HashMap<PathBuf, Vec<glib::WeakRef<gtk::Picture>>>>,
    on_open: RefCell<Option<OpenFn>>,
    /// Moving through the sidebar: when the grid last changed, and the change waiting.
    shown_at: Cell<Option<Instant>>,
    show_timer: RefCell<Option<glib::SourceId>>,
    /// The tab shown, its switcher's pages, the sidebar's page (titled as the tab), and what
    /// each tab showed last.
    tab: Cell<Tab>,
    tabs: adw::ViewStack,
    side_page: adw::NavigationPage,
    last_view: RefCell<HashMap<Tab, (View, String)>>,
    /// The ☰ menu (made again for what can be done) and the rotate buttons (only with a choice).
    menu_button: gtk::MenuButton,
    rotate: gtk::Revealer,
    /// What the ☰ menu was made for: (chosen, in an album, pictures shown).
    menu_state: Cell<(bool, bool, bool)>,
}

impl LibraryView {
    pub fn new(
        window: &adw::ApplicationWindow,
        conn: Rc<Connection>,
        db: &Path,
        organiser: Rc<Organiser>,
    ) -> Rc<Self> {
        let (scanner, events) = Scanner::start(db.to_path_buf());
        let (loader, thumbs_rx) = ThumbLoader::start();

        let build::Widgets {
            page,
            places,
            sidebar_sel,
            sidebar_list,
            pictures,
            grid_sel,
            grid,
            grid_factory,
            stack,
            content_page,
            title,
            busy,
            remove_button,
            empty_folder,
            welcome_button,
            pictures_dir,
            tabs,
            side_page,
            menu_button,
            rotate,
        } = build::widgets();
        let tab = crate::settings::tab().and_then(|k| Tab::from_key(&k)).unwrap_or(Tab::Library);
        tabs.set_visible_child_name(tab.key());
        side_page.set_title(tab.title());

        let view = Rc::new(LibraryView {
            page,
            window: window.clone(),
            conn,
            organiser,
            scanner,
            places,
            sidebar_sel,
            sidebar_list,
            pictures,
            grid_sel,
            grid,
            stack,
            content_page,
            title,
            busy,
            remove_button,
            remove_action: gio::SimpleAction::new("remove-folder", None),
            empty_folder,
            welcome_button,
            grid_focused: Cell::new(false),
            current: RefCell::new((View::All, "All Pictures".into())),
            sort: Cell::new(crate::settings::sort()),
            album_actions: [
                gio::SimpleAction::new("rename-album", None),
                gio::SimpleAction::new("delete-album", None),
            ],
            pic_actions: RefCell::default(),
            rebuilding: Cell::new(false),
            loader,
            textures: RefCell::default(),
            bound: RefCell::default(),
            on_open: RefCell::new(None),
            shown_at: Cell::new(None),
            show_timer: RefCell::default(),
            tab: Cell::new(tab),
            tabs,
            side_page,
            last_view: RefCell::default(),
            menu_button,
            rotate,
            menu_state: Cell::new((false, false, false)),
        });
        view.setup_grid_factory(&grid_factory);
        view.add_actions(pictures_dir);
        view.connect(events, thumbs_rx);
        let weak = Rc::downgrade(&view);
        view.grid_sel.connect_selection_changed(move |_, _, _| {
            if let Some(v) = weak.upgrade() {
                v.update_controls();
            }
        });
        let weak = Rc::downgrade(&view);
        view.grid_sel.connect_items_changed(move |_, _, _, _| {
            if let Some(v) = weak.upgrade() {
                v.update_controls();
            }
        });
        view.refresh();
        view
    }

    /// What to do when a picture is chosen: open `files[index]`.
    pub fn connect_open(&self, f: impl Fn(Vec<PathBuf>, usize) + 'static) {
        *self.on_open.borrow_mut() = Some(Box::new(f));
    }

    /// The pictures the grid shows, in order, and where a slideshow of them starts: the first
    /// chosen one, else the first.
    pub fn shown_pictures(&self) -> (Vec<PathBuf>, usize) {
        let files: Vec<PathBuf> = (0..self.pictures.n_items())
            .filter_map(|i| self.pictures.item(i))
            .filter_map(|o| picture_of(&o))
            .map(|p| p.path)
            .collect();
        let sel = self.grid_sel.selection();
        let start = if sel.is_empty() { 0 } else { sel.minimum() as usize };
        let start = start.min(files.len().saturating_sub(1));
        (files, start)
    }

    /// Shows an album by name. Err says why not.
    pub fn show_album(&self, name: &str) -> Result<(), String> {
        let a = library::album_named(&self.conn, name)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("No album is called “{}”", name.trim()))?;
        self.show_view(View::Album(a.id), a.name);
        Ok(())
    }

    /// Shows a library folder. Err if the library doesn't hold it.
    pub fn show_folder(&self, path: &Path) -> Result<(), String> {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let held =
            library::folder_tree(&self.conn).unwrap_or_default().iter().any(|n| path.starts_with(&n.path));
        if !held || !path.is_dir() {
            return Err(format!("“{}” isn't a folder in the library", path.display()));
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
        self.show_view(View::Folder(path), name);
        Ok(())
    }

    /// These pictures' files changed (turned): their thumbnails are made again.
    fn thumbs_changed(&self, paths: &[PathBuf]) {
        let mut t = self.textures.borrow_mut();
        for p in paths {
            t.0.remove(p);
            t.1.retain(|q| q != p);
            if self.bound.borrow().get(p).is_some_and(|l| !l.is_empty()) {
                let pos = (0..self.pictures.n_items()).find(|&i| {
                    self.pictures.item(i).and_then(|o| picture_of(&o)).is_some_and(|q| &q.path == p)
                });
                self.loader.request(p, pos.unwrap_or(0));
            }
        }
    }

    /// Folders added to the library elsewhere (bringing a picture into an album): the scanner
    /// watches them from now on.
    pub fn roots_added(&self, roots: &[PathBuf]) {
        for r in roots {
            self.scanner.send(Command::AddRoot(r.clone()));
        }
    }

    /// Reads the library again: the sidebar and the grid.
    pub fn refresh(&self) {
        let tab = self.tab.get();
        let (places, empty) = places(&self.conn, tab);
        let model = self.sidebar_sel.model().and_downcast::<gtk::TreeListModel>().unwrap();
        // Open what was open. A heading or top folder that could open but was closed, the user
        // closed; the others (new, or empty until now) open by themselves.
        let mut expanded = HashSet::new();
        let mut closed = HashSet::new();
        for i in 0..model.n_items() {
            let Some(row) = model.row(i) else { continue };
            let Some(p) = place_of(row.upcast_ref()) else { continue };
            if row.is_expanded() {
                expanded.insert(p.key());
            } else if row.is_expandable() {
                closed.insert(p.key());
            }
        }
        self.rebuilding.set(true);
        let items: Vec<glib::BoxedAnyObject> = places.into_iter().map(glib::BoxedAnyObject::new).collect();
        self.places.splice(0, self.places.n_items(), &items);
        let current = self.current.borrow().0.clone();
        let mut select = None;
        let mut i = 0;
        while i < model.n_items() {
            if let Some((row, place)) = model.row(i).and_then(|r| place_of(r.upcast_ref()).map(|p| (r, p))) {
                let open_first = !closed.contains(&place.key())
                    && match &place {
                        Place::Group { label, .. } => label != "Dates" && label != "Ratings",
                        Place::Folder { root, .. } => *root,
                        _ => false,
                    };
                // The way down to the folder or month shown.
                let on_way = match (&place, &current) {
                    (Place::Folder { node, .. }, View::Folder(c)) => {
                        c.starts_with(&node.path) && c != &node.path
                    }
                    (Place::View { view: View::Year(y), .. }, View::Month(cy, _)) => y == cy,
                    (Place::Group { label, .. }, v) => matches!(
                        (label.as_str(), v),
                        ("Folders", View::Folder(_))
                            | ("Albums", View::Album(_))
                            | ("Tags", View::Tag(_))
                            | ("Ratings", View::Rated(_))
                            | ("Dates", View::Year(_) | View::Month(..))
                    ),
                    _ => false,
                };
                if open_first || on_way || expanded.contains(&place.key()) {
                    row.set_expanded(true);
                }
                if select.is_none() && place.view().as_ref() == Some(&current) {
                    select = Some(i);
                }
            }
            i += 1;
        }
        // What was shown isn't in this tab (gone, or another tab's): its first place.
        if select.is_none() {
            select = (0..model.n_items()).find(|&i| {
                model.row(i).and_then(|r| place_of(r.upcast_ref())).is_some_and(|p| p.view().is_some())
            });
            if let Some(p) = select.and_then(|i| model.row(i)).and_then(|r| place_of(r.upcast_ref())) {
                *self.current.borrow_mut() = (p.view().unwrap(), p.label());
            }
        }
        self.sidebar_sel.set_selected(select.unwrap_or(gtk::INVALID_LIST_POSITION));
        self.rebuilding.set(false);
        self.update_remove_button();
        if select.is_none() && !empty {
            // The tab lists nothing (no albums yet).
            let (title, text) = tab.empty_text();
            self.pictures.remove_all();
            self.empty_folder.set_title(title);
            self.empty_folder.set_description(Some(text));
            self.stack.set_visible_child_name("empty");
            self.title.set_title(tab.title());
            self.title.set_subtitle("");
            self.content_page.set_title(tab.title());
            return;
        }
        if empty {
            self.stack.set_visible_child_name("welcome");
            self.welcome_button.grab_focus();
            self.title.set_title("Pictures");
            self.title.set_subtitle("");
            self.content_page.set_title("Pictures");
            return;
        }
        self.show_pictures();
    }

    /// A tab chosen in the switcher: the sidebar lists its places, the grid shows what it
    /// showed last (else its first place).
    pub(super) fn tab_chosen(&self, tab: Tab) {
        if self.tab.get() == tab {
            return;
        }
        let old = self.tab.replace(tab);
        self.last_view.borrow_mut().insert(old, self.current.borrow().clone());
        if let Some(last) = self.last_view.borrow().get(&tab).cloned() {
            *self.current.borrow_mut() = last;
        }
        self.side_page.set_title(tab.title());
        crate::settings::set_tab(tab.key());
        self.grid_sel.unselect_all();
        self.refresh();
    }

    /// Shows `view` (named `label`), in its own tab.
    pub(super) fn show_view(&self, view: View, label: String) {
        let tab = Tab::of(&view);
        if tab != self.tab.get() {
            let old = self.tab.replace(tab);
            self.last_view.borrow_mut().insert(old, self.current.borrow().clone());
            self.tabs.set_visible_child_name(tab.key());
            self.side_page.set_title(tab.title());
            crate::settings::set_tab(tab.key());
        }
        *self.current.borrow_mut() = (view, label);
        self.refresh();
    }

    /// The sidebar's choice into the grid: at once, unless it changed a moment ago (the keys
    /// move through the sidebar): then once they rest, so the sidebar keeps up.
    pub(super) fn show_chosen_place(self: &Rc<Self>) {
        if let Some(id) = self.show_timer.borrow_mut().take() {
            id.remove();
        }
        let recent = self.shown_at.get().is_some_and(|t| t.elapsed() < Duration::from_millis(400));
        self.shown_at.set(Some(Instant::now()));
        if !recent {
            self.grid_sel.unselect_all();
            self.show_pictures();
            return;
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(150), move || {
            let Some(v) = weak.upgrade() else { return };
            v.show_timer.borrow_mut().take();
            v.shown_at.set(Some(Instant::now()));
            v.grid_sel.unselect_all();
            v.show_pictures();
        });
        *self.show_timer.borrow_mut() = Some(id);
    }

    pub(super) fn show_pictures(&self) {
        let (view, name) = self.current.borrow().clone();
        let list = library::pictures_in(&self.conn, &view, self.sort.get()).unwrap_or_default();
        let n = list.len();
        self.title.set_title(&name);
        self.title.set_subtitle(&pictures_text(n));
        self.content_page.set_title(&name);
        let items: Vec<glib::BoxedAnyObject> = list.into_iter().map(glib::BoxedAnyObject::new).collect();
        // Same pictures in the same order with the same marks: leave the grid (and where it is
        // scrolled to, and what is selected) alone.
        let same = items.len() == self.pictures.n_items() as usize
            && items.iter().enumerate().all(|(i, it)| {
                self.pictures.item(i as u32).and_then(|o| picture_of(&o)).as_ref()
                    == Some(&*it.borrow::<Picture>())
            });
        if !same {
            // Marks changed in place: swap only the changed items, so the selection stays.
            let same_paths = items.len() == self.pictures.n_items() as usize
                && items.iter().enumerate().all(|(i, it)| {
                    self.pictures.item(i as u32).and_then(|o| picture_of(&o)).map(|p| p.path)
                        == Some(it.borrow::<Picture>().path.clone())
                });
            if same_paths {
                let selected: Vec<u32> = {
                    let sel = self.grid_sel.selection();
                    (0..sel.size()).map(|i| sel.nth(i as u32)).collect()
                };
                for (i, it) in items.iter().enumerate() {
                    let old = self.pictures.item(i as u32).and_then(|o| picture_of(&o));
                    if old.as_ref() != Some(&*it.borrow::<Picture>()) {
                        self.pictures.splice(i as u32, 1, std::slice::from_ref(it));
                    }
                }
                for i in selected {
                    self.grid_sel.select_item(i, false);
                }
            } else {
                self.pictures.splice(0, self.pictures.n_items(), &items);
            }
        }
        if items.is_empty() {
            let (title, text) = match view {
                View::Album(_) => (
                    format!("“{name}” is empty"),
                    "Choose pictures elsewhere, then Add to Album in the picture menu (Ctrl+L).",
                ),
                View::Folder(_) => (
                    format!("No pictures in “{name}”"),
                    "Its sub-folders may have some: they are in the list on the left.",
                ),
                _ => (format!("No pictures in “{name}”"), ""),
            };
            self.empty_folder.set_title(&title);
            self.empty_folder.set_description(Some(text));
            self.stack.set_visible_child_name("empty");
        } else {
            self.stack.set_visible_child_name("grid");
            // The first time pictures show, the grid takes the focus (not later: that would
            // pull it away from wherever the user is).
            if !self.grid_focused.replace(true) {
                self.grid.grab_focus();
            }
        }
    }

    /// After the window is shown: the focus to where the user starts, the welcome page's button
    /// or the grid.
    pub fn take_focus(&self) {
        match self.stack.visible_child_name().as_deref() {
            Some("welcome") => {
                self.welcome_button.grab_focus();
            }
            Some("grid") => {
                self.grid_focused.set(true);
                self.grid.grab_focus();
            }
            _ => {}
        }
    }

    pub fn focus_grid(&self) {
        if self.stack.visible_child_name().as_deref() == Some("grid") {
            self.grid.grab_focus();
        } else {
            self.sidebar_list.grab_focus();
        }
    }
}
