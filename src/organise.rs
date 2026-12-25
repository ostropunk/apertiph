//! Organising: rating, favourites, tags, albums, and the file actions (copy, move, rename,
//! trash). Both pages use it, each on its own pictures: the grid's selection, the viewer's picture.

mod albums;
mod files;
mod naming;
mod send;
mod tags;
mod turning;
mod undo;
mod work;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use rusqlite::Connection;

use crate::fsx::{self, name_of};
use crate::library;
use crate::library::bring::{self, How, Outcome, Plan};
use crate::ui;

/// Told how bringing pictures into an album ended: what to say, or why it didn't happen.
pub type BringDone = Box<dyn FnOnce(Result<(String, usize), String>)>;

/// Runs `plan` off the main thread, on a connection of its own. Errors are sentences for the user.
pub async fn run_off_thread(plan: Plan) -> Result<Outcome, String> {
    gio::spawn_blocking(move || bring::run_in_default_library(&plan).map_err(|e| e.to_string()))
        .await
        .unwrap_or_else(|_| Err(t!("error.stumbled")))
}

/// The answer to give for an outcome: what was done, and how many pictures were added.
pub fn answer(plan: &Plan, outcome: Result<Outcome, String>) -> Result<(String, usize), String> {
    match outcome? {
        Outcome::Done { album, added, originals_stay, .. } => {
            let text = bring::done_text(&album, added, plan.files.len());
            let text = match originals_stay {
                Some((n, e)) => tn!("files.originals_stay", n, text = text, error = e),
                None => text,
            };
            Ok((text, added))
        }
        Outcome::Ask { .. } => Err(t!("albums.has_to_ask")),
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
/// `misnamed`: a picture lacks its file ending (Repair File Name shows).
pub fn picture_menu(in_album: bool, rotate: bool, misnamed: bool) -> gio::Menu {
    let menu = gio::Menu::new();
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
    menu.append_section(None, &marks);
    let files = gio::Menu::new();
    if crate::settings::share_command().is_some() {
        files.append(Some(&t!("menu.send_to")), Some("pic.send-to"));
    }
    files.append(Some(&t!("menu.copy_to")), Some("pic.copy-to"));
    files.append(Some(&t!("menu.move_to")), Some("pic.move-to"));
    files.append(Some(&t!("menu.rename")), Some("pic.rename"));
    files.append(Some(&t!("menu.export_pictures")), Some("pic.export"));
    if misnamed {
        files.append(Some(&t!("menu.repair_name")), Some("pic.repair-names"));
    }
    files.append(Some(&t!("menu.trash")), Some("pic.trash"));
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

/// Whether any of these pictures lacks its file ending (the first 200 looked at).
pub fn any_misnamed(paths: &[PathBuf]) -> bool {
    paths.iter().take(200).any(|p| crate::folder::repaired_name(p).is_some())
}

/// The menu's Open items, for both pages' menus.
pub fn open_menu() -> gio::Menu {
    let open = gio::Menu::new();
    open.append(Some(&t!("menu.open_picture")), Some("win.open"));
    open.append(Some(&t!("menu.open_folder")), Some("win.open-folder"));
    open
}

type Targets = Box<dyn Fn() -> Vec<PathBuf>>;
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
    /// What was done, for Undo.
    history: undo::History,
    /// Toasts shown or waiting, and who wants to know when there are some (the viewer's bar
    /// makes room for them).
    toasts_up: Rc<Cell<usize>>,
    on_toasts: Rc<RefCell<Vec<ToastFn>>>,
    /// Pieces of work going on, and whether the window was closed during one (see `work`).
    working: Cell<usize>,
    closed: Cell<bool>,
}

fn count(n: usize) -> String {
    tn!("count.pictures", n)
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
            history: undo::History::default(),
            toasts_up: Rc::default(),
            on_toasts: Rc::default(),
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
        self.notify_if_hidden(text);
        self.window.upcast_ref::<gtk::Widget>().announce(text, gtk::AccessibleAnnouncementPriority::Medium);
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
    /// Undo list (None: nothing really changed).
    fn report(
        self: &Rc<Self>,
        what: rusqlite::Result<(usize, Option<undo::Step>)>,
        paths: &[PathBuf],
        done: impl FnOnce(usize) -> String,
    ) {
        match what {
            Ok((0, _)) => self.tell(&t!("marks.not_in_library")),
            Ok((n, step)) => {
                self.finish(&done(n), step);
                self.changed(Change::Marks);
                self.write_sidecars(paths);
            }
            Err(e) => self.tell(&t!("marks.couldnt_save", error = e)),
        }
    }

    /// With the setting on: the pictures' rating and tags into their XMP sidecars (off the main
    /// thread; only a failure is told).
    fn write_sidecars(self: &Rc<Self>, paths: &[PathBuf]) {
        if !crate::settings::sidecars() {
            return;
        }
        let marks: Vec<(PathBuf, u8, Vec<String>)> = paths
            .iter()
            .filter_map(|p| {
                library::marks(&self.conn, p).ok().flatten().map(|m| (p.clone(), m.rating, m.tags))
            })
            .collect();
        self.run_to_end(|o| async move {
            let failed = gio::spawn_blocking(move || {
                marks.iter().filter_map(|(p, r, t)| crate::xmp::write(p, *r, t).err()).collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let Some(e) = failed.first() else { return };
            let text = t!("marks.couldnt_write_sidecar", error = e);
            // Through `toast`, so the viewer's bar makes room for it too.
            o.toast(adw::Toast::builder().title(glib::markup_escape_text(&text)).timeout(5).build());
            o.announce(&text);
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
            let targets = targets.clone();
            group.add_action(&ui::action(name, self, move |o| {
                let t = targets();
                if t.is_empty() {
                    o.tell(&t!("marks.choose_first"));
                    return;
                }
                f(o, t);
            }));
        };
        for n in 0..=5u8 {
            add(
                &format!("rate-{n}"),
                Box::new(move |o, t| {
                    let paths = t.clone();
                    let change = move |c: &Connection| {
                        let mut before = vec![];
                        for p in &paths {
                            before.extend(library::marks(c, p)?.map(|m| (p.clone(), m.rating)));
                        }
                        before.retain(|(_, r)| *r != n);
                        let step = (!before.is_empty()).then_some(undo::Step::Rating(before));
                        Ok((library::set_rating(c, &paths, n)?, step))
                    };
                    o.write(change, move |o, r| {
                        o.report(r, &t, |k| match n {
                            0 => t!("marks.rating_removed", pictures = count(k)),
                            _ => tn!("marks.rated", n, pictures = count(k)),
                        })
                    });
                }),
            );
        }
        add(
            "favourite",
            Box::new(|o, t| {
                let paths = t.clone();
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
                o.write(change, move |o, r| {
                    let all = r.as_ref().is_ok_and(|(all, _)| *all);
                    o.report(r.map(|(_, done)| done), &t, |k| {
                        if all {
                            t!("marks.no_longer_favourites", pictures = count(k))
                        } else {
                            t!("marks.favourites", pictures = count(k))
                        }
                    })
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
                let paths = t.clone();
                let change = move |c: &Connection| {
                    let places = library::album_places(c, id, &paths)?;
                    let step = (!places.is_empty()).then_some(undo::Step::OutOfAlbum { album: id, places });
                    Ok((library::remove_from_album(c, id, &paths)?, step))
                };
                o.write(change, move |o, r| {
                    o.report(r, &t, |k| t!("marks.taken_out_of_album", pictures = count(k)))
                });
            }),
        );
        add("rename", Box::new(|o, t| o.rename_dialog(t)));
        add("export", Box::new(|o, t| o.export_dialog(t)));
        add("repair-names", Box::new(|o, t| o.repair_names(t)));
        add("copy-to", Box::new(|o, t| o.copy_or_move(t, false)));
        add("move-to", Box::new(|o, t| o.copy_or_move(t, true)));
        add("trash", Box::new(|o, t| o.confirm_trash(t)));
        add("send-to", Box::new(|o, t| o.send_to(t)));
        add("turn-right", Box::new(|o, t| o.turn(t, 1, None)));
        add("turn-left", Box::new(|o, t| o.turn(t, 3, None)));
        // Undo needs no picture chosen: it takes back the latest change.
        group.add_action(&ui::action("undo", self, |o| o.undo_last()));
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
        self.run_to_end(|o| async move {
            let outcome = run_off_thread(plan.clone()).await;
            o.settle(plan, outcome, done);
        });
    }

    /// What came of running `plan`: done (the pages catch up), or a question first.
    pub fn settle(self: &Rc<Self>, plan: Plan, outcome: Result<Outcome, String>, done: Option<BringDone>) {
        match &outcome {
            Ok(Outcome::Ask { outside, folder }) => {
                self.window.present(); // (it may have been closed meanwhile)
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
