//! The library page: the folders in the library on the left, thumbnails of the chosen one on the
//! right. Choosing a picture opens it in the viewer.

mod actions;
mod build;
mod cells;
mod events;
mod list_change;
mod places;
mod target;
mod thumb_loader;
#[cfg(test)]
mod window_tests;

pub use places::date_text;
use places::{FolderTile, Place, Shown, Tab, folder_of, picture_of, pictures_text, place_of, places};
use target::Target;
use thumb_loader::{KEEP_THUMBS, ThumbLoader, ThumbResult};

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use image::RgbaImage;
use rusqlite::Connection;

use crate::library::{self, FolderNode, Picture, View};
use crate::organise::{self, Change, Organiser};
use crate::scanner::{Command, Event, Scanner};
use crate::{thumbs, ui};

/// A frame is made within this (µs).
const FRAME_TAKES: i64 = 200_000;

/// What the ☰ menu is made for.
#[derive(Default, PartialEq)]
struct MenuState {
    /// Pictures are chosen; some of them misnamed.
    chosen: bool,
    misnamed: bool,
    in_album: bool,
    /// Pictures are shown (not only sub-folders).
    pictures: bool,
    /// The folder shown, if it or its sub-folders hold pictures.
    folder: Option<ShownFolder>,
}

/// The folder the grid shows.
#[derive(PartialEq)]
struct ShownFolder {
    path: PathBuf,
    /// Its sub-folders hold pictures.
    below: bool,
}

/// The thumbnails kept ready to draw, and the order they came in (the oldest go first).
#[derive(Default)]
struct Textures {
    by_path: HashMap<PathBuf, gdk::Paintable>,
    order: VecDeque<PathBuf>,
}

impl Textures {
    fn insert(&mut self, path: PathBuf, texture: gdk::Paintable) {
        if self.by_path.insert(path.clone(), texture).is_none() {
            self.order.push_back(path);
        }
        while self.order.len() > KEEP_THUMBS {
            if let Some(old) = self.order.pop_front() {
                self.by_path.remove(&old);
            }
        }
    }

