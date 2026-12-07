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

use crate::library::{self, FolderNode, Picture};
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
    All(usize),
    Folder { node: FolderNode, root: bool },
}

impl Place {
    fn path(&self) -> Option<&Path> {
        match self {
            Place::All(_) => None,
            Place::Folder { node, .. } => Some(&node.path),
        }
    }

    fn label(&self) -> String {
        match self {
            Place::All(_) => "All Pictures".into(),
            Place::Folder { node, .. } => {
                node.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into())
            }
        }
    }

    fn count(&self) -> usize {
        match self {
            Place::All(n) => *n,
            Place::Folder { node, .. } => node.count,
        }
    }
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
    conn: Connection,
    scanner: Scanner,
    places: gio::ListStore,
    sidebar_sel: gtk::SingleSelection,
    sidebar_list: gtk::ListView,
    pictures: gio::ListStore,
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
    /// The folder shown, None for all pictures.
    current: RefCell<Option<PathBuf>>,
    rebuilding: Cell<bool>,
    loader: ThumbLoader,
    textures: RefCell<(HashMap<PathBuf, gdk::Paintable>, VecDeque<PathBuf>)>,
    bound: RefCell<HashMap<PathBuf, Vec<glib::WeakRef<gtk::Picture>>>>,
    on_open: RefCell<Option<OpenFn>>,
}

impl LibraryView {
    pub fn new(window: &adw::ApplicationWindow, db: &Path) -> Rc<Self> {
        let conn = library::open(db).expect("the library file");
        let (scanner, events) = Scanner::start(db.to_path_buf());
        let (loader, thumbs_rx) = ThumbLoader::start();

        // Sidebar: a tree of folders under "All Pictures".
        let places = gio::ListStore::new::<glib::BoxedAnyObject>();
        let tree = gtk::TreeListModel::new(places.clone(), false, false, |obj| {
            let item = obj.downcast_ref::<glib::BoxedAnyObject>()?;
            let place = item.borrow::<Place>();
            let Place::Folder { node, .. } = &*place else { return None };
            if node.children.is_empty() {
                return None;
            }
            let store = gio::ListStore::new::<glib::BoxedAnyObject>();
            for c in &node.children {
                store.append(&glib::BoxedAnyObject::new(Place::Folder { node: c.clone(), root: false }));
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
            let n = place.count();
            count.set_label(&if n > 0 { n.to_string() } else { String::new() });
            let pics = if n == 1 { "picture" } else { "pictures" };
            item.set_accessible_label(&format!("{}, {n} {pics}", place.label()));
        });
        let sidebar_list = gtk::ListView::builder()
            .model(&sidebar_sel)
            .factory(&factory)
            .css_classes(["navigation-sidebar"])
            .build();
        sidebar_list.update_property(&[gtk::accessible::Property::Label("Folders")]);

        let add_button = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("Add Folder to Library")
            .action_name("library.add-folder")
            .build();
        add_button.update_property(&[gtk::accessible::Property::Label("Add folder to library")]);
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
            scanner,
            places,
            sidebar_sel,
            sidebar_list,
            pictures,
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
            current: RefCell::new(None),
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
            b.append(&picture);
            b.append(&label);
            item.set_child(Some(&b));
        });
        let weak = Rc::downgrade(self);
        factory.connect_bind(move |_, item| {
            let Some(v) = weak.upgrade() else { return };
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(pic) = item.item().and_then(|o| picture_of(&o)) else { return };
            let b = item.child().and_downcast::<gtk::Box>().unwrap();
            let picture = b.first_child().and_downcast::<gtk::Picture>().unwrap();
            let label = b.last_child().and_downcast::<gtk::Label>().unwrap();
            let name = pic.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            label.set_label(&name);
            picture.set_alternative_text(Some(&name));
            item.set_accessible_label(&format!("{name}, {}", date_text(pic.date)));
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
        self.page.insert_action_group("library", Some(&group));
    }

    fn add_root(&self, path: PathBuf) {
        // Afterwards, all pictures: the new ones among them.
        *self.current.borrow_mut() = None;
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
                *v.current.borrow_mut() = None;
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
            let place = sel.selected_item().and_then(|o| place_of(&o));
            *v.current.borrow_mut() = place.as_ref().and_then(|p| p.path().map(Path::to_path_buf));
            v.update_remove_button();
            v.show_pictures();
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
    }

    /// Reads the library again: the sidebar's folders and the grid.
    pub fn refresh(&self) {
        let tree = library::folder_tree(&self.conn).unwrap_or_default();
        let total: usize = tree.iter().map(FolderNode::total).sum();
        // Keep open what was open.
        let model = self.sidebar_sel.model().and_downcast::<gtk::TreeListModel>().unwrap();
        let mut expanded = HashSet::new();
        for i in 0..model.n_items() {
            if let Some(row) = model.row(i).filter(|r| r.is_expanded()) {
                if let Some(Place::Folder { node, .. }) = place_of(row.upcast_ref()) {
                    expanded.insert(node.path);
                }
            }
        }
        self.rebuilding.set(true);
        let mut items = vec![glib::BoxedAnyObject::new(Place::All(total))];
        for node in &tree {
            items.push(glib::BoxedAnyObject::new(Place::Folder { node: node.clone(), root: true }));
        }
        self.places.splice(0, self.places.n_items(), &items);
        let current = self.current.borrow().clone();
        let mut select = 0;
        let mut i = 0;
        while i < model.n_items() {
            if let Some(row) = model.row(i) {
                if let Some(Place::Folder { node, root }) = place_of(row.upcast_ref()) {
                    // Roots open, and the way down to the folder shown.
                    let on_way =
                        current.as_ref().is_some_and(|c| c.starts_with(&node.path) && c != &node.path);
                    if (root && expanded.is_empty()) || expanded.contains(&node.path) || on_way {
                        row.set_expanded(true);
                    }
                    if current.as_ref() == Some(&node.path) {
                        select = i;
                    }
                }
            }
            i += 1;
        }
        self.sidebar_sel.set_selected(select);
        self.rebuilding.set(false);
        if select == 0 {
            *self.current.borrow_mut() = None;
        }
        self.update_remove_button();
        if tree.is_empty() {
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
        let current = self.current.borrow().clone();
        let list = library::pictures(&self.conn, current.as_deref()).unwrap_or_default();
        let name = match &current {
            None => "All Pictures".to_string(),
            Some(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        };
        let n = list.len();
        self.title.set_title(&name);
        self.title.set_subtitle(&format!("{n} {}", if n == 1 { "picture" } else { "pictures" }));
        self.content_page.set_title(&name);
        let items: Vec<glib::BoxedAnyObject> = list.into_iter().map(glib::BoxedAnyObject::new).collect();
        // Same pictures in the same order: leave the grid (and where it is scrolled to) alone.
        let same = items.len() == self.pictures.n_items() as usize
            && items.iter().enumerate().all(|(i, it)| {
                self.pictures.item(i as u32).and_then(|o| picture_of(&o)).as_ref()
                    == Some(&*it.borrow::<Picture>())
            });
        if !same {
            self.pictures.splice(0, self.pictures.n_items(), &items);
        }
        if items.is_empty() {
            self.empty_folder.set_title(&format!("No pictures in “{name}”"));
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
