//! Organising: rating, favourites, tags, albums, and the file actions (copy, move, rename,
//! trash). Both pages use it, each on its own pictures: the grid's selection, the viewer's picture.

mod albums;
#[cfg(test)]
mod copy_tests;
mod damaged;
mod editing;
mod files;
#[cfg(test)]
pub use files::TRASH_TAKES;
mod naming;
mod send;
mod sidecars;
mod tags;
mod turning;
mod undo;
mod work;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use rusqlite::Connection;

use crate::fsx::{self, name_of};
use crate::library;
use crate::library::add_to_album::{self, AlbumChoice, Outcome, Plan};
use crate::turn_log::{TurnLog, Turns};
use crate::ui;

pub use editing::can_edit;

/// Told how putting pictures into an album ended: what to say, or why it didn't happen.
pub type AddDone = Box<dyn FnOnce(Result<(String, usize), String>)>;

/// Runs `plan` off the main thread, on a connection of its own. Errors are sentences for the user.
pub async fn run_off_thread(plan: Plan) -> Result<Outcome, String> {
    gio::spawn_blocking(move || add_to_album::run_in_default_library(&plan).map_err(|e| e.to_string()))
        .await
        .unwrap_or_else(|_| Err(t!("error.stumbled")))
}

/// The answer to give for an outcome: what was done, and how many pictures were added.
pub fn answer(plan: &Plan, outcome: Result<Outcome, String>) -> Result<(String, usize), String> {
    match outcome? {
        Outcome::Done { album, added, .. } => {
            Ok((add_to_album::done_text(&album, added, plan.files.len()), added))
        }
        Outcome::Temporary(_) => Err(t!("albums.has_to_ask")),
    }
}

/// What changed, for the pages to catch up.
pub enum Change {
    /// Ratings, favourites, tags or albums.
    Marks,
    /// Files Apertiph moved or renamed (from, to), and those it put in the trash.
    Files { moved: Vec<(PathBuf, PathBuf)>, removed: Vec<PathBuf> },
    /// The pictures the user deleted (now in the trash): all of those asked for.
    Deleted(Vec<PathBuf>),
    /// Undo took a change of these pictures back, moving files (from, to) if that was it, or taking
    /// them out of the trash.
    Undone { moved: Vec<(PathBuf, PathBuf)>, paths: Vec<PathBuf>, from_trash: bool },
    /// Another library took the place of the one there was: a backup, or an empty one.
    Library,
    /// Pictures outside the library's folders may have got entries: the scanner watches them.
    Outside,
    /// Files turned `by` quarter turns clockwise (`done`), or not (`failed`). `viewer`: the
    /// viewer asked, for the picture it showed as its `viewer`th (it has turned it on screen).
    /// `after`: the turns each of `done` has had then (see `turn_log`).
    Turned { done: Vec<PathBuf>, after: Vec<Turns>, failed: Vec<PathBuf>, by: u32, viewer: Option<u64> },
    /// A picture's quick edits.
    Edited(PathBuf),
}

/// What the picture menu is for: only what can be done shows in it.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct MenuFor {
    /// In an album: Remove from This Album.
    pub in_album: bool,
    /// More than one picture.
    pub many: bool,
    /// Their files are missing: nothing can be done with those, but one can be found (Find File).
    pub missing: bool,
    /// A picture that can be shown: Rotate.
    pub rotate: bool,
    /// One picture, not animated: Edit.
    pub edit: bool,
    /// A picture lacks its file ending: Repair File Name.
    pub misnamed: bool,
}

