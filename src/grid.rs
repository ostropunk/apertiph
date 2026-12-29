//! The library page: the folders in the library on the left, thumbnails of the chosen one on the
//! right. A double click or Return on a picture opens it in the viewer.

mod actions;
mod album_actions;
#[cfg(test)]
mod album_window_tests;
mod build;
mod cells;
mod events;
mod focus;
mod focus_and_choice;
#[cfg(test)]
pub(crate) mod key_tests;
mod list_change;
mod sidebar;
mod sub_album_button;
mod thumbnail_loader;
#[cfg(test)]
mod window_tests;

use focus_and_choice::FocusAndChoice;
pub use sidebar::date_text;
use sidebar::{
    FolderTile, GridItem, LibraryTab, SidebarEntry, picture_of, pictures_text, sidebar_entries,
    sidebar_entry_of, tile_of,
};
use thumbnail_loader::{MAX_KEPT_THUMBNAILS, MadeThumbnail, PictureEdits, ThumbnailLoader};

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

use crate::organise::{self, Change, Organiser};
use crate::ui;
use apertiph_core::library::{self, FolderNode, Picture, View};
use apertiph_core::scanner::{Scanner, ScannerCommand, ScannerEvent};
use apertiph_core::thumbnails;
use apertiph_core::turn_log::{TurnLog, Turns};

/// What the ☰ menu is made for.
#[derive(Default, PartialEq)]
struct MenuState {
    /// Whether pictures are chosen. `picture_menu` says what their menu can do.
    are_pictures_chosen: bool,
    picture_menu_context: organise::PictureMenuContext,
    /// Pictures are shown (not only sub-folders).
    are_pictures_shown: bool,
    /// The folder shown, if it or its sub-folders hold pictures.
    shown_folder: Option<ShownFolder>,
    /// The album shown.
    shown_album_id: Option<i64>,
    /// The albums that the menu can go to: those the chosen picture is in.
    albums_to_go_to: Vec<library::ListedAlbum>,
}

/// The folder the grid shows.
#[derive(PartialEq)]
struct ShownFolder {
    path: PathBuf,
    /// Whether its sub-folders hold pictures.
    has_sub_folder_pictures: bool,
}

/// The thumbnails kept ready to draw, and the order they came in (the oldest go first).
#[derive(Default)]
struct ThumbnailTextures {
    by_path: HashMap<PathBuf, gdk::Paintable>,
    oldest_first: VecDeque<PathBuf>,
}

impl ThumbnailTextures {
    fn insert(&mut self, path: PathBuf, texture: gdk::Paintable) {
        if self.by_path.insert(path.clone(), texture).is_none() {
            self.oldest_first.push_back(path);
        }
        while self.oldest_first.len() > MAX_KEPT_THUMBNAILS {
            if let Some(oldest_path) = self.oldest_first.pop_front() {
                self.by_path.remove(&oldest_path);
            }
        }
    }

    fn remove(&mut self, path: &Path) {
        self.by_path.remove(path);
        self.oldest_first.retain(|kept_path| kept_path != path);
    }
}

/// Opens pictures in the viewer. Gets the files to step through, and the index of the one to start with.
type OpenPicturesFn = Box<dyn Fn(Vec<PathBuf>, usize)>;

