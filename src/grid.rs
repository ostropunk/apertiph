//! The library page: the folders in the library on the left, thumbnails of the chosen one on the
//! right. Choosing a picture opens it in the viewer.

mod actions;
mod album_actions;
#[cfg(test)]
mod album_window_tests;
mod build;
mod cells;
mod events;
mod focus;
#[cfg(test)]
pub(crate) mod key_tests;
mod list_change;
mod places;
mod target;
mod thumb_loader;
#[cfg(test)]
mod window_tests;

pub use places::date_text;
use places::{Place, Shown, Tab, Tile, picture_of, pictures_text, place_of, places, tile_of};
use target::Target;
use thumb_loader::{EditsOf, KEEP_THUMBS, Thumb, ThumbLoader};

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
use crate::turn_log::{TurnLog, Turns};
use crate::{thumbs, ui};

/// What the ☰ menu is made for.
#[derive(Default, PartialEq)]
struct MenuState {
    /// Pictures are chosen, and what their menu can do.
    chosen: bool,
    picture: organise::MenuFor,
    /// Pictures are shown (not only sub-folders).
    pictures: bool,
    /// The folder shown, if it or its sub-folders hold pictures.
    folder: Option<ShownFolder>,
    /// The album shown.
    album: Option<i64>,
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
    itself: std::rc::Weak<LibraryView>,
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
    /// The choice and the focus, as the rule has them (see `focus`).
    target: RefCell<Target>,
    watch: focus::Watch,
    /// What the grid shows, and its name.
    current: RefCell<(View, String)>,
    sort: Cell<library::Sort>,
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
    /// The library's quick edits when it was last read: thumbnails show them.
    edits: RefCell<HashMap<PathBuf, Arc<library::SavedEdits>>>,
    /// Pictures no thumbnail could be made of.
    unreadable: RefCell<HashSet<PathBuf>>,
    /// The sub-folders' tiles bound to cells, for the Menu key on the one with the focus.
    tile_cells: RefCell<Vec<(glib::WeakRef<gtk::Box>, Tile)>>,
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
        let (loader, thumbs_rx) = ThumbLoader::start(&organiser.turn_log);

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