/// The picture menu's items (`pic.*`), for a page's menu. The page that gives `albums`, those to go to from
/// the picture, has the action for them (`library.go-to-album`).
pub fn picture_menu(what: MenuFor, albums: &[library::ListedAlbum]) -> gio::Menu {
    let MenuFor { in_album, many, missing, rotate, edit, misnamed } = what;
    let n = if many { 2 } else { 1 };
    let menu = gio::Menu::new();
    if missing && !many {
        let section = gio::Menu::new();
        section.append(Some(&t!("menu.find_file")), Some("pic.find-file"));
        menu.append_section(None, &section);
    }
    if edit {
        let section = gio::Menu::new();
        section.append(Some(&t!("menu.edit")), Some("pic.edit"));
        menu.append_section(None, &section);
    }
    if rotate {
        let turn = gio::Menu::new();
        turn.append(Some(&t!("menu.rotate_right")), Some("pic.turn-right"));
        turn.append(Some(&t!("menu.rotate_left")), Some("pic.turn-left"));
        menu.append_section(None, &turn);
    }
    let rate = gio::Menu::new();
    for n in 0..=5u8 {
        let label = if n == 0 { t!("menu.no_rating") } else { tn!("menu.stars", n) };
        rate.append(Some(&label), Some(&format!("pic.rate-{n}")));
    }
    let marks = gio::Menu::new();
    marks.append_submenu(Some(&t!("menu.rating")), &rate);
    marks.append(Some(&t!("menu.favourite")), Some("pic.favourite"));
    marks.append(Some(&t!("menu.tags")), Some("pic.tags"));
    marks.append(Some(&t!("menu.add_to_album")), Some("pic.add-to-album"));
    if in_album {
        marks.append(Some(&t!("menu.remove_from_album")), Some("pic.remove-from-album"));
    }
    if !albums.is_empty() {
        let go_to = gio::Menu::new();
        for a in albums {
            let item = gio::MenuItem::new(Some(&a.way().replace('_', "__")), None);
            item.set_action_and_target_value(Some("library.go-to-album"), Some(&a.id.to_variant()));
            go_to.append_item(&item);
        }
        marks.append_submenu(Some(&t!("menu.go_to_album")), &go_to);
    }
    menu.append_section(None, &marks);
    if missing {
        return menu;
    }
    let files = gio::Menu::new();
    if crate::settings::share_command().is_some() {
        files.append(Some(&t!("menu.send_to")), Some("pic.send-to"));
    }
    files.append(Some(&tn!("menu.copy_to", n)), Some("pic.copy-to"));
    files.append(Some(&tn!("menu.move_to", n)), Some("pic.move-to"));
    files.append(Some(&tn!("menu.rename", n)), Some("pic.rename"));
    files.append(Some(&t!("menu.export_pictures")), Some("pic.export"));
    if misnamed {
        files.append(Some(&t!("menu.repair_name")), Some("pic.repair-names"));
    }
    files.append(Some(&tn!("menu.trash", n)), Some("pic.trash"));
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
    // At once: the next key pressed is for the menu.
    popover.popup();
    // GTK puts the lines between the sections in an idle moment of its own: without this the menu keeps
    // the height it has without them, and its last item is out of sight.
    let weak = popover.downgrade();
    glib::idle_add_local_once(move || {
        if let Some(p) = weak.upgrade().filter(|p| p.parent().is_some() && p.is_visible()) {
            p.queue_resize();
            p.present();
        }
    });
    popover
}

/// How many pictures `any_misnamed` looks at.
pub const LOOKED_AT: usize = 200;

/// Whether any of these pictures lacks its file ending (the first `LOOKED_AT` looked at).
pub fn any_misnamed(paths: &[PathBuf]) -> bool {
    paths.iter().take(LOOKED_AT).any(|p| crate::folder::repaired_name(p).is_some())
}

/// The menu's Open items, for both pages' menus.
pub fn open_menu() -> gio::Menu {
    let open = gio::Menu::new();
    open.append(Some(&t!("menu.open_picture")), Some("win.open"));
    open.append(Some(&t!("menu.open_folder")), Some("win.open-folder"));
    open
}

/// The pictures an action is for, or what to say instead of doing it.
pub type Targets = Result<Vec<PathBuf>, String>;
type Listener = Box<dyn Fn(&Change)>;
type ToastFn = Box<dyn Fn(bool)>;
type Action = Box<dyn Fn(&Rc<Organiser>, Vec<PathBuf>)>;
type Refill = Rc<RefCell<Option<Box<dyn Fn()>>>>;