pub struct LibraryPage {
    pub page: adw::NavigationPage,
    weak_self: std::rc::Weak<LibraryPage>,
    window: adw::ApplicationWindow,
    conn: Rc<Connection>,
    organiser: Rc<Organiser>,
    scanner: Scanner,
    sidebar_entries: gio::ListStore,
    sidebar_selection: gtk::SingleSelection,
    sidebar_list: gtk::ListView,
    grid_items: gio::ListStore,
    grid_selection: gtk::MultiSelection,
    grid: gtk::GridView,
    content_stack: gtk::Stack,
    content_page: adw::NavigationPage,
    view_title: adw::WindowTitle,
    busy_spinner: adw::Spinner,
    remove_folder_button: gtk::Button,
    remove_folder_action: gio::SimpleAction,
    empty_page: adw::StatusPage,
    /// On the empty page, while there are no albums.
    new_album_button: gtk::Button,
    welcome_button: gtk::Button,
    has_grid_had_focus: Cell<bool>,
    /// Which pictures the choice and the focus belong to (the rule is in `focus_and_choice`).
    focus_and_choice: RefCell<FocusAndChoice>,
    focus_tracking: focus::FocusTracking,
    /// What the grid shows, and its name.
    shown_view: RefCell<(View, String)>,
    sort: Cell<library::Sort>,
    picture_actions: RefCell<Option<gio::SimpleActionGroup>>,
    is_rebuilding_sidebar: Cell<bool>,
    thumbnail_loader: ThumbnailLoader,
    thumbnail_textures: RefCell<ThumbnailTextures>,
    thumbnail_widgets: RefCell<HashMap<PathBuf, Vec<glib::WeakRef<gtk::Picture>>>>,
    on_open: RefCell<Option<OpenPicturesFn>>,
    /// While the user moves through the sidebar: when the grid last changed, and the timer that will
    /// change it next.
    grid_changed_at: Cell<Option<Instant>>,
    show_pictures_timer: RefCell<Option<glib::SourceId>>,
    /// The tab shown. Then the widgets for the tabs: their (empty) pages, the switcher in the header
    /// bar, the one along the bottom, and the sidebar's page, whose title is the tab's.
    shown_tab: Cell<LibraryTab>,
    tab_stack: adw::ViewStack,
    tab_switcher: adw::ViewSwitcher,
    bottom_tab_bar: adw::ViewSwitcherBar,
    sidebar_page: adw::NavigationPage,
    /// The sidebar and the grid: side by side, or in little room one at a time ("collapsed").
    split_view: adw::NavigationSplitView,
    /// What each tab showed last, and its name.
    last_views: RefCell<HashMap<LibraryTab, (View, String)>>,
    /// The library changed while the viewer covered the page (see `refresh_when_shown`).
    is_outdated: Cell<bool>,
    /// The grid's cells, as GTK's list items: those that show something and those not in use now.
    list_items: RefCell<Vec<glib::WeakRef<gtk::ListItem>>>,
    /// The library's quick edits when it was last read: thumbnails show them.
    edits_by_path: RefCell<HashMap<PathBuf, Arc<library::SavedEdits>>>,
    /// The pictures that no thumbnail could be made of.
    unreadable_pictures: RefCell<HashSet<PathBuf>>,
    /// The sub-folders' tiles bound to cells, for the Menu key on the one with the focus.
    tile_cells: RefCell<Vec<(glib::WeakRef<gtk::Box>, FolderTile)>>,
    /// The ☰ button, whose menu is made again when what can be done changes, and the rotate buttons,
    /// which show only while pictures are chosen.
    menu_button: gtk::MenuButton,
    turn_buttons: gtk::Revealer,
    /// The Rename… and Export… buttons, which show only while more than one picture is chosen.
    rename_export_buttons: gtk::Revealer,
    /// Above the pictures of an album with others in it: chooses which of these albums to show.
    sub_album_button: gtk::MenuButton,
    sub_album_action: gio::SimpleAction,
    /// The albums in that button's menu.
    sub_album_choices: RefCell<Vec<library::ListedAlbum>>,
    /// What the ☰ menu was last made for.
    menu_state: RefCell<MenuState>,
}

