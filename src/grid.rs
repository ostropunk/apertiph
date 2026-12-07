//! The library page: the folders in the library on the left, thumbnails of the chosen one on the
//! right. Choosing a picture opens it in the viewer.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use image::RgbaImage;
use rusqlite::Connection;

use crate::library::{self, FolderNode, Picture, View};
use crate::organise::{self, Change, Organiser};
use crate::scanner::{Command, Event, Scanner};
use crate::thumbs;

/// Large thumbnails (256 px), or x-large on a screen scaled 2× or more.
fn thumb_size() -> thumbs::Size {
    let scale = gdk::Display::default()
        .map(|d| {
            let m = d.monitors();
            (0..m.n_items())
                .filter_map(|i| m.item(i).and_downcast::<gdk::Monitor>())
                .map(|m| m.scale())
                .fold(1.0, f64::max)
        })
        .unwrap_or(1.0);
    if scale >= 2.0 { thumbs::Size::XLarge } else { thumbs::Size::Large }
}
/// Thumbnails kept in memory (each up to 256 KB, 1 MB x-large).
const KEEP_THUMBS: usize = 600;

// --- thumbnails on worker threads ----------------------------------------------------------

type ThumbResult = (PathBuf, Result<RgbaImage, String>);

/// Makes thumbnails on a few threads, newest request first (the rows just scrolled to).
struct ThumbLoader {
    queue: Arc<(Mutex<Vec<PathBuf>>, Condvar)>,
    wanted: Arc<Mutex<HashSet<PathBuf>>>,
}

impl ThumbLoader {
    fn start() -> (ThumbLoader, async_channel::Receiver<ThumbResult>) {
        let queue: Arc<(Mutex<Vec<PathBuf>>, Condvar)> = Arc::default();
        let wanted: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
        let (tx, rx) = async_channel::unbounded();
        let size = thumb_size();
        let n = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(2, 8));
        for i in 0..n {
            let (queue, wanted, tx) = (queue.clone(), wanted.clone(), tx.clone());
            std::thread::Builder::new()
                .name(format!("snaps-thumbs-{i}"))
                .spawn(move || {
                    let cache = thumbs::Cache::default();
                    loop {
                        let path = {
                            let (lock, cv) = &*queue;
                            let mut q = lock.lock().unwrap();
                            loop {
                                if let Some(p) = q.pop() {
                                    break p;
                                }
                                q = cv.wait(q).unwrap();
                            }
                        };
                        if !wanted.lock().unwrap().contains(&path) {
                            continue;
                        }
                        let res = cache.get(&path, size);
                        if tx.send_blocking((path, res)).is_err() {
                            return;
                        }
                    }
                })
                .expect("a thumbnail thread");
        }
        (ThumbLoader { queue, wanted }, rx)
    }

    fn request(&self, path: &Path) {
        if self.wanted.lock().unwrap().insert(path.to_path_buf()) {
            let (lock, cv) = &*self.queue;
            lock.lock().unwrap().push(path.to_path_buf());
            cv.notify_one();
        }
    }

    fn cancel(&self, path: &Path) {
        self.wanted.lock().unwrap().remove(path);
    }

    fn done(&self, path: &Path) {
        self.wanted.lock().unwrap().remove(path);
    }
}

// --- the sidebar's rows --------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Place {
    View {
        view: View,
        label: String,
        count: usize,
        children: Vec<Place>,
    },
    /// A heading that only holds other rows: Ratings, Albums, Tags, Dates, Folders.
    Group {
        label: String,
        children: Vec<Place>,
    },
    Folder {
        node: FolderNode,
        root: bool,
    },
}

fn pictures_text(n: usize) -> String {
    if n == 1 { "1 picture".into() } else { format!("{n} pictures") }
}

impl Place {
    fn view(&self) -> Option<View> {
        match self {
            Place::View { view, .. } => Some(view.clone()),
            Place::Folder { node, .. } => Some(View::Folder(node.path.clone())),
            Place::Group { .. } => None,
        }
    }