pub struct Organiser {
    /// Only for reading; what changes the library goes through `write`.
    conn: Rc<Connection>,
    writer: library::Writer,
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    listeners: RefCell<Vec<Listener>>,
    /// The files turned while Apertiph runs, for those who read them meanwhile.
    pub turn_log: TurnLog,
    /// What was done, for Undo.
    history: undo::History,
    /// The toasts shown or waiting, and who wants to know when there are some (the viewer's bar
    /// makes room for them).
    toasts_up: Rc<RefCell<Vec<adw::Toast>>>,
    on_toasts: Rc<RefCell<Vec<ToastFn>>>,
    editing: editing::Editing,
    damaged: damaged::Damaged,
    /// The change that the latest toast is about, if it is about one.
    told_of: Cell<Option<undo::ChangeId>>,
    /// Sidecars that wait until the library knows their files' new names.
    sidecars_due: RefCell<std::collections::HashSet<(i64, sidecars::Sidecar)>>,
    /// Pieces of work going on, and whether the window was closed during one (see `work`).
    working: Cell<usize>,
    closed: Cell<bool>,
}

fn count(n: usize) -> String {
    tn!("count.pictures", n)
}

/// The pictures an action was done to: one by its name, more by their number (`n`).
fn which(paths: &[PathBuf], n: usize) -> String {
    match paths {
        [one] => t!("count.named", name = name_of(one)),
        _ => count(n),
    }
}

/// A toast saying `text`, as it is (no markup: a screen reader would read `&apos;` aloud).
fn toast(text: &str) -> adw::builders::ToastBuilder {
    adw::Toast::builder().use_markup(false).title(text)
}

/// For what the library is told of files that were moved or removed: if that fails, the next scan finds
/// out by itself, so only the log says it.
pub fn log_if_failed<T>(change: rusqlite::Result<T>) {
    if let Err(e) = change {
        glib::g_warning!("apertiph", "the library wasn't brought up to date: {e}");
    }
}