impl LibraryPage {
    pub fn new(
        window: &adw::ApplicationWindow,
        conn: Rc<Connection>,
        library_path: &Path,
        organiser: Rc<Organiser>,
    ) -> Rc<Self> {
        let (scanner, scanner_events) = Scanner::start(library_path.to_path_buf());
        let (thumbnail_loader, thumbnail_receiver) = ThumbnailLoader::start(&organiser.turn_log);

        let build::LibraryWidgets {
            page,
            sidebar_entries,
            sidebar_selection,
            sidebar_list,
            grid_items,
            grid_selection,
            grid,
            grid_factory,
            content_stack,
            content_page,
            view_title,
            busy_spinner,
            remove_folder_button,
            empty_page,
            new_album_button,
            welcome_button,
            pictures_folder,
            tab_stack,
            tab_switcher,
            bottom_tab_bar,
            sidebar_page,
            split_view,
            menu_button,
            turn_buttons,
            rename_export_buttons,
            sub_album_button,
        } = build::build_widgets();
        let shown_tab = apertiph_core::settings::last_tab()
            .and_then(|tab_id| LibraryTab::from_id(&tab_id))
            .unwrap_or(LibraryTab::Library);
        tab_stack.set_visible_child_name(shown_tab.id());
        sidebar_page.set_title(&shown_tab.title());

        let library_page = Rc::new_cyclic(|weak_self| LibraryPage {
            weak_self: weak_self.clone(),
            page,
            window: window.clone(),
            conn,
            organiser,
            scanner,
            sidebar_entries,
            sidebar_selection,
            sidebar_list,
            grid_items,
            grid_selection,
            grid,
            content_stack,
            content_page,
            view_title,
            busy_spinner,
            remove_folder_button,
            remove_folder_action: gio::SimpleAction::new("remove-folder", None),
            empty_page,
            new_album_button,
            welcome_button,
            has_grid_had_focus: Cell::new(false),
            focus_and_choice: RefCell::default(),
            focus_tracking: focus::FocusTracking::default(),
            shown_view: RefCell::new((View::AllPictures, t!("place.all"))),
            sort: Cell::new(apertiph_core::settings::sort()),
            picture_actions: RefCell::default(),
            is_rebuilding_sidebar: Cell::new(false),
            thumbnail_loader,
            thumbnail_textures: RefCell::default(),
            thumbnail_widgets: RefCell::default(),
            on_open: RefCell::new(None),
            grid_changed_at: Cell::new(None),
            show_pictures_timer: RefCell::default(),
            shown_tab: Cell::new(shown_tab),
            tab_stack,
            tab_switcher,
            bottom_tab_bar,
            sidebar_page,
            split_view,
            last_views: RefCell::default(),
            menu_button,
            turn_buttons,
            rename_export_buttons,
            sub_album_button,
            sub_album_choices: RefCell::default(),
            sub_album_action: gio::SimpleAction::new_stateful(
                "narrow-to",
                Some(glib::VariantTy::INT64),
                &0i64.to_variant(),
            ),
            is_outdated: Cell::new(false),
            list_items: RefCell::default(),
            edits_by_path: RefCell::default(),
            unreadable_pictures: RefCell::default(),
            tile_cells: RefCell::new(vec![]),
            menu_state: RefCell::default(),
        });
        library_page.setup_grid_factory(&grid_factory);
        library_page.add_actions(pictures_folder);
        library_page.connect_signals(scanner_events, thumbnail_receiver);
        library_page.connect_focus();
        library_page.refresh();
        library_page
    }

    /// Sets what opens a picture (a double click or Return): called with the files and the index of the
    /// one to open.
    pub fn connect_open(&self, open_pictures: impl Fn(Vec<PathBuf>, usize) + 'static) {
        *self.on_open.borrow_mut() = Some(Box::new(open_pictures));
    }

    /// The pictures the grid shows, in order, and where a slideshow of them starts: the first
    /// chosen one, else the first.
    pub fn shown_pictures_and_start_index(&self) -> (Vec<PathBuf>, usize) {
        self.refresh_if_outdated();
        let selection = self.grid_selection.selection();
        let tile_count = self.tile_count();
        let first_chosen = (0..selection.size())
            .map(|i| selection.nth(i as u32))
            .filter(|&position| position >= tile_count)
            .min();
        self.files_and_start_index(first_chosen.unwrap_or(0))
    }

    /// The files of the pictures shown (without those that are missing), and the index in this list of the
    /// one at `start_position` in the grid. If that one has no file: of the next that has one, else of the
    /// last.
    pub(super) fn files_and_start_index(&self, start_position: u32) -> (Vec<PathBuf>, usize) {
        let mut start_index = 0;
        let mut files = vec![];
        for i in 0..self.grid_items.n_items() {
            let Some(picture) = self.grid_items.item(i).and_then(|item| picture_of(&item)) else { continue };
            if i <= start_position {
                start_index = files.len();
            }
            if !picture.is_missing {
                files.push(picture.path);
            }
        }
        let last_index = files.len().saturating_sub(1);
        (files, start_index.min(last_index))
    }

