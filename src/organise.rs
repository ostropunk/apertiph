//! Organising: rating, favourites, tags, albums, and the file actions (copy, move, rename,
//! trash). Both pages use it, each on its own pictures: the grid's selection, the viewer's picture.

mod albums;
mod files;
mod send;
mod tags;
mod turning;
mod undo;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use rusqlite::Connection;

use crate::library;
use crate::library::bring::{self, How, Outcome, Plan};

/// Told how bringing pictures into an album ended: what to say, or why it didn't happen.
pub type BringDone = Box<dyn FnOnce(Result<(String, usize), String>)>;

/// Runs `plan` off the main thread, on a connection of its own. Errors are sentences for the user.
pub async fn run_off_thread(plan: Plan) -> Result<Outcome, String> {
    gio::spawn_blocking(move || bring::run_in_default_library(&plan).map_err(|e| e.to_string()))
        .await
        .unwrap_or_else(|_| Err("Snaps stumbled".into()))
}

/// The answer to give for an outcome: what was done, and how many pictures were added.
pub fn answer(plan: &Plan, outcome: Result<Outcome, String>) -> Result<(String, usize), String> {
    match outcome? {
        Outcome::Done { album, added, .. } => Ok((bring::done_text(&album, added, plan.files.len()), added)),
        Outcome::Ask { .. } => Err("Snaps has to ask about pictures from outside the library".into()),
    }
}

/// What changed, for the pages to catch up.
pub enum Change {
    /// Ratings, favourites, tags or albums.
    Marks,
    /// Files Snaps moved or renamed (from, to), and those it put in the trash.
    Files { moved: Vec<(PathBuf, PathBuf)>, removed: Vec<PathBuf> },
    /// Folders added to the library (to bring pictures into an album).
    Roots(Vec<PathBuf>),
    /// Files turned `by` quarter turns clockwise (`done`), or not (`failed`). `viewer`: the
    /// viewer asked, for the picture it showed as its `viewer`th (it has turned it on screen).
    Turned { done: Vec<PathBuf>, failed: Vec<PathBuf>, by: u32, viewer: Option<u64> },
}

/// The picture menu's items (`pic.*`), for a page's menu: only what can be done (Remove from
/// This Album only in an album, Rotate only with a picture that can be shown).
pub fn picture_menu(in_album: bool, rotate: bool) -> gio::Menu {
    let menu = gio::Menu::new();
    if rotate {
        let turn = gio::Menu::new();
        turn.append(Some("Rotate Right"), Some("pic.turn-right"));
        turn.append(Some("Rotate Left"), Some("pic.turn-left"));
        menu.append_section(None, &turn);
    }
    let rate = gio::Menu::new();
    for (n, label) in ["No rating", "1 star", "2 stars", "3 stars", "4 stars", "5 stars"].iter().enumerate() {
        rate.append(Some(label), Some(&format!("pic.rate-{n}")));
    }
    let marks = gio::Menu::new();
    marks.append_submenu(Some("Rating"), &rate);
    marks.append(Some("Favourite"), Some("pic.favourite"));
    marks.append(Some("Tags…"), Some("pic.tags"));
    marks.append(Some("Add to Album…"), Some("pic.add-to-album"));
    if in_album {
        marks.append(Some("Remove from This Album"), Some("pic.remove-from-album"));
    }
    menu.append_section(None, &marks);
    let files = gio::Menu::new();
    if crate::settings::share_command().is_some() {
        files.append(Some("Send To…"), Some("pic.send-to"));
    }
    files.append(Some("Copy to Folder…"), Some("pic.copy-to"));
    files.append(Some("Move to Folder…"), Some("pic.move-to"));
    files.append(Some("Rename…"), Some("pic.rename"));
    files.append(Some("Move to Trash"), Some("pic.trash"));
    menu.append_section(None, &files);
    menu
}