impl Organiser {
    pub fn new(
        conn: Rc<Connection>,
        writer: library::Writer,
        window: &adw::ApplicationWindow,
        toasts: &adw::ToastOverlay,
    ) -> Rc<Self> {
        Rc::new(Organiser {
            conn,
            writer,
            window: window.clone(),
            toasts: toasts.clone(),
            listeners: RefCell::default(),
            turn_log: TurnLog::default(),
            history: undo::History::default(),
            toasts_up: Rc::default(),
            on_toasts: Rc::default(),
            editing: editing::Editing::default(),
            damaged: damaged::Damaged::default(),
            told_of: Cell::new(None),
            sidecars_due: RefCell::default(),
            working: Cell::new(0),
            closed: Cell::new(false),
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

    /// A toast in place of those up: what was said before is old news. It is read out too
    /// (libadwaita does that: nothing more to announce).
    fn toast(&self, toast: adw::Toast) {
        // With the focus in one of those: it goes back to the page (see `Window::new`).
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        let page = self.toasts.child();
        if focus.is_some_and(|f| f.is_ancestor(&self.toasts) && !page.is_some_and(|p| f.is_ancestor(&p))) {
            gtk::prelude::GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
        }
        let before = self.toasts_up.borrow().clone();
        self.toast_after(toast);
        for t in before {
            t.dismiss();
        }
    }

    /// A toast once those up have gone: for what nobody asked for, so it doesn't take away an Undo.
    fn toast_after(&self, toast: adw::Toast) {
        self.told_of.set(None);
        let (up, on) = (self.toasts_up.clone(), self.on_toasts.clone());
        up.borrow_mut().push(toast.clone());
        if up.borrow().len() == 1 {
            on.borrow().iter().for_each(|f| f(true));
        }
        toast.connect_dismissed(move |t| {
            up.borrow_mut().retain(|u| u != t);
            if up.borrow().is_empty() {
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
        ui::announce(&self.window, text);
    }

    /// The same for what nobody asked for: after what is said already.
    pub fn tell_later(&self, text: &str) {
        self.toast_after(toast(text).timeout(5).build());
    }

    /// Says something in a toast (which a screen reader reads too).
    pub fn tell(&self, text: &str) {
        self.toast(toast(text).timeout(3).build());
        self.notify_if_hidden(text);
    }

    /// Changes the library, off the main thread, then does what comes `after` it here. Changes are
    /// made in the order they were asked for.
    pub fn write<T: Send + 'static>(
        self: &Rc<Self>,
        change: impl FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
        after: impl FnOnce(&Rc<Self>, rusqlite::Result<T>) + 'static,
    ) {
        self.run_to_end(|o| async move {
            let done = o.writer.run(change).await;
            after(&o, done);
        });
    }

    /// Says how a change of marks went: how many pictures it was for, and the step that goes on the
    /// Undo list (None: nothing really changed). Gives that step's id.
    fn report(
        self: &Rc<Self>,
        what: rusqlite::Result<(usize, Option<undo::Step>)>,
        done: impl FnOnce(usize) -> String,
    ) -> Option<undo::ChangeId> {
        let mut change = None;
        match what {
            Ok((0, _)) => self.tell(&t!("marks.not_in_library")),
            Ok((n, step)) => {
                change = self.finish(&done(n), step);
                self.changed(Change::Marks);
            }
            Err(e) => self.tell(&t!("marks.couldnt_save", error = e)),
        }
        change
    }

    /// The `pic` actions, acting on what `targets` gives at the time (and on the album
    /// `album` gives, for "Remove from This Album").
    pub fn actions(
        self: &Rc<Self>,
        targets: impl Fn() -> Targets + 'static,
        album: impl Fn() -> Option<i64> + 'static,
    ) -> gio::SimpleActionGroup {
        let group = gio::SimpleActionGroup::new();
        let targets: Rc<dyn Fn() -> Targets> = Rc::new(targets);
        let album: Rc<dyn Fn() -> Option<i64>> = Rc::new(album);
        let add = |name: &str, f: Action| {
            let targets = targets.clone();
            group.add_action(&ui::action_once(name, self, move |o| match targets() {
                Ok(t) if t.is_empty() => o.tell(&t!("marks.choose_first")),
                Ok(t) => f(o, t),
                Err(why) => o.tell(&why),
            }));
        };
        for n in 0..=5u8 {
            add(
                &format!("rate-{n}"),
                Box::new(move |o, t| {
                    let (paths, shown) = (t.clone(), t.clone());
                    let change = move |c: &Connection| {
                        let mut before = vec![];
                        for p in &paths {
                            before.extend(library::marks(c, p)?.map(|m| (p.clone(), m.rating)));
                        }
                        before.retain(|(_, r)| *r != n);
                        let step = (!before.is_empty()).then_some(undo::Step::Rating(before));
                        Ok((library::set_rating(c, &paths, n)?, step))
                    };
                    o.write_marks(t, change, move |o, r| {
                        o.report(r, |k| match n {
                            0 => t!("marks.rating_removed", pictures = which(&shown, k)),
                            _ => tn!("marks.rated", n, pictures = which(&shown, k)),
                        })
                    });
                }),
            );
        }
        add(
            "favourite",
            Box::new(|o, t| {
                let (paths, shown) = (t.clone(), t.clone());
                let change = move |c: &Connection| {
                    // All favourites already: un-favourite them; else make them all favourites.
                    let mut was = vec![];
                    for p in &paths {
                        was.extend(library::marks(c, p)?.map(|m| (p.clone(), m.favourite)));
                    }
                    let all = was.len() == paths.len() && was.iter().all(|(_, f)| *f);
                    was.retain(|(_, f)| *f == all);
                    let step = (!was.is_empty()).then_some(undo::Step::Favourite(was));
                    Ok((all, (library::set_favourite(c, &paths, !all)?, step)))
                };
                o.write_marks(t, change, move |o, r| {
                    let all = r.as_ref().is_ok_and(|(all, _)| *all);
                    o.report(r.map(|(_, done)| done), |k| {
                        if all {
                            t!("marks.no_longer_favourites", pictures = which(&shown, k))
                        } else {
                            t!("marks.favourites", pictures = which(&shown, k))
                        }
                    })
                });
            }),
        );
        add("tags", Box::new(|o, t| o.tags_dialog(t)));
        add("add-to-album", Box::new(|o, t| o.album_dialog(t, None)));
        let alb = album.clone();
        add(
            "remove-from-album",
            Box::new(move |o, t| {
                let Some(id) = alb() else { return };
                let paths = t.clone();
                let change = move |c: &Connection| {
                    let places = library::album_places(c, id, &paths)?;
                    library::remove_from_album(c, id, &paths)?;
                    let taken: HashSet<&PathBuf> = places.iter().map(|p| &p.path).collect();
                    let (n, further_down) = (taken.len(), places.iter().any(|p| p.album != id));
                    Ok((n, further_down, (n > 0).then_some(undo::Step::OutOfAlbums { album: id, places })))
                };
                o.write(change, move |o, r| {
                    let further_down = r.as_ref().is_ok_and(|r| r.1);
                    o.report(r.map(|(n, _, step)| (n, step)), |k| {
                        let pictures = which(&t, k);
                        match further_down {
                            true => t!("marks.taken_out_of_albums", pictures = pictures),
                            false => t!("marks.taken_out_of_album", pictures = pictures),
                        }
                    });
                });
            }),
        );
        add("find-file", Box::new(|o, t| o.find_file(&t[0])));
        // What is done with the files: those that are there.
        let with_files = |name: &str, f: Action| {
            let what = Box::new(move |o: &Rc<Organiser>, t: Vec<PathBuf>| {
                if let Some(there) = o.those_there(t) {
                    f(o, there);
                }
            });
            add(name, what);
        };
        with_files("rename", Box::new(|o, t| o.rename_dialog(t)));
        with_files("export", Box::new(|o, t| o.export_dialog(t)));
        with_files("repair-names", Box::new(|o, t| o.repair_names(t)));
        with_files("copy-to", Box::new(|o, t| o.copy_or_move(t, false)));
        with_files("move-to", Box::new(|o, t| o.copy_or_move(t, true)));
        with_files("trash", Box::new(|o, t| o.confirm_trash(t)));
        with_files("send-to", Box::new(|o, t| o.send_to(t)));
        with_files("turn-right", Box::new(|o, t| o.turn(t, 1, None)));
        with_files("turn-left", Box::new(|o, t| o.turn(t, 3, None)));
        with_files("edit", Box::new(|o, t| o.edit(t)));
        // Undo needs no picture chosen: it takes back the latest change.
        group.add_action(&ui::action_once("undo", self, |o| o.undo_last()));
        if crate::settings::share_command().is_none() {
            ui::enable(&group, "send-to", false);
        }
        group
    }

    /// Puts pictures into an album by name (made if needed); only entries, no file is touched. Those
    /// that won't last where they are: it asks where to save them first. `done` (from the command
    /// line or D-Bus) is told the end; without one, it's said in a toast.
    pub fn add_to_album(self: &Rc<Self>, plan: Plan, done: Option<AddDone>) {
        self.run_to_end(|o| async move {
            let outcome = run_off_thread(plan.clone()).await;
            o.settle(plan, outcome, done);
        });
    }

    /// What came of running `plan`: done (the pages catch up), or a question first.
    pub fn settle(self: &Rc<Self>, plan: Plan, outcome: Result<Outcome, String>, done: Option<AddDone>) {
        match &outcome {
            Ok(Outcome::Temporary(files)) => {
                self.window.present(); // (it may have been closed meanwhile)
                return self.ask_to_save(plan, files.clone(), done);
            }
            Ok(Outcome::Done { album_id, new, made, .. }) => {
                self.changed(Change::Outside);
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