    /// Shows an album by name. Err says why not.
    pub fn show_album(&self, name: &str) -> Result<(), String> {
        let (id, name) = match library::find_album_by_name(&self.conn, name).map_err(|e| e.to_string())? {
            library::AlbumMatch::Single { id, name } => (id, name),
            library::AlbumMatch::None => return Err(t!("albums.no_such", name = name.trim())),
            library::AlbumMatch::Several(full_names) => {
                return Err(library::add_to_album::ambiguous_name_text(name.trim(), &full_names));
            }
        };
        self.show_view(View::Album(id), name);
        Ok(())
    }

    /// Shows a library folder. Err if the library doesn't hold it.
    pub fn show_folder(&self, path: &Path) -> Result<(), String> {
        let roots = library::roots(&self.conn).unwrap_or_default();
        let path = library::path_in_library(&roots, path)
            .filter(|folder| folder.is_dir())
            .ok_or_else(|| t!("library.not_a_folder", name = path.display()))?;
        let name = path
            .file_name()
            .map(|folder_name| folder_name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".into());
        self.show_view(View::Folder(path), name);
        Ok(())
    }

    /// Calls `on_change` with whether the tabs are along the bottom of the page: now, and at each change.
    pub fn connect_tabs_at_bottom(&self, on_change: impl Fn(bool) + 'static) {
        on_change(self.bottom_tab_bar.reveals());
        self.bottom_tab_bar.connect_reveal_notify(move |bar| on_change(bar.reveals()));
    }

    /// Makes the thumbnails of these pictures again: they were turned or edited.
    fn remake_thumbnails(&self, paths: &HashSet<PathBuf>) {
        for path in paths {
            self.thumbnail_textures.borrow_mut().remove(path);
        }
        self.request_shown_thumbnails(paths);
    }

    /// Asks for new thumbnails of those of these pictures that have a cell now.
    fn request_shown_thumbnails(&self, paths: &HashSet<PathBuf>) {
        let has_cell = |path: &&PathBuf| {
            self.thumbnail_widgets.borrow().get(*path).is_some_and(|widgets| !widgets.is_empty())
        };
        let mut wanted_paths: HashSet<&PathBuf> = paths.iter().filter(has_cell).collect();
        if wanted_paths.is_empty() {
            return;
        }
        for i in 0..self.grid_items.n_items() {
            let picture = self.grid_items.item(i).and_then(|item| picture_of(&item));
            if let Some(path) = picture.and_then(|picture| wanted_paths.take(&picture.path)) {
                self.thumbnail_loader.request(path, i, self.edits_of(path));
            }
        }
        // Those left aren't in the grid themselves: they are on a sub-folder's tile.
        for path in wanted_paths {
            self.thumbnail_loader.request(path, 0, self.edits_of(path));
        }
    }

    #[cfg(test)]
    pub fn kept_thumbnail_size(&self, path: &Path) -> Option<(i32, i32)> {
        self.thumbnail_textures
            .borrow()
            .by_path
            .get(path)
            .map(|texture| (texture.intrinsic_width(), texture.intrinsic_height()))
    }

    fn edits_of(&self, path: &Path) -> PictureEdits {
        self.edits_by_path.borrow().get(path).cloned()
    }

    /// Reads the quick edits again. Pictures whose edits have changed get new thumbnails, and so do those in
    /// `turned_paths`.
    fn reload_edits(&self, turned_paths: &[PathBuf]) {
        let mut changed_paths: HashSet<PathBuf> = turned_paths.iter().cloned().collect();
        if let Ok(new_edits) = library::all_edits(&self.conn) {
            let old_edits = self.edits_by_path.replace(new_edits.clone());
            changed_paths.extend(
                old_edits
                    .keys()
                    .chain(new_edits.keys())
                    .filter(|path| old_edits.get(*path) != new_edits.get(*path))
                    .cloned(),
            );
        }
        self.remake_thumbnails(&changed_paths);
    }

    /// Reads the library again after a change. While the viewer covers the page, that waits until the page is
    /// to show again (`refresh_if_outdated`).
    pub(super) fn refresh_when_shown(&self) {
        let navigation_view =
            self.page.ancestor(adw::NavigationView::static_type()).and_downcast::<adw::NavigationView>();
        if navigation_view
            .is_some_and(|navigation_view| navigation_view.visible_page().as_ref() != Some(&self.page))
        {
            self.is_outdated.set(true);
        } else {
            self.refresh();
        }
    }

    /// Reads the library again if it changed while the viewer covered the page.
    fn refresh_if_outdated(&self) {
        if self.is_outdated.get() {
            self.refresh();
        }
    }

    /// Reads the library again: the sidebar and the grid.
    pub fn refresh(&self) {
        self.is_outdated.set(false);
        self.reload_edits(&[]);
        let tab = self.shown_tab.get();
        let (entries, is_library_empty) = sidebar_entries(&self.conn, tab);
        let sidebar_rows = self.sidebar_selection.model().and_downcast::<gtk::TreeListModel>();
        let Some(sidebar_rows) = sidebar_rows else { return };
        // Rows that were open are opened again. If a heading or a root was closed though it had rows in
        // it, the user closed it: it stays closed. The others (new, or empty until now) open by themselves.
        let mut expanded_row_ids = HashSet::new();
        let mut closed_row_ids = HashSet::new();
        for i in 0..sidebar_rows.n_items() {
            let Some(row) = sidebar_rows.row(i) else { continue };
            let Some(entry) = sidebar_entry_of(row.upcast_ref()) else { continue };
            if row.is_expanded() {
                expanded_row_ids.insert(entry.row_id());
            } else if row.is_expandable() {
                closed_row_ids.insert(entry.row_id());
            }
        }
        let entry_row_id =
            |row: gtk::TreeListRow| sidebar_entry_of(row.upcast_ref()).map(|entry| entry.row_id());
        let focused_row_id = events::focused_sidebar_row(&self.sidebar_list).and_then(entry_row_id);
        self.is_rebuilding_sidebar.set(true);
        let entry_items: Vec<glib::BoxedAnyObject> =
            entries.into_iter().map(glib::BoxedAnyObject::new).collect();
        self.sidebar_entries.splice(0, self.sidebar_entries.n_items(), &entry_items);
        let shown_view = self.shown_view.borrow().0.clone();
        let mut chosen_position = None;
        let mut i = 0;
        while i < sidebar_rows.n_items() {
            if let Some((row, entry)) = sidebar_rows
                .row(i)
                .and_then(|row| sidebar_entry_of(row.upcast_ref()).map(|entry| (row, entry)))
            {
                let opens_by_itself = !closed_row_ids.contains(&entry.row_id())
                    && match &entry {
                        SidebarEntry::Group { group_id, .. } => *group_id != "ratings",
                        SidebarEntry::Folder { is_root, .. } => *is_root,
                        _ => false,
                    };
                // Whether what is shown is somewhere below this row.
                let leads_to_shown_view = match (&entry, &shown_view) {
                    (SidebarEntry::Folder { node, .. }, View::Folder(shown_path)) => {
                        shown_path.starts_with(&node.path) && shown_path != &node.path
                    }
                    (SidebarEntry::View { children, .. }, shown_view) => {
                        children.iter().any(|child| child.contains_view(shown_view))
                    }
                    (SidebarEntry::Group { group_id, .. }, shown_view) => {
                        matches!(
                            (*group_id, shown_view),
                            ("tags", View::Tag(_)) | ("ratings", View::Rated(_))
                        )
                    }
                    _ => false,
                };
                if opens_by_itself || leads_to_shown_view || expanded_row_ids.contains(&entry.row_id()) {
                    row.set_expanded(true);
                }
                if chosen_position.is_none() && entry.view().as_ref() == Some(&shown_view) {
                    chosen_position = Some(i);
                    // (The album may have been renamed.)
                    if let View::Album(_) = shown_view {
                        self.shown_view.borrow_mut().1 = entry.label();
                    }
                }
            }
            i += 1;
        }
        // What was shown isn't in this tab (it is gone, or belongs to another tab): show the tab's first
        // row instead.
        if chosen_position.is_none() {
            chosen_position = (0..sidebar_rows.n_items()).find(|&i| {
                sidebar_rows
                    .row(i)
                    .and_then(|row| sidebar_entry_of(row.upcast_ref()))
                    .is_some_and(|entry| entry.view().is_some())
            });
            let first_entry = chosen_position
                .and_then(|i| sidebar_rows.row(i))
                .and_then(|row| sidebar_entry_of(row.upcast_ref()));
            if let Some((view, entry)) = first_entry.and_then(|entry| Some((entry.view()?, entry))) {
                *self.shown_view.borrow_mut() = (view, entry.label());
            }
        }
        self.sidebar_selection.set_selected(chosen_position.unwrap_or(gtk::INVALID_LIST_POSITION));
        self.is_rebuilding_sidebar.set(false);
        // The focus stays on its row, also when new rows came above it.
        if focused_row_id.is_some()
            && events::focused_sidebar_row(&self.sidebar_list).and_then(entry_row_id) != focused_row_id
        {
            if let Some(i) = (0..sidebar_rows.n_items())
                .find(|&i| sidebar_rows.row(i).and_then(entry_row_id) == focused_row_id)
            {
                events::focus_sidebar_row(&self.sidebar_list, i);
            }
        }
        self.update_remove_folder_button();
        self.hide_empty_sidebar();
        if chosen_position.is_none() && !is_library_empty {
            // The tab lists nothing (no albums yet).
            let (title, description) = tab.empty_text();
            self.show_items(vec![]);
            self.empty_page.set_title(&title);
            self.empty_page.set_description(Some(&description));
            self.new_album_button.set_visible(tab == LibraryTab::Albums);
            self.content_stack.set_visible_child_name("empty");
            self.sub_album_button.set_visible(false);
            self.view_title.set_title(&tab.title());
            self.view_title.set_subtitle("");
            self.content_page.set_title(&tab.title());
            return;
        }
        if is_library_empty {
            self.show_items(vec![]);
            self.content_stack.set_visible_child_name("welcome");
            self.sub_album_button.set_visible(false);
            self.welcome_button.grab_focus();
            self.view_title.set_title(&t!("library.pictures"));
            self.view_title.set_subtitle("");
            self.content_page.set_title(&t!("library.pictures"));
            return;
        }
        self.show_pictures();
    }

    /// Shows the tab the user chose: the sidebar lists its rows, and the grid shows what the tab showed last
    /// (else its first row).
    pub(super) fn show_tab(&self, tab: LibraryTab) {
        if self.shown_tab.get() == tab {
            return;
        }
        let old_tab = self.shown_tab.replace(tab);
        self.last_views.borrow_mut().insert(old_tab, self.shown_view.borrow().clone());
        self.leave_view();
        if let Some(last_view) = self.last_views.borrow().get(&tab).cloned() {
            *self.shown_view.borrow_mut() = last_view;
        }
        self.sidebar_page.set_title(&tab.title());
        apertiph_core::settings::set_last_tab(tab.id());
        self.refresh();
    }

    /// Shows `view` (named `label`), in its own tab.
    pub(super) fn show_view(&self, view: View, label: String) {
        let tab = LibraryTab::for_view(&view);
        if tab != self.shown_tab.get() {
            let old_tab = self.shown_tab.replace(tab);
            self.last_views.borrow_mut().insert(old_tab, self.shown_view.borrow().clone());
            self.tab_stack.set_visible_child_name(tab.id());
            self.sidebar_page.set_title(&tab.title());
            apertiph_core::settings::set_last_tab(tab.id());
        }
        self.set_shown_view(view, label);
        self.refresh();
        // The sidebar shows where that is.
        let row_position = self.sidebar_selection.selected();
        if row_position != gtk::INVALID_LIST_POSITION {
            self.sidebar_list.scroll_to(row_position, gtk::ListScrollFlags::NONE, None);
        }
    }

    /// Shows in the grid what is chosen in the sidebar: at once, unless the grid changed a moment ago. Then the
    /// user is probably moving through the sidebar with a key held down, and the grid changes when that
    /// stops: this way the sidebar stays quick.
    pub(super) fn show_sidebar_choice(self: &Rc<Self>) {
        if let Some(timer_id) = self.show_pictures_timer.borrow_mut().take() {
            timer_id.remove();
        }
        let has_just_changed = self
            .grid_changed_at
            .get()
            .is_some_and(|changed_at| changed_at.elapsed() < Duration::from_millis(400));
        self.grid_changed_at.set(Some(Instant::now()));
        if !has_just_changed {
            self.show_pictures();
            return;
        }
        let weak = Rc::downgrade(self);
        let timer_id = glib::timeout_add_local_once(Duration::from_millis(150), move || {
            let Some(library_page) = weak.upgrade() else { return };
            library_page.show_pictures_timer.borrow_mut().take();
            library_page.grid_changed_at.set(Some(Instant::now()));
            library_page.show_pictures();
        });
        *self.show_pictures_timer.borrow_mut() = Some(timer_id);
    }

    pub(super) fn show_pictures(&self) {
        self.update_sub_album_button();
        let (view, name) = self.shown_view.borrow().clone();
        let sort = self.sort.get();
        let pictures = library::pictures_in(&self.conn, &view, sort).unwrap_or_default();
        let tiles = match &view {
            View::Folder(folder) => self.sub_folder_tiles(folder, sort),
            _ => vec![],
        };
        let picture_count = pictures.len();
        self.view_title.set_title(&name);
        let subtitle = if tiles.is_empty() {
            pictures_text(picture_count)
        } else {
            let folder_count_text = tn!("count.folders", tiles.len());
            t!("count.folders_pictures", folders = folder_count_text, pictures = pictures_text(picture_count))
        };
        self.view_title.set_subtitle(&subtitle);
        self.content_page.set_title(&name);
        // Sub-folders first, then the pictures.
        let items: Vec<GridItem> = tiles
            .into_iter()
            .map(GridItem::Tile)
            .chain(pictures.into_iter().map(GridItem::Picture))
            .collect();
        let is_empty = items.is_empty();
        self.show_items(items);
        if is_empty {
            let (title, description) = match view {
                View::Album(_) => (t!("empty.album", name = name), t!("empty.album_note")),
                View::Folder(_) => (t!("empty.folder", name = name), t!("empty.folder_note")),
                _ => (t!("empty.folder", name = name), String::new()),
            };
            self.empty_page.set_title(&title);
            self.empty_page.set_description(Some(&description));
            self.new_album_button.set_visible(false);
            self.content_stack.set_visible_child_name("empty");
        } else {
            self.content_stack.set_visible_child_name("grid");
            // The first time pictures show, the grid takes the focus (not later: that would
            // pull it away from wherever the user is).
            if !self.has_grid_had_focus.replace(true) {
                self.grid.grab_focus();
            }
        }
    }

    /// The tiles of a folder's sub-folders (those with pictures, in them or further down).
    fn sub_folder_tiles(&self, folder: &Path, sort: library::Sort) -> Vec<FolderTile> {
        let Ok(Some(node)) = library::folder_node(&self.conn, folder) else { return vec![] };
        node.children
            .iter()
            .map(|sub_folder| FolderTile {
                path: sub_folder.path.clone(),
                name: apertiph_core::fsx::name_of(&sub_folder.path),
                picture_count: sub_folder.total_count(),
                has_own_pictures: sub_folder.own_count > 0,
                has_sub_folder_pictures: !sub_folder.children.is_empty(),
                preview_paths: library::preview_pictures(&self.conn, sub_folder, 4, sort).unwrap_or_default(),
            })
            .collect()
    }

    /// How many tiles (sub-folders) the grid starts with.
    pub(super) fn tile_count(&self) -> u32 {
        (0..self.grid_items.n_items())
            .take_while(|&i| self.grid_items.item(i).and_then(|item| tile_of(&item)).is_some())
            .count() as u32
    }
}