    fn label(&self) -> String {
        match self {
            Place::View { label, .. } | Place::Group { label, .. } => label.clone(),
            Place::Folder { node, .. } => {
                node.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into())
            }
        }
    }

    fn count(&self) -> Option<usize> {
        match self {
            Place::View { count, .. } => Some(*count),
            Place::Folder { node, .. } => Some(node.count),
            Place::Group { .. } => None,
        }
    }

    fn children(&self) -> Vec<Place> {
        match self {
            Place::View { children, .. } | Place::Group { children, .. } => children.clone(),
            Place::Folder { node, .. } => {
                node.children.iter().map(|c| Place::Folder { node: c.clone(), root: false }).collect()
            }
        }
    }

    /// Names the row across rebuilds, to keep open what was open.
    fn key(&self) -> String {
        match self {
            Place::Group { label, .. } => format!("group:{label}"),
            _ => format!("{:?}", self.view()),
        }
    }

    fn spoken(&self) -> String {
        match self.count() {
            Some(n) => format!("{}, {}", self.label(), pictures_text(n)),
            None => self.label(),
        }
    }
}

fn month_name(m: u32) -> String {
    glib::DateTime::from_local(2000, m as i32, 1, 0, 0, 0.0)
        .and_then(|d| d.format("%B"))
        .map(|s| s.to_string())
        .unwrap_or_else(|_| m.to_string())
}

/// The sidebar's rows, from the library as it is now.
fn places(conn: &Connection) -> (Vec<Place>, bool) {
    let tree = library::folder_tree(conn).unwrap_or_default();
    let total: usize = tree.iter().map(FolderNode::total).sum();
    let (fav, recent, rated) = library::view_counts(conn).unwrap_or_default();
    let view = |view: View, label: &str, count: usize| Place::View {
        view,
        label: label.into(),
        count,
        children: vec![],
    };
    let mut out = vec![view(View::All, "All Pictures", total)];
    if fav > 0 {
        out.push(view(View::Favourites, "Favourites", fav));
    }
    if recent > 0 {
        out.push(view(View::Recent, "Recently Added", recent));
    }
    let ratings: Vec<Place> = (1..=5u8)
        .rev()
        .filter(|&r| rated[r as usize - 1] > 0)
        .map(|r| {
            let label = match r {
                5 => "5 stars".to_string(),
                1 => "1 star and up".to_string(),
                _ => format!("{r} stars and up"),
            };
            view(View::Rated(r), &label, rated[r as usize - 1])
        })
        .collect();
    if !ratings.is_empty() {
        out.push(Place::Group { label: "Ratings".into(), children: ratings });
    }
    let albums: Vec<Place> = library::albums(conn)
        .unwrap_or_default()
        .into_iter()
        .map(|a| view(View::Album(a.id), &a.name, a.count))
        .collect();
    if !albums.is_empty() {
        out.push(Place::Group { label: "Albums".into(), children: albums });
    }
    let tags: Vec<Place> = library::tags(conn)
        .unwrap_or_default()
        .into_iter()
        .map(|t| view(View::Tag(t.id), &t.name, t.count))
        .collect();
    if !tags.is_empty() {
        out.push(Place::Group { label: "Tags".into(), children: tags });
    }
    let years: Vec<Place> = library::dates(conn)
        .unwrap_or_default()
        .into_iter()
        .map(|(y, months)| Place::View {
            view: View::Year(y),
            label: y.to_string(),
            count: months.iter().map(|m| m.1).sum(),
            children: months.into_iter().map(|(m, n)| view(View::Month(y, m), &month_name(m), n)).collect(),
        })
        .collect();
    if !years.is_empty() {
        out.push(Place::Group { label: "Dates".into(), children: years });
    }
    let roots: Vec<Place> = tree.into_iter().map(|node| Place::Folder { node, root: true }).collect();
    let empty = roots.is_empty();
    if !empty {
        out.push(Place::Group { label: "Folders".into(), children: roots });
    }
    (out, empty)
}