        let view = Rc::new_cyclic(|itself| LibraryView {
            itself: itself.clone(),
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
            watch: focus::Watch::default(),
            current: RefCell::new((View::All, t!("place.all"))),
            sort: Cell::new(crate::settings::sort()),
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
            edits: RefCell::default(),
            unreadable: RefCell::default(),
            tile_cells: RefCell::new(vec![]),
            menu_state: RefCell::default(),
        });
        view.setup_grid_factory(&grid_factory);
        view.add_actions(pictures_dir);
        view.connect(events, thumbs_rx);
        view.connect_focus();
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
        let sel = self.grid_sel.selection();
        let tiles = self.tile_count();
        let first = (0..sel.size()).map(|i| sel.nth(i as u32)).filter(|&p| p >= tiles).min();
        self.files_from(first.unwrap_or(0))
    }

    /// The pictures shown that have a file, and which of them is the one at `pos` in the grid (else the
    /// next, else the last).
    pub(super) fn files_from(&self, pos: u32) -> (Vec<PathBuf>, usize) {
        let mut start = 0;
        let mut files = vec![];
        for i in 0..self.pictures.n_items() {
            let Some(picture) = self.pictures.item(i).and_then(|o| picture_of(&o)) else { continue };
            if i <= pos {
                start = files.len();
            }
            if !picture.missing {
                files.push(picture.path);
            }
        }
        let last = files.len().saturating_sub(1);
        (files, start.min(last))
    }

    /// Shows an album by name. Err says why not.
    pub fn show_album(&self, name: &str) -> Result<(), String> {
        let (id, name) = match library::album_called(&self.conn, name).map_err(|e| e.to_string())? {
            library::Called::One { id, name } => (id, name),
            library::Called::None => return Err(t!("albums.no_such", name = name.trim())),
            library::Called::Several(ways) => return Err(library::add_to_album::several(name.trim(), &ways)),
        };
        self.show_view(View::Album(id), name);
        Ok(())
    }

    /// Shows a library folder. Err if the library doesn't hold it.
    pub fn show_folder(&self, path: &Path) -> Result<(), String> {
        let roots = library::roots(&self.conn).unwrap_or_default();
        let path = library::path_in(&roots, path)
            .filter(|p| p.is_dir())
            .ok_or_else(|| t!("library.not_a_folder", name = path.display()))?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
        self.show_view(View::Folder(path), name);
        Ok(())
    }

    /// Told whether the tabs are along the bottom of the page, now and at each change.
    pub fn connect_tabs_at_bottom(&self, f: impl Fn(bool) + 'static) {
        f(self.tab_bar.reveals());
        self.tab_bar.connect_reveal_notify(move |bar| f(bar.reveals()));
    }

    /// These pictures were turned, or edited: their thumbnails are made again.
    fn thumbs_changed(&self, paths: &HashSet<PathBuf>) {
        for path in paths {
            self.textures.borrow_mut().remove(path);
        }
        self.ask_for_thumbs_again(paths);
    }

    /// Of those that have a cell now.
    fn ask_for_thumbs_again(&self, paths: &HashSet<PathBuf>) {
        let has_cell = |p: &&PathBuf| self.bound.borrow().get(*p).is_some_and(|l| !l.is_empty());
        let mut wanted: HashSet<&PathBuf> = paths.iter().filter(has_cell).collect();
        if wanted.is_empty() {
            return;
        }
        for i in 0..self.pictures.n_items() {
            let picture = self.pictures.item(i).and_then(|o| picture_of(&o));
            if let Some(path) = picture.and_then(|p| wanted.take(&p.path)) {
                self.loader.request(path, i, self.edits_of(path));
            }
        }
        // (In a sub-folder's tile.)
        for path in wanted {
            self.loader.request(path, 0, self.edits_of(path));
        }
    }

    #[cfg(test)]
    pub fn thumbnail_size(&self, path: &Path) -> Option<(i32, i32)> {
        self.textures.borrow().by_path.get(path).map(|t| (t.intrinsic_width(), t.intrinsic_height()))
    }

    fn edits_of(&self, path: &Path) -> EditsOf {
        self.edits.borrow().get(path).cloned()
    }

    /// Reads the quick edits again: the pictures that have others than before get new thumbnails, and
    /// so do those that were `turned`.
    fn read_edits(&self, turned: &[PathBuf]) {
        let mut changed: HashSet<PathBuf> = turned.iter().cloned().collect();
        if let Ok(new) = library::all_edits(&self.conn) {
            let old = self.edits.replace(new.clone());
            changed.extend(old.keys().chain(new.keys()).filter(|p| old.get(*p) != new.get(*p)).cloned());
        }
        self.thumbs_changed(&changed);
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
        self.read_edits(&[]);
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
                // The way down to the folder, month or album shown.
                let on_way = match (&place, &current) {
                    (Place::Folder { node, .. }, View::Folder(c)) => {
                        c.starts_with(&node.path) && c != &node.path
                    }
                    (Place::View { children, .. }, current) => children.iter().any(|c| c.holds(current)),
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
                    // (Its name may be another now.)
                    if let View::Album(_) = current {
                        self.current.borrow_mut().1 = place.label();
                    }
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
        self.keep_sidebar_of_use();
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
        self.leave_place();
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
        self.go_to_place(view, label);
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
            View::Album(id) => self.album_tiles(*id, sort),
            _ => vec![],
        };
        let n = list.len();
        self.title.set_title(&name);
        let subtitle = if tiles.is_empty() {
            pictures_text(n)
        } else {
            let tiles = match view {
                View::Album(_) => tn!("count.albums", tiles.len()),
                _ => tn!("count.folders", tiles.len()),
            };
            t!("count.tiles_pictures", tiles = tiles, pictures = pictures_text(n))
        };
        self.title.set_subtitle(&subtitle);
        self.content_page.set_title(&name);
        // Sub-folders first, then the pictures.
        let items: Vec<Shown> =
            tiles.into_iter().map(Shown::Tile).chain(list.into_iter().map(Shown::Picture)).collect();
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

    /// The tiles of a folder's sub-folders (those with pictures, in them or further down).
    fn folder_tiles(&self, folder: &Path, sort: library::Sort) -> Vec<Tile> {
        let Ok(Some(node)) = library::folder_node(&self.conn, folder) else { return vec![] };
        node.children
            .iter()
            .map(|c| Tile {
                path: c.path.clone(),
                name: crate::fsx::name_of(&c.path),
                view: View::Folder(c.path.clone()),
                total: c.total(),
                own: c.count > 0,
                below: !c.children.is_empty(),
                previews: library::preview(&self.conn, c, 4, sort).unwrap_or_default(),
            })
            .collect()
    }

    /// The tiles of the albums in an album.
    fn album_tiles(&self, album: i64, sort: library::Sort) -> Vec<Tile> {
        let Ok(Some(node)) = library::album_node(&self.conn, album) else { return vec![] };
        node.children
            .iter()
            .map(|c| Tile {
                // (No picture has this path: they are whole, from `/`.)
                path: format!("album:{}", c.id).into(),
                name: c.name.clone(),
                view: View::Album(c.id),
                total: c.count,
                own: c.count > 0,
                below: !c.children.is_empty(),
                previews: library::album_preview(&self.conn, c.id, 4, sort).unwrap_or_default(),
            })
            .collect()
    }

    /// How many tiles (sub-folders, or albums in the album) the grid starts with.
    pub(super) fn tile_count(&self) -> u32 {
        (0..self.pictures.n_items())
            .take_while(|&i| self.pictures.item(i).and_then(|o| tile_of(&o)).is_some())
            .count() as u32
    }
}