/// A menu at a point of `parent` (a right click, a long press, the Menu key); its actions are
/// looked up from `parent` up, so the page's `pic` actions work.
pub fn popup_menu(parent: &impl IsA<gtk::Widget>, menu: &gio::Menu, x: f64, y: f64) -> gtk::PopoverMenu {
    let popover = gtk::PopoverMenu::from_model(Some(menu));
    popover.set_parent(parent);
    popover.set_has_arrow(false);
    popover.set_halign(gtk::Align::Start);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    // Gone once closed (after the chosen action has run), and the focus back where it was (else
    // GTK puts it anywhere, even on a page that isn't shown).
    let before = parent.as_ref().root().and_then(|r| gtk::prelude::RootExt::focus(&r)).map(|w| w.downgrade());
    popover.connect_closed(move |p| {
        let (p, before) = (p.clone(), before.clone());
        glib::idle_add_local_once(move || {
            p.unparent();
            if let Some(w) = before.and_then(|w| w.upgrade()) {
                w.grab_focus();
            }
        });
    });
    popover.popup();
    popover
}

/// The menu's Open items, for both pages' menus.
pub fn open_menu() -> gio::Menu {
    let open = gio::Menu::new();
    open.append(Some("Open Picture…"), Some("win.open"));
    open.append(Some("Open Folder…"), Some("win.open-folder"));
    open
}

type Targets = Box<dyn Fn() -> Vec<PathBuf>>;
type Listener = Box<dyn Fn(&Change)>;
type ToastFn = Box<dyn Fn(bool)>;
type Action = Box<dyn Fn(&Rc<Organiser>, Vec<PathBuf>)>;
type Refill = Rc<RefCell<Option<Box<dyn Fn()>>>>;

pub struct Organiser {
    conn: Rc<Connection>,
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    listeners: RefCell<Vec<Listener>>,
    /// What was done, for Undo.
    history: undo::History,
    /// Toasts shown or waiting, and who wants to know when there are some (the viewer's bar
    /// makes room for them).
    toasts_up: Rc<Cell<usize>>,
    on_toasts: Rc<RefCell<Vec<ToastFn>>>,
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn count(n: usize) -> String {
    if n == 1 { "1 picture".into() } else { format!("{n} pictures") }
}

impl Organiser {
    pub fn new(
        conn: Rc<Connection>,
        window: &adw::ApplicationWindow,
        toasts: &adw::ToastOverlay,
    ) -> Rc<Self> {
        Rc::new(Organiser {
            conn,
            window: window.clone(),
            toasts: toasts.clone(),
            listeners: RefCell::default(),
            history: undo::History::default(),
            toasts_up: Rc::default(),
            on_toasts: Rc::default(),
        })
    }

    pub fn connect_changed(&self, f: impl Fn(&Change) + 'static) {
        self.listeners.borrow_mut().push(Box::new(f));
    }

    fn changed(&self, c: Change) {
        for l in self.listeners.borrow().iter() {
            l(&c);
        }
    }

    /// Told whenever toasts come up (true) or the last one goes (false).
    pub fn connect_toasts(&self, f: impl Fn(bool) + 'static) {
        self.on_toasts.borrow_mut().push(Box::new(f));
    }

    /// Shows a toast, counting it while it's up.
    fn toast(&self, toast: adw::Toast) {
        let (up, on) = (self.toasts_up.clone(), self.on_toasts.clone());
        up.set(up.get() + 1);
        if up.get() == 1 {
            on.borrow().iter().for_each(|f| f(true));
        }
        toast.connect_dismissed(move |_| {
            up.set(up.get().saturating_sub(1));
            if up.get() == 0 {
                on.borrow().iter().for_each(|f| f(false));
            }
        });
        self.toasts.add_toast(toast);
    }

    /// The library's marks changed elsewhere (an import): the pages catch up.
    pub fn marks_changed(&self) {
        self.changed(Change::Marks);
    }

    /// Says something to a screen reader only.
    pub fn announce(&self, text: &str) {
        self.window.upcast_ref::<gtk::Widget>().announce(text, gtk::AccessibleAnnouncementPriority::Medium);
    }