fn place_of(obj: &glib::Object) -> Option<Place> {
    let row = obj.downcast_ref::<gtk::TreeListRow>()?;
    let item = row.item()?.downcast::<glib::BoxedAnyObject>().ok()?;
    Some(item.borrow::<Place>().clone())
}

fn picture_of(obj: &glib::Object) -> Option<Picture> {
    obj.downcast_ref::<glib::BoxedAnyObject>().map(|b| b.borrow::<Picture>().clone())
}

pub fn date_text(unix: i64) -> String {
    glib::DateTime::from_unix_local(unix)
        .and_then(|d| d.format("%Y-%m-%d"))
        .map(|s| s.to_string())
        .unwrap_or_default()
}

// --- the page ------------------------------------------------------------------------------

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
    album_actions: [gio::SimpleAction; 2],
    pic_actions: RefCell<Option<gio::SimpleActionGroup>>,
    rebuilding: Cell<bool>,
    loader: ThumbLoader,
    textures: RefCell<(HashMap<PathBuf, gdk::Paintable>, VecDeque<PathBuf>)>,
    bound: RefCell<HashMap<PathBuf, Vec<glib::WeakRef<gtk::Picture>>>>,
    on_open: RefCell<Option<OpenFn>>,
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

        // Sidebar: a tree of folders under "All Pictures".
        let places = gio::ListStore::new::<glib::BoxedAnyObject>();
        let tree = gtk::TreeListModel::new(places.clone(), false, false, |obj| {
            let item = obj.downcast_ref::<glib::BoxedAnyObject>()?;
            let children = item.borrow::<Place>().children();
            if children.is_empty() {
                return None;
            }
            let store = gio::ListStore::new::<glib::BoxedAnyObject>();
            for c in children {
                store.append(&glib::BoxedAnyObject::new(c));
            }
            Some(store.upcast())
        });
        let sidebar_sel = gtk::SingleSelection::builder().model(&tree).autoselect(false).build();
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let label = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            let count = gtk::Label::builder().css_classes(["dim-label", "numeric"]).build();
            let b = gtk::Box::builder().spacing(6).build();
            b.append(&label);
            b.append(&count);
            let expander = gtk::TreeExpander::builder().child(&b).build();
            item.set_child(Some(&expander));
        });
        factory.connect_bind(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(row) = item.item().and_downcast::<gtk::TreeListRow>() else { return };
            let Some(place) = place_of(row.upcast_ref()) else { return };
            let expander = item.child().and_downcast::<gtk::TreeExpander>().unwrap();
            expander.set_list_row(Some(&row));
            let b = expander.child().and_downcast::<gtk::Box>().unwrap();
            let label = b.first_child().and_downcast::<gtk::Label>().unwrap();
            let count = b.last_child().and_downcast::<gtk::Label>().unwrap();
            label.set_label(&place.label());
            count.set_label(&place.count().filter(|&n| n > 0).map(|n| n.to_string()).unwrap_or_default());
            let group = matches!(place, Place::Group { .. });
            item.set_selectable(!group);
            if group {
                label.add_css_class("heading");
            } else {
                label.remove_css_class("heading");
            }
            item.set_accessible_label(&place.spoken());
        });
        let sidebar_list = gtk::ListView::builder()
            .model(&sidebar_sel)
            .factory(&factory)
            .css_classes(["navigation-sidebar"])
            .build();
        sidebar_list.update_property(&[gtk::accessible::Property::Label("Library")]);

        let add_menu = gio::Menu::new();
        add_menu.append(Some("Add Folder to Library…"), Some("library.add-folder"));
        add_menu.append(Some("New Album…"), Some("library.new-album"));
        let add_button = gtk::MenuButton::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("Add Folder or Album")
            .menu_model(&add_menu)
            .build();
        add_button.update_property(&[gtk::accessible::Property::Label("Add folder or album")]);
        let remove_button = gtk::Button::builder()
            .icon_name("list-remove-symbolic")
            .tooltip_text("Remove Folder from Library")
            .action_name("library.remove-folder")
            .build();
        remove_button.update_property(&[gtk::accessible::Property::Label("Remove folder from library")]);
        let busy = adw::Spinner::builder().visible(false).tooltip_text("Looking through the folders").build();
        busy.upcast_ref::<gtk::Widget>()
            .update_property(&[gtk::accessible::Property::Label("Looking through the folders")]);
        let side_header = adw::HeaderBar::builder().show_end_title_buttons(false).build();
        side_header.pack_start(&add_button);
        side_header.pack_start(&remove_button);
        side_header.pack_end(&busy);
        let side_toolbar = adw::ToolbarView::new();
        side_toolbar.add_top_bar(&side_header);
        side_toolbar
            .set_content(Some(&gtk::ScrolledWindow::builder().child(&sidebar_list).vexpand(true).build()));
        let side_page = adw::NavigationPage::builder().title("Folders").child(&side_toolbar).build();

        // Content: the grid.
        let pictures = gio::ListStore::new::<glib::BoxedAnyObject>();
        let grid_sel = gtk::MultiSelection::new(Some(pictures.clone()));
        let grid_factory = gtk::SignalListItemFactory::new();
        let grid = gtk::GridView::builder()
            .model(&grid_sel)
            .factory(&grid_factory)
            .max_columns(30)
            .min_columns(1)
            .enable_rubberband(true)
            .css_classes(["snaps-grid"])
            .build();
        grid.update_property(&[gtk::accessible::Property::Label("Pictures")]);
        let grid_scroller = gtk::ScrolledWindow::builder().child(&grid).vexpand(true).hexpand(true).build();

        let pictures_dir = glib::user_special_dir(glib::UserDirectory::Pictures);
        let welcome = adw::StatusPage::builder()
            .icon_name("snaps-picture-symbolic")
            .title("Your Pictures")
            .description("Add the folders your pictures are in. Snaps reads them; it doesn't change them.")
            .build();
        let choose = gtk::Button::builder()
            .label("Choose Folder…")
            .action_name("library.add-folder")
            .css_classes(["pill"])
            .build();
        let mut welcome_button = choose.clone();
        let welcome_buttons = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .halign(gtk::Align::Center)
            .build();
        if let Some(dir) = &pictures_dir {
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let b = gtk::Button::builder()
                .label(format!("Add “{name}”"))
                .action_name("library.add-pictures-dir")
                .css_classes(["pill", "suggested-action"])
                .build();
            welcome_buttons.append(&b);
            welcome_button = b;
        }
        welcome_buttons.append(&choose);
        welcome.set_child(Some(&welcome_buttons));
        let empty_folder = adw::StatusPage::builder()
            .icon_name("snaps-picture-symbolic")
            .title("No pictures here")
            .description("Its sub-folders may have some: they are in the list on the left.")
            .build();

        let stack = gtk::Stack::new();
        stack.add_named(&welcome, Some("welcome"));
        stack.add_named(&grid_scroller, Some("grid"));
        stack.add_named(&empty_folder, Some("empty"));

        let title = adw::WindowTitle::new("All Pictures", "");
        let content_header = adw::HeaderBar::builder().title_widget(&title).build();
        let open_button = gtk::Button::builder()
            .icon_name("document-open-symbolic")
            .tooltip_text("Open Picture")
            .action_name("win.open")
            .build();
        open_button.update_property(&[gtk::accessible::Property::Label("Open picture")]);
        content_header.pack_start(&open_button);
        let menu = organise::picture_menu(true);
        let album_section = gio::Menu::new();
        album_section.append(Some("Rename Album…"), Some("library.rename-album"));
        album_section.append(Some("Delete Album…"), Some("library.delete-album"));
        menu.append_section(None, &album_section);
        menu.append_section(None, &crate::viewer::slideshow_menu());
        let other = gio::Menu::new();
        other.append(Some("Select All"), Some("library.select-all"));
        other.append(Some("Keyboard Shortcuts"), Some("win.shortcuts"));
        menu.append_section(None, &other);
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text("Picture Menu")
            .menu_model(&menu)
            .primary(true)
            .build();
        menu_button.update_property(&[gtk::accessible::Property::Label("Picture menu")]);
        content_header.pack_end(&menu_button);
        let content_toolbar = adw::ToolbarView::new();
        content_toolbar.add_top_bar(&content_header);
        content_toolbar.set_content(Some(&stack));
        let content_page =
            adw::NavigationPage::builder().title("All Pictures").child(&content_toolbar).build();

        let split = adw::NavigationSplitView::builder()
            .sidebar(&side_page)
            .content(&content_page)
            .min_sidebar_width(220.0)
            .max_sidebar_width(320.0)
            .show_content(true)
            .build();
        let page = adw::NavigationPage::builder().title("Pictures").tag("library").child(&split).build();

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
        });
        view.setup_grid_factory(&grid_factory);
        view.add_actions(pictures_dir);
        view.connect(events, thumbs_rx);
        view.refresh();
        view
    }

    /// What to do when a picture is chosen: open `files[index]`.
    pub fn connect_open(&self, f: impl Fn(Vec<PathBuf>, usize) + 'static) {
        *self.on_open.borrow_mut() = Some(Box::new(f));
    }

    fn setup_grid_factory(self: &Rc<Self>, factory: &gtk::SignalListItemFactory) {
        factory.connect_setup(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let picture = gtk::Picture::builder()
                .content_fit(gtk::ContentFit::Contain)
                .width_request(180)
                .height_request(180)
                .can_shrink(true)
                .build();
            let label = gtk::Label::builder()
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .max_width_chars(18)
                .css_classes(["caption"])
                .build();
            let b = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(6)
                .margin_top(6)
                .margin_bottom(6)
                .build();
            let marks = gtk::Box::builder().spacing(2).halign(gtk::Align::Center).height_request(12).build();
            b.append(&picture);
            b.append(&label);
            b.append(&marks);
            item.set_child(Some(&b));
        });
        let weak = Rc::downgrade(self);
        factory.connect_bind(move |_, item| {
            let Some(v) = weak.upgrade() else { return };
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(pic) = item.item().and_then(|o| picture_of(&o)) else { return };
            let b = item.child().and_downcast::<gtk::Box>().unwrap();
            let picture = b.first_child().and_downcast::<gtk::Picture>().unwrap();
            let label = picture.next_sibling().and_downcast::<gtk::Label>().unwrap();
            let marks = b.last_child().and_downcast::<gtk::Box>().unwrap();
            let name = pic.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            label.set_label(&name);
            picture.set_alternative_text(Some(&name));
            while let Some(c) = marks.first_child() {
                marks.remove(&c);
            }
            let icon = |name: &str| gtk::Image::builder().icon_name(name).pixel_size(12).build();
            if pic.favourite {
                marks.append(&icon("snaps-heart-symbolic"));
            }
            for _ in 0..pic.rating {
                marks.append(&icon("snaps-star-symbolic"));
            }
            let mut spoken = format!("{name}, {}", date_text(pic.date));
            if pic.favourite {
                spoken.push_str(", favourite");
            }
            match pic.rating {
                0 => {}
                1 => spoken.push_str(", 1 star"),
                r => spoken.push_str(&format!(", {r} stars")),
            }
            item.set_accessible_label(&spoken);
            v.bound.borrow_mut().entry(pic.path.clone()).or_default().push(picture.downgrade());
            let cached = v.textures.borrow().0.get(&pic.path).cloned();
            match cached {
                Some(t) => picture.set_paintable(Some(&t)),
                None => {
                    picture.set_paintable(None::<&gdk::Paintable>);
                    v.loader.request(&pic.path);
                }
            }
        });
        let weak = Rc::downgrade(self);
        factory.connect_unbind(move |_, item| {
            let Some(v) = weak.upgrade() else { return };
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(pic) = item.item().and_then(|o| picture_of(&o)) else { return };
            let picture = item
                .child()
                .and_downcast::<gtk::Box>()
                .and_then(|b| b.first_child())
                .and_downcast::<gtk::Picture>();
            let mut bound = v.bound.borrow_mut();
            if let Some(list) = bound.get_mut(&pic.path) {
                list.retain(|w| w.upgrade().is_some_and(|p| Some(&p) != picture.as_ref()));
                if list.is_empty() {
                    bound.remove(&pic.path);
                    v.loader.cancel(&pic.path);
                }
            }
        });
        let weak = Rc::downgrade(self);
        self.grid.connect_activate(move |_, pos| {
            let Some(v) = weak.upgrade() else { return };
            let files: Vec<PathBuf> = (0..v.pictures.n_items())
                .filter_map(|i| v.pictures.item(i))
                .filter_map(|o| picture_of(&o))
                .map(|p| p.path)
                .collect();
            if let Some(f) = v.on_open.borrow().as_ref() {
                f(files, pos as usize);
            }
        });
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
        *self.current.borrow_mut() = (View::Album(a.id), a.name);
        self.refresh();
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
        *self.current.borrow_mut() = (View::Folder(path), name);
        self.refresh();
        Ok(())
    }

    /// Folders added to the library elsewhere (bringing a picture into an album): the scanner
    /// watches them from now on.
    pub fn roots_added(&self, roots: &[PathBuf]) {
        for r in roots {
            self.scanner.send(Command::AddRoot(r.clone()));
        }
    }

    fn add_actions(self: &Rc<Self>, pictures_dir: Option<PathBuf>) {
        let group = gio::SimpleActionGroup::new();
        let add = gio::SimpleAction::new("add-folder", None);
        let weak = Rc::downgrade(self);
        add.connect_activate(move |_, _| {
            let Some(v) = weak.upgrade() else { return };
            let dialog = gtk::FileDialog::builder().title("Add Folder to Library").modal(true).build();
            glib::spawn_future_local(async move {
                if let Some(path) =
                    dialog.select_folder_future(Some(&v.window)).await.ok().and_then(|f| f.path())
                {
                    v.add_root(path);
                }
            });
        });
        group.add_action(&add);
        let add_pics = gio::SimpleAction::new("add-pictures-dir", None);
        let weak = Rc::downgrade(self);
        add_pics.connect_activate(move |_, _| {
            if let (Some(v), Some(dir)) = (weak.upgrade(), pictures_dir.clone()) {
                v.add_root(dir);
            }
        });
        group.add_action(&add_pics);
        let remove = self.remove_action.clone();
        let weak = Rc::downgrade(self);
        remove.connect_activate(move |_, _| {
            if let Some(v) = weak.upgrade() {
                v.confirm_remove();
            }
        });
        group.add_action(&remove);
        let simple = |name: &str, f: fn(&Rc<LibraryView>)| {
            let a = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(self);
            a.connect_activate(move |_, _| {
                if let Some(v) = weak.upgrade() {
                    f(&v);
                }
            });
            a
        };
        group.add_action(&simple("new-album", |v| {
            let weak = Rc::downgrade(v);
            v.organiser.ask_name("New Album", "Make", "", move |name| {
                let Some(v) = weak.upgrade() else { return };
                match library::create_album(&v.conn, &name) {
                    Ok(Some(id)) => {
                        *v.current.borrow_mut() = (View::Album(id), name.clone());
                        v.organiser.tell(&format!("New album “{name}”: add pictures with Add to Album"));
                        v.refresh();
                    }
                    Ok(None) => v.organiser.tell("An album has that name already"),
                    Err(e) => v.organiser.tell(&format!("Couldn't make the album: {e}")),
                }
            });
        }));
        group.add_action(&simple("select-all", |v| {
            v.grid_sel.select_all();
        }));
        let [rename, delete] = self.album_actions.clone();
        let weak = Rc::downgrade(self);
        rename.connect_activate(move |_, _| {
            let Some(v) = weak.upgrade() else { return };
            let (View::Album(id), old) = v.current.borrow().clone() else { return };
            let w = Rc::downgrade(&v);
            v.organiser.ask_name(&format!("Rename “{old}”"), "Rename", &old, move |name| {
                let Some(v) = w.upgrade() else { return };
                match library::rename_album(&v.conn, id, &name) {
                    Ok(true) => {
                        v.current.borrow_mut().1 = name.clone();
                        v.organiser.tell(&format!("Album renamed to “{name}”"));
                        v.refresh();
                    }
                    Ok(false) => v.organiser.tell("Another album has that name"),
                    Err(e) => v.organiser.tell(&format!("Couldn't rename it: {e}")),
                }
            });
        });
        group.add_action(&rename);
        let weak = Rc::downgrade(self);
        delete.connect_activate(move |_, _| {
            let Some(v) = weak.upgrade() else { return };
            let (View::Album(id), name) = v.current.borrow().clone() else { return };
            let dialog = adw::AlertDialog::new(
                Some(&format!("Delete the album “{name}”?")),
                Some("Its pictures stay where they are, with their tags and ratings."),
            );
            dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Delete Album")]);
            dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");
            let w = Rc::downgrade(&v);
            dialog.connect_response(None, move |_, r| {
                if let Some(v) = w.upgrade().filter(|_| r == "delete") {
                    let _ = library::delete_album(&v.conn, id);
                    *v.current.borrow_mut() = (View::All, "All Pictures".into());
                    v.organiser.tell(&format!("Album “{name}” deleted"));
                    v.refresh();
                }
            });
            dialog.present(Some(&v.window));
        });
        group.add_action(&delete);
        self.page.insert_action_group("library", Some(&group));

        // The picture actions act on the grid's selection.
        let weak = Rc::downgrade(self);
        let weak2 = Rc::downgrade(self);
        let pic = self.organiser.actions(
            move || weak.upgrade().map(|v| v.selected_paths()).unwrap_or_default(),
            move || match weak2.upgrade()?.current.borrow().0 {
                View::Album(id) => Some(id),
                _ => None,
            },
        );
        self.page.insert_action_group("pic", Some(&pic));
        *self.pic_actions.borrow_mut() = Some(pic);
        self.page.add_controller(organise::shortcuts(organise::KEYS.iter().copied()));
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        let sel = self.grid_sel.selection();
        (0..sel.size())
            .filter_map(|i| self.pictures.item(sel.nth(i as u32)))
            .filter_map(|o| picture_of(&o))
            .map(|p| p.path)
            .collect()
    }

    fn add_root(&self, path: PathBuf) {
        // Afterwards, all pictures: the new ones among them.
        *self.current.borrow_mut() = (View::All, "All Pictures".into());
        self.scanner.send(Command::AddRoot(path));
    }

    fn selected_place(&self) -> Option<Place> {
        self.sidebar_sel.selected_item().and_then(|o| place_of(&o))
    }

    fn confirm_remove(self: &Rc<Self>) {
        let Some(Place::Folder { node, root: true }) = self.selected_place() else { return };
        let name = Place::Folder { node: node.clone(), root: true }.label();
        let dialog = adw::AlertDialog::new(
            Some(&format!("Remove “{name}” from the library?")),
            Some("Its pictures stay where they are; Snaps just stops showing them here."),
        );
        dialog.add_responses(&[("cancel", "Cancel"), ("remove", "Remove")]);
        dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let weak = Rc::downgrade(self);
        dialog.connect_response(None, move |_, response| {
            if let Some(v) = weak.upgrade().filter(|_| response == "remove") {
                *v.current.borrow_mut() = (View::All, "All Pictures".into());
                v.scanner.send(Command::RemoveRoot(node.path.clone()));
            }
        });
        dialog.present(Some(&self.window));
    }

    fn connect(
        self: &Rc<Self>,
        events: async_channel::Receiver<Event>,
        thumbs: async_channel::Receiver<ThumbResult>,
    ) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(ev) = events.recv().await {
                let Some(v) = weak.upgrade() else { return };
                match ev {
                    Event::Busy(b) => v.busy.set_visible(b),
                    Event::Changed => v.refresh(),
                    Event::Error(e) => glib::g_warning!("snaps", "library: {e}"),
                }
            }
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok((path, res)) = thumbs.recv().await {
                let Some(v) = weak.upgrade() else { return };
                v.loader.done(&path);
                let tex: gdk::Paintable = match res {
                    Ok(img) => {
                        let (w, h) = img.dimensions();
                        let bytes = glib::Bytes::from_owned(img.into_raw());
                        gdk::MemoryTexture::new(
                            w as i32,
                            h as i32,
                            gdk::MemoryFormat::R8g8b8a8,
                            &bytes,
                            w as usize * 4,
                        )
                        .upcast()
                    }
                    Err(_) => v.broken_icon(),
                };
                {
                    let mut t = v.textures.borrow_mut();
                    if t.0.insert(path.clone(), tex.clone()).is_none() {
                        t.1.push_back(path.clone());
                    }
                    while t.1.len() > KEEP_THUMBS {
                        if let Some(old) = t.1.pop_front() {
                            t.0.remove(&old);
                        }
                    }
                }
                if let Some(list) = v.bound.borrow().get(&path) {
                    for p in list.iter().filter_map(|w| w.upgrade()) {
                        p.set_paintable(Some(&tex));
                    }
                }
            }
        });
        let weak = Rc::downgrade(self);
        self.sidebar_sel.connect_selected_notify(move |sel| {
            let Some(v) = weak.upgrade() else { return };
            if v.rebuilding.get() {
                return;
            }
            let Some(place) = sel.selected_item().and_then(|o| place_of(&o)) else { return };
            let Some(view) = place.view() else { return };
            *v.current.borrow_mut() = (view, place.label());
            v.update_remove_button();
            v.grid_sel.unselect_all();
            v.show_pictures();
        });
        // Expanding a heading with Return (it can't be chosen itself).
        self.sidebar_list.connect_activate(move |list, pos| {
            let row = list.model().and_then(|m| m.item(pos)).and_downcast::<gtk::TreeListRow>();
            if let Some(row) = row.filter(|r| r.is_expandable()) {
                if place_of(row.upcast_ref()).is_some_and(|p| p.view().is_none()) {
                    row.set_expanded(!row.is_expanded());
                }
            }
        });
        let weak = Rc::downgrade(self);
        self.organiser.connect_changed(move |change: &Change| {
            if let Some(v) = weak.upgrade() {
                if let Change::Roots(roots) = change {
                    v.roots_added(roots);
                }
                v.refresh();
            }
        });
    }

    /// What the grid shows for a picture it can't make a thumbnail of.
    fn broken_icon(&self) -> gdk::Paintable {
        let theme = gtk::IconTheme::for_display(&WidgetExt::display(&self.window));
        theme
            .lookup_icon(
                "snaps-picture-missing-symbolic",
                &[],
                64,
                1,
                gtk::TextDirection::None,
                gtk::IconLookupFlags::empty(),
            )
            .upcast()
    }

    fn update_remove_button(&self) {
        let root = matches!(self.selected_place(), Some(Place::Folder { root: true, .. }));
        self.remove_action.set_enabled(root);
        self.remove_button.set_visible(root);
        let album = matches!(self.current.borrow().0, View::Album(_));
        for a in &self.album_actions {
            a.set_enabled(album);
        }
        if let Some(a) = self
            .pic_actions
            .borrow()
            .as_ref()
            .and_then(|g| g.lookup_action("remove-from-album"))
            .and_downcast::<gio::SimpleAction>()
        {
            a.set_enabled(album);
        }
    }

    /// Reads the library again: the sidebar and the grid.
    pub fn refresh(&self) {
        let (places, empty) = places(&self.conn);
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
        self.sidebar_sel.set_selected(select.unwrap_or(0));
        self.rebuilding.set(false);
        if select.is_none() {
            // What was shown is gone (an emptied tag, a removed folder): back to all pictures.
            *self.current.borrow_mut() = (View::All, "All Pictures".into());
        }
        self.update_remove_button();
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

    fn show_pictures(&self) {
        let (view, name) = self.current.borrow().clone();
        let list = library::pictures_in(&self.conn, &view).unwrap_or_default();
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