    fn remove(&mut self, path: &Path) {
        self.by_path.remove(path);
        self.order.retain(|p| p != path);
    }
}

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
    /// On the empty page, while there are no albums.
    new_album: gtk::Button,
    welcome_button: gtk::Button,
    grid_focused: Cell<bool>,
    /// What an action is for, through every change of the list.
    target: RefCell<Target>,
    is_changing_list: Cell<bool>,
    /// The window's frame when the list last changed: GTK may move the focus until the next is made.
    list_changed_at: Cell<i64>,
    /// The focus was last in a menu, a dialog or a message, which give it back when they close.
    is_focus_away: Cell<bool>,
    /// What the grid shows, and its name.
    current: RefCell<(View, String)>,
    sort: Cell<library::Sort>,
    album_actions: [gio::SimpleAction; 2],
    pic_actions: RefCell<Option<gio::SimpleActionGroup>>,
    rebuilding: Cell<bool>,
    loader: ThumbLoader,
    textures: RefCell<Textures>,
    bound: RefCell<HashMap<PathBuf, Vec<glib::WeakRef<gtk::Picture>>>>,
    on_open: RefCell<Option<OpenFn>>,
    /// Moving through the sidebar: when the grid last changed, and the change waiting.
    shown_at: Cell<Option<Instant>>,
    show_timer: RefCell<Option<glib::SourceId>>,
    /// The tab shown, its switcher's pages, the sidebar's page (titled as the tab), and what
    /// each tab showed last.
    tab: Cell<Tab>,
    tabs: adw::ViewStack,
    switcher: adw::ViewSwitcher,
    tab_bar: adw::ViewSwitcherBar,
    side_page: adw::NavigationPage,
    /// The sidebar and the grid: side by side, or in little room one at a time ("collapsed").
    split: adw::NavigationSplitView,
    last_view: RefCell<HashMap<Tab, (View, String)>>,
    /// The library changed while the viewer covered the page (see `library_changed`).
    is_outdated: Cell<bool>,
    /// The grid's cells, showing something or waiting for it.
    cells: RefCell<Vec<glib::WeakRef<gtk::ListItem>>>,
    /// Pictures no thumbnail could be made of.
    unreadable: RefCell<HashSet<PathBuf>>,
    /// The sub-folders' tiles bound to cells, for the Menu key on the one with the focus.
    tile_cells: RefCell<Vec<(glib::WeakRef<gtk::Box>, FolderTile)>>,
    /// The ☰ menu (made again for what can be done) and the rotate buttons (only with a choice).
    menu_button: gtk::MenuButton,
    rotate: gtk::Revealer,
    /// Rename… and Export… (only with more than one chosen).
    many: gtk::Revealer,
    /// What the ☰ menu was last made for.
    menu_state: RefCell<MenuState>,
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
            new_album,
            welcome_button,
            pictures_dir,
            tabs,
            switcher,
            tab_bar,
            side_page,
            split,
            menu_button,
            rotate,
            many,
        } = build::widgets();
        let tab = crate::settings::tab().and_then(|k| Tab::from_key(&k)).unwrap_or(Tab::Library);
        tabs.set_visible_child_name(tab.key());
        side_page.set_title(&tab.title());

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
            new_album,
            welcome_button,
            grid_focused: Cell::new(false),
            target: RefCell::default(),
            is_changing_list: Cell::new(false),
            list_changed_at: Cell::new(0),
            is_focus_away: Cell::new(false),
            current: RefCell::new((View::All, t!("place.all"))),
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
            switcher,
            tab_bar,
            side_page,
            split,
            last_view: RefCell::default(),
            menu_button,
            rotate,
            many,
            is_outdated: Cell::new(false),
            cells: RefCell::default(),
            unreadable: RefCell::default(),
            tile_cells: RefCell::new(vec![]),
            menu_state: RefCell::default(),
        });
        view.setup_grid_factory(&grid_factory);
        view.add_actions(pictures_dir);
        view.connect(events, thumbs_rx);
        let weak = Rc::downgrade(&view);
        view.grid_sel.connect_selection_changed(move |sel, _, _| {
            if let Some(v) = weak.upgrade() {
                if v.is_changing_list.get() {
                    return;
                }
                // Sub-folders' tiles are never chosen (Ctrl+A and the rubber band take them in).
                let tiles = v.tile_count();
                if (0..tiles).any(|i| sel.is_selected(i)) {
                    sel.unselect_range(0, tiles);
                    return;
                }
                v.target.borrow_mut().choice_was_made();
                v.update_controls();
            }
        });
        let weak = Rc::downgrade(&view);
        view.window.connect_focus_widget_notify(move |_| {
            if let Some(v) = weak.upgrade() {
                v.focus_changed();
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
        self.catch_up();
        let files: Vec<PathBuf> = (0..self.pictures.n_items())
            .filter_map(|i| self.pictures.item(i))
            .filter_map(|o| picture_of(&o))
            .map(|p| p.path)
            .collect();
        let sel = self.grid_sel.selection();
        // The grid starts with the sub-folders' tiles: the list doesn't.
        let tiles = self.tile_count();
        let first = (0..sel.size()).map(|i| sel.nth(i as u32)).filter(|&p| p >= tiles).min();
        let start = first.map_or(0, |p| (p - tiles) as usize);
        let start = start.min(files.len().saturating_sub(1));
        (files, start)
    }

    /// Shows an album by name. Err says why not.
    pub fn show_album(&self, name: &str) -> Result<(), String> {
        let a = library::album_named(&self.conn, name)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| t!("albums.no_such", name = name.trim()))?;
        self.show_view(View::Album(a.id), a.name);
        Ok(())
    }

    /// Shows a library folder. Err if the library doesn't hold it.
    pub fn show_folder(&self, path: &Path) -> Result<(), String> {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let held =
            library::folder_tree(&self.conn).unwrap_or_default().iter().any(|n| path.starts_with(&n.path));
        if !held || !path.is_dir() {
            return Err(t!("library.not_a_folder", name = path.display()));
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
        self.show_view(View::Folder(path), name);
        Ok(())
    }

    /// Told whether the tabs are along the bottom of the page, now and at each change.
    pub fn connect_tabs_at_bottom(&self, f: impl Fn(bool) + 'static) {
        f(self.tab_bar.reveals());
        self.tab_bar.connect_reveal_notify(move |bar| f(bar.reveals()));
    }

    /// These pictures' files changed (turned): their thumbnails are made again.
    fn thumbs_changed(&self, paths: &[PathBuf]) {
        let mut t = self.textures.borrow_mut();
        for p in paths {
            t.remove(p);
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

    /// The library changed: reads it again, or, while the viewer covers the page, before it shows
    /// next (`catch_up`).
    pub(super) fn library_changed(&self) {
        let nav =
            self.page.ancestor(adw::NavigationView::static_type()).and_downcast::<adw::NavigationView>();
        if nav.is_some_and(|n| n.visible_page().as_ref() != Some(&self.page)) {
            self.is_outdated.set(true);
        } else {
            self.refresh();
        }
    }

    /// Reads the library again if it changed while the viewer covered the page.
    fn catch_up(&self) {
        if self.is_outdated.get() {
            self.refresh();
        }
    }

    /// Reads the library again: the sidebar and the grid.
    pub fn refresh(&self) {
        self.is_outdated.set(false);
        let tab = self.tab.get();
        let (places, empty) = places(&self.conn, tab);
        let model = self.sidebar_sel.model().and_downcast::<gtk::TreeListModel>();
        let Some(model) = model else { return };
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
        let key_of = |row: gtk::TreeListRow| place_of(row.upcast_ref()).map(|p| p.key());
        let focused = events::focused_row(&self.sidebar_list).and_then(key_of);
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
                        Place::Group { id, .. } => *id != "ratings",
                        Place::Folder { root, .. } => *root,
                        _ => false,
                    };
                // The way down to the folder or month shown.
                let on_way = match (&place, &current) {
                    (Place::Folder { node, .. }, View::Folder(c)) => {
                        c.starts_with(&node.path) && c != &node.path
                    }
                    (Place::View { view: View::Year(y), .. }, View::Month(cy, _)) => y == cy,
                    (Place::Group { id, .. }, v) => {
                        matches!((*id, v), ("tags", View::Tag(_)) | ("ratings", View::Rated(_)))
                    }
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
            let first = select.and_then(|i| model.row(i)).and_then(|r| place_of(r.upcast_ref()));
            if let Some((view, place)) = first.and_then(|p| Some((p.view()?, p))) {
                *self.current.borrow_mut() = (view, place.label());
            }
        }
        self.sidebar_sel.set_selected(select.unwrap_or(gtk::INVALID_LIST_POSITION));
        self.rebuilding.set(false);
        // The focus stays on its row, also when others came before it.
        if focused.is_some() && events::focused_row(&self.sidebar_list).and_then(key_of) != focused {
            if let Some(i) = (0..model.n_items()).find(|&i| model.row(i).and_then(key_of) == focused) {
                events::focus_row(&self.sidebar_list, i);
            }
        }
        self.update_remove_button();
        if select.is_none() && !empty {
            // The tab lists nothing (no albums yet).
            let (title, text) = tab.empty_text();
            self.set_items(vec![]);
            self.empty_folder.set_title(&title);
            self.empty_folder.set_description(Some(&text));
            self.new_album.set_visible(tab == Tab::Albums);
            self.stack.set_visible_child_name("empty");
            self.title.set_title(&tab.title());
            self.title.set_subtitle("");
            self.content_page.set_title(&tab.title());
            return;
        }
        if empty {
            self.set_items(vec![]);
            self.stack.set_visible_child_name("welcome");
            self.welcome_button.grab_focus();
            self.title.set_title(&t!("library.pictures"));
            self.title.set_subtitle("");
            self.content_page.set_title(&t!("library.pictures"));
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
        self.side_page.set_title(&tab.title());
        crate::settings::set_tab(tab.key());
        self.refresh();
    }

    /// Shows `view` (named `label`), in its own tab.
    pub(super) fn show_view(&self, view: View, label: String) {
        let tab = Tab::of(&view);
        if tab != self.tab.get() {
            let old = self.tab.replace(tab);
            self.last_view.borrow_mut().insert(old, self.current.borrow().clone());
            self.tabs.set_visible_child_name(tab.key());
            self.side_page.set_title(&tab.title());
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
            self.show_pictures();
            return;
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(150), move || {
            let Some(v) = weak.upgrade() else { return };
            v.show_timer.borrow_mut().take();
            v.shown_at.set(Some(Instant::now()));
            v.show_pictures();
        });
        *self.show_timer.borrow_mut() = Some(id);
    }

    pub(super) fn show_pictures(&self) {
        let (view, name) = self.current.borrow().clone();
        let sort = self.sort.get();
        let list = library::pictures_in(&self.conn, &view, sort).unwrap_or_default();
        let tiles = match &view {
            View::Folder(f) => self.folder_tiles(f, sort),
            _ => vec![],
        };
        let n = list.len();
        self.title.set_title(&name);
        let subtitle = if tiles.is_empty() {
            pictures_text(n)
        } else {
            t!(
                "count.folders_pictures",
                folders = tn!("count.folders", tiles.len()),
                pictures = pictures_text(n)
            )
        };
        self.title.set_subtitle(&subtitle);
        self.content_page.set_title(&name);
        // Sub-folders first, then the pictures.
        let items: Vec<Shown> =
            tiles.into_iter().map(Shown::Folder).chain(list.into_iter().map(Shown::Picture)).collect();
        let is_empty = items.is_empty();
        self.set_items(items);
        if is_empty {
            let (title, text) = match view {
                View::Album(_) => (t!("empty.album", name = name), t!("empty.album_note")),
                View::Folder(_) => (t!("empty.folder", name = name), t!("empty.folder_note")),
                _ => (t!("empty.folder", name = name), String::new()),
            };
            self.empty_folder.set_title(&title);
            self.empty_folder.set_description(Some(&text));
            self.new_album.set_visible(false);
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

    /// The grid shows `items`: only what differs changes (so it stays where it is scrolled to), and
    /// the choice and the focus stay with their pictures.
    fn set_items(&self, items: Vec<Shown>) {
        let old: Vec<Shown> = (0..self.pictures.n_items())
            .filter_map(|i| self.pictures.item(i))
            .filter_map(|o| Shown::of(&o))
            .collect();
        if old == items {
            return;
        }
        let paths: Vec<&Path> = items.iter().map(Shown::path).collect();
        let before: Vec<&Path> = old.iter().map(Shown::path).collect();
        let chosen = self.selected_paths();
        let had_focus = self.focused_item().is_some();
        self.is_changing_list.set(true);
        for change in list_change::changes(&before, &paths) {
            let added: Vec<glib::BoxedAnyObject> =
                items[change.added].iter().cloned().map(Shown::object).collect();
            self.pictures.splice(change.at as u32, change.removed as u32, &added);
        }
        // Those that stay, with other marks or previews.
        for (i, new) in items.iter().enumerate() {
            let i = i as u32;
            let Some(item) = self.pictures.item(i).and_downcast::<glib::BoxedAnyObject>() else { continue };
            match new {
                _ if Shown::of(item.upcast_ref()).as_ref() == Some(new) => {}
                // In its item, without telling the list: that costs the more, the more there are
                // (seconds for 5,000 pictures).
                Shown::Picture(p) => drop(item.replace(p.clone())),
                Shown::Folder(_) => self.pictures.splice(i, 1, &[new.clone().object()]),
            }
        }
        let choose = self.target.borrow_mut().list_changes(chosen, &paths.iter().copied().collect());
        let positions = gtk::Bitset::new_empty();
        for (i, path) in paths.iter().enumerate() {
            if choose.contains(*path) {
                positions.add(i as u32);
            }
        }
        if !self.grid_sel.selection().equals(&positions) {
            self.grid_sel.set_selection(&positions, &gtk::Bitset::new_range(0, paths.len() as u32));
        }
        let focus = self.target.borrow().focus().map(Path::to_path_buf);
        let place = focus.as_deref().and_then(|f| paths.iter().position(|p| *p == f));
        if let Some(place) = place.filter(|_| had_focus && self.focused_path() != focus) {
            self.grid.scroll_to(place as u32, gtk::ListScrollFlags::FOCUS, None);
        }
        self.list_changed_at.set(self.frame());
        self.is_changing_list.set(false);
        self.target.borrow_mut().focus_landed(self.focused_path().as_deref());
        self.refresh_marks();
        self.update_controls();
    }

    /// The number of the window's latest frame.
    fn frame(&self) -> i64 {
        self.window.frame_clock().map_or(0, |c| c.frame_counter())
    }

    /// The focus went elsewhere in the window. It isn't the user who moved it to a picture when a
    /// menu closes, nor until the frame after a change of the list is made (GTK moves it then).
    fn focus_changed(&self) {
        if self.is_changing_list.get() {
            return;
        }
        let Some(path) = self.focused_path() else {
            if let Some(focus) = gtk::prelude::GtkWindowExt::focus(&self.window) {
                let is_in_menu = focus.ancestor(gtk::Popover::static_type()).is_some();
                self.is_focus_away.set(is_in_menu || !focus.is_ancestor(&self.page));
            }
            return;
        };
        let was_away = self.is_focus_away.replace(false);
        let frames = self.frame() - self.list_changed_at.get();
        let since = self.window.frame_clock().map_or(0, |c| glib::monotonic_time() - c.frame_time());
        let mut target = self.target.borrow_mut();
        if was_away || frames <= 0 || frames <= 2 && since < FRAME_TAKES {
            target.focus_landed(Some(&path));
        } else {
            target.focus_is_at(&path, self.chosen_pictures() > 0);
        }
    }

    /// The tiles of a folder's sub-folders (those with pictures, in them or further down).
    fn folder_tiles(&self, folder: &Path, sort: library::Sort) -> Vec<FolderTile> {
        let Ok(Some(node)) = library::folder_node(&self.conn, folder) else { return vec![] };
        node.children
            .iter()
            .map(|c| FolderTile {
                path: c.path.clone(),
                total: c.total(),
                own: c.count > 0,
                below: !c.children.is_empty(),
                previews: library::preview(&self.conn, c, 4, sort).unwrap_or_default(),
            })
            .collect()
    }

    /// How many sub-folder tiles the grid starts with.
    pub(super) fn tile_count(&self) -> u32 {
        (0..self.pictures.n_items())
            .take_while(|&i| self.pictures.item(i).and_then(|o| folder_of(&o)).is_some())
            .count() as u32
    }

    /// After the window is shown: the focus to where the user starts.
    pub fn take_focus(&self) {
        self.grid_focused.set(self.pictures.n_items() > 0);
        self.focus_grid();
    }

    /// The focus to the grid; without pictures, to what can be used instead: the page's own
    /// button, the sidebar, or the tabs.
    pub fn focus_grid(&self) {
        match self.stack.visible_child_name().as_deref() {
            _ if self.split.is_collapsed() && !self.split.shows_content() => self.sidebar_list.grab_focus(),
            Some("grid") => self.grid.grab_focus(),
            Some("welcome") => self.welcome_button.grab_focus(),
            _ if self.new_album.get_visible() => self.new_album.grab_focus(),
            _ if self.sidebar_sel.n_items() > 0 => self.sidebar_list.grab_focus(),
            _ => {
                let forward = gtk::DirectionType::TabForward;
                self.switcher.child_focus(forward) || self.tab_bar.child_focus(forward)
            }
        };
    }

    /// From the viewer: the focus to the picture shown last, if the grid shows it. A single chosen
    /// picture gives its choice over to it (the one chosen is most often the one that was opened),
    /// so what the actions are for is where the focus is.
    pub fn come_back_to(&self, last: Option<&Path>) {
        self.catch_up();
        let shown = |i: &u32| {
            self.pictures
                .item(*i)
                .and_then(|o| picture_of(&o))
                .is_some_and(|p| Some(p.path.as_path()) == last)
        };
        let pos = last.and_then(|_| (0..self.pictures.n_items()).find(shown));
        let Some(pos) = pos.filter(|_| self.stack.visible_child_name().as_deref() == Some("grid")) else {
            return self.focus_grid();
        };
        if let Some(last) = last {
            self.target.borrow_mut().user_moved_to(last, self.chosen_pictures() > 0);
        }
        let mut how = gtk::ListScrollFlags::FOCUS;
        if self.grid_sel.selection().size() == 1 {
            how |= gtk::ListScrollFlags::SELECT;
        }
        self.grid.grab_focus(); // (scroll_to alone moves it only once the page is up)
        self.grid.scroll_to(pos, how, None);
    }

    /// The grid gave way to the page in its place, or came back: where the focus was may be hidden
    /// now, or hold nothing any more. With the focus nowhere no key works, not even those for the
    /// tabs: it goes to `focus_grid`'s place.
    pub(super) fn keep_focus(&self) {
        if !self.page.is_mapped() {
            return;
        }
        let is_usable = gtk::prelude::GtkWindowExt::focus(&self.window).is_some_and(|f| {
            let is_in_sidebar = f == self.sidebar_list || f.is_ancestor(&self.sidebar_list);
            let is_nothing_there = is_in_sidebar && self.sidebar_sel.n_items() == 0
                // (An empty page's scrolled window takes the focus, without a name.)
                || !self.grid.is_mapped() && f.is_ancestor(&self.stack);
            // (When the grid hides, GTK may have moved it on to a toast.)
            let is_in_toast =
                f.ancestor(adw::ToastOverlay::static_type()).is_some() && !f.is_ancestor(&self.page);
            f.is_mapped() && !is_nothing_there && !is_in_toast
        });
        if !is_usable {
            self.focus_grid();
        }
    }
}