    /// Says something: a toast on screen, and the same words to a screen reader.
    pub fn tell(&self, text: &str) {
        self.toast(adw::Toast::builder().title(glib::markup_escape_text(text)).timeout(3).build());
        self.window.upcast_ref::<gtk::Widget>().announce(text, gtk::AccessibleAnnouncementPriority::Medium);
    }

    /// Says how a change of marks went; `step` (None: nothing really changed) goes on the Undo list.
    fn report(
        self: &Rc<Self>,
        what: rusqlite::Result<usize>,
        paths: &[PathBuf],
        step: Option<undo::Step>,
        done: impl FnOnce(usize) -> String,
    ) {
        match what {
            Ok(0) => self.tell("These pictures aren't in the library: add their folder first"),
            Ok(n) => {
                match step {
                    Some(s) => self.tell_done(&done(n), s),
                    None => self.tell(&done(n)),
                }
                self.changed(Change::Marks);
                self.write_sidecars(paths);
            }
            Err(e) => self.tell(&format!("Couldn't save that: {e}")),
        }
    }

    /// With the setting on: the pictures' rating and tags into their XMP sidecars (off the main
    /// thread; only a failure is told).
    fn write_sidecars(&self, paths: &[PathBuf]) {
        if !crate::settings::sidecars() {
            return;
        }
        let marks: Vec<(PathBuf, u8, Vec<String>)> = paths
            .iter()
            .filter_map(|p| {
                library::marks(&self.conn, p).ok().flatten().map(|m| (p.clone(), m.rating, m.tags))
            })
            .collect();
        let toasts = self.toasts.clone();
        glib::spawn_future_local(async move {
            let failed = gio::spawn_blocking(move || {
                marks.iter().filter_map(|(p, r, t)| crate::xmp::write(p, *r, t).err()).collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            if let Some(e) = failed.first() {
                let text = format!("Couldn't write the XMP sidecar: {e}");
                toasts.add_toast(
                    adw::Toast::builder().title(glib::markup_escape_text(&text)).timeout(5).build(),
                );
            }
        });
    }

    /// The `pic` actions, acting on what `targets` gives at the time (and on the album
    /// `album` gives, for "Remove from This Album").
    pub fn actions(
        self: &Rc<Self>,
        targets: impl Fn() -> Vec<PathBuf> + 'static,
        album: impl Fn() -> Option<i64> + 'static,
    ) -> gio::SimpleActionGroup {
        let group = gio::SimpleActionGroup::new();
        let targets: Rc<Targets> = Rc::new(Box::new(targets));
        let album: Rc<dyn Fn() -> Option<i64>> = Rc::new(album);
        let add = |name: &str, f: Action| {
            let action = gio::SimpleAction::new(name, None);
            let (weak, targets) = (Rc::downgrade(self), targets.clone());
            action.connect_activate(move |_, _| {
                let Some(o) = weak.upgrade() else { return };
                let t = targets();
                if t.is_empty() {
                    o.tell("Choose a picture first");
                    return;
                }
                f(&o, t);
            });
            group.add_action(&action);
        };
        for n in 0..=5u8 {
            add(
                &format!("rate-{n}"),
                Box::new(move |o, t| {
                    let before: Vec<(PathBuf, u8)> = t
                        .iter()
                        .filter_map(|p| library::marks(&o.conn, p).ok().flatten().map(|m| (p.clone(), m.rating)))
                        .filter(|(_, r)| *r != n)
                        .collect();
                    let step = (!before.is_empty()).then_some(undo::Step::Rating(before));
                    let r = library::set_rating(&o.conn, &t, n);
                    o.report(r, &t, step, |k| match n {
                        0 => format!("Rating removed from {}", count(k)),
                        1 => format!("Rated 1 star: {}", count(k)),
                        _ => format!("Rated {n} stars: {}", count(k)),
                    });
                }),
            );
        }
        add(
            "favourite",
            Box::new(|o, t| {
                // All favourites already: un-favourite them; else make them all favourites.
                let all =
                    t.iter().all(|p| library::marks(&o.conn, p).ok().flatten().is_some_and(|m| m.favourite));
                let before: Vec<(PathBuf, bool)> = t
                    .iter()
                    .filter_map(|p| library::marks(&o.conn, p).ok().flatten().map(|m| (p.clone(), m.favourite)))
                    .filter(|(_, f)| *f == all)
                    .collect();
                let step = (!before.is_empty()).then_some(undo::Step::Favourite(before));
                let r = library::set_favourite(&o.conn, &t, !all);
                o.report(r, &t, step, |k| {
                    if all {
                        format!("No longer favourites: {}", count(k))
                    } else {
                        format!("Favourites: {}", count(k))
                    }
                });
            }),
        );
        add("tags", Box::new(|o, t| o.tags_dialog(t)));
        add("add-to-album", Box::new(|o, t| o.album_dialog(Plan { files: t, ..Plan::default() }, None)));
        let alb = album.clone();
        add(
            "remove-from-album",
            Box::new(move |o, t| {
                let Some(id) = alb() else { return };
                let places = library::album_places(&o.conn, id, &t).unwrap_or_default();
                let step = (!places.is_empty()).then_some(undo::Step::OutOfAlbum { album: id, places });
                let r = library::remove_from_album(&o.conn, id, &t);
                o.report(r, &t, step, |k| format!("Taken out of the album: {}", count(k)));
            }),
        );
        add("rename", Box::new(|o, t| o.rename_dialog(&t[0])));
        add("copy-to", Box::new(|o, t| o.copy_or_move(t, false)));
        add("move-to", Box::new(|o, t| o.copy_or_move(t, true)));
        add("trash", Box::new(|o, t| o.confirm_trash(t)));
        add("send-to", Box::new(|o, t| o.send_to(t)));
        add("turn-right", Box::new(|o, t| o.turn(t, 1, None)));
        add("turn-left", Box::new(|o, t| o.turn(t, 3, None)));
        // Undo needs no picture chosen: it takes back the latest change.
        let undo = gio::SimpleAction::new("undo", None);
        let weak = Rc::downgrade(self);
        undo.connect_activate(move |_, _| {
            if let Some(o) = weak.upgrade() {
                o.undo_last();
            }
        });
        group.add_action(&undo);
        if crate::settings::share_command().is_none() {
            if let Some(a) = group.lookup_action("send-to").and_downcast::<gio::SimpleAction>() {
                a.set_enabled(false);
            }
        }
        group
    }

    /// Puts pictures into an album by name (made if needed), asking what to do with pictures from
    /// outside the library unless `plan` says. `done` (from the command line or D-Bus) is told
    /// the end; without one, it's said in a toast.
    pub fn bring_in(self: &Rc<Self>, plan: Plan, done: Option<BringDone>) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let outcome = run_off_thread(plan.clone()).await;
            if let Some(o) = weak.upgrade() {
                o.settle(plan, outcome, done);
            }
        });
    }

    /// What came of running `plan`: done (the pages catch up), or a question first.
    pub fn settle(self: &Rc<Self>, plan: Plan, outcome: Result<Outcome, String>, done: Option<BringDone>) {
        match &outcome {
            Ok(Outcome::Ask { outside, folder }) => {
                return self.ask_how(plan, outside.clone(), folder.clone(), done);
            }
            Ok(Outcome::Done { roots_added, album_id, new, made, .. }) => {
                if !roots_added.is_empty() {
                    self.changed(Change::Roots(roots_added.clone()));
                }
                self.changed(Change::Marks);
                if done.is_none() && !new.is_empty() {
                    let step = undo::Step::IntoAlbum { album: *album_id, paths: new.clone(), made: *made };
                    if let Ok((text, _)) = answer(&plan, outcome) {
                        self.tell_done(&text, step);
                    }
                    return;
                }
            }
            Err(_) => {}
        }
        match (done, answer(&plan, outcome)) {
            (Some(d), r) => d(r),
            (None, Ok((text, _)) | Err(text)) => self.tell(&text),
        }
    }
}
