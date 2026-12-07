//! Organising: rating, favourites, tags, albums, and the file actions (copy, move, rename,
//! trash). Both pages use it, each on its own pictures: the grid's selection, the viewer's picture.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use rusqlite::Connection;

use crate::bring::{self, How, Outcome, Plan};
use crate::library;

/// Told how bringing pictures into an album ended: what to say, or why it didn't happen.
pub type BringDone = Box<dyn FnOnce(Result<(String, usize), String>)>;

/// What changed, for the pages to catch up.
pub enum Change {
    /// Ratings, favourites, tags or albums.
    Marks,
    /// Files Snaps moved or renamed (from, to), and those it put in the trash.
    Files { moved: Vec<(PathBuf, PathBuf)>, removed: Vec<PathBuf> },
    /// Folders added to the library (to bring pictures into an album).
    Roots(Vec<PathBuf>),
}

/// Keys for the picture actions, on both pages (`pic.*`).
pub const KEYS: &[(&str, &str)] = &[
    ("pic.rate-0", "<Ctrl>0"),
    ("pic.rate-1", "<Ctrl>1"),
    ("pic.rate-2", "<Ctrl>2"),
    ("pic.rate-3", "<Ctrl>3"),
    ("pic.rate-4", "<Ctrl>4"),
    ("pic.rate-5", "<Ctrl>5"),
    ("pic.favourite", "<Ctrl>d"),
    ("pic.tags", "<Ctrl>t"),
    ("pic.add-to-album", "<Ctrl>l"),
    ("pic.rename", "F2"),
    ("pic.copy-to", "<Ctrl><Shift>c"),
    ("pic.move-to", "<Ctrl><Shift>m"),
    ("pic.trash", "Delete"),
];

/// A controller that makes `keys` work while the focus is inside the widget it is added to.
pub fn shortcuts<'a>(keys: impl IntoIterator<Item = (&'a str, &'a str)>) -> gtk::ShortcutController {
    let c = gtk::ShortcutController::new();
    for (action, key) in keys {
        if let Some(trigger) = gtk::ShortcutTrigger::parse_string(key) {
            c.add_shortcut(gtk::Shortcut::new(Some(trigger), Some(gtk::NamedAction::new(action))));
        }
    }
    c
}

/// The picture menu's items (`pic.*`), for a page's menu.
pub fn picture_menu(in_album: bool) -> gio::Menu {
    let menu = gio::Menu::new();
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
    files.append(Some("Copy to Folder…"), Some("pic.copy-to"));
    files.append(Some("Move to Folder…"), Some("pic.move-to"));
    files.append(Some("Rename…"), Some("pic.rename"));
    files.append(Some("Move to Trash"), Some("pic.trash"));
    menu.append_section(None, &files);
    menu
}

type Targets = Box<dyn Fn() -> Vec<PathBuf>>;
type Listener = Box<dyn Fn(&Change)>;
type Action = Box<dyn Fn(&Rc<Organiser>, Vec<PathBuf>)>;
type Refill = Rc<RefCell<Option<Box<dyn Fn()>>>>;

pub struct Organiser {
    conn: Rc<Connection>,
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    listeners: RefCell<Vec<Listener>>,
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

    /// Says something: a toast on screen, and the same words to a screen reader.
    pub fn tell(&self, text: &str) {
        self.toasts.add_toast(adw::Toast::builder().title(glib::markup_escape_text(text)).timeout(3).build());
        self.window.upcast_ref::<gtk::Widget>().announce(text, gtk::AccessibleAnnouncementPriority::Medium);
    }

    fn report(&self, what: rusqlite::Result<usize>, done: impl FnOnce(usize) -> String) {
        match what {
            Ok(0) => self.tell("These pictures aren't in the library: add their folder first"),
            Ok(n) => {
                self.tell(&done(n));
                self.changed(Change::Marks);
            }
            Err(e) => self.tell(&format!("Couldn't save that: {e}")),
        }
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
                    let r = library::set_rating(&o.conn, &t, n);
                    o.report(r, |k| match n {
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
                let r = library::set_favourite(&o.conn, &t, !all);
                o.report(r, |k| {
                    if all {
                        format!("No longer favourites: {}", count(k))
                    } else {
                        format!("Favourites: {}", count(k))
                    }
                });
            }),
        );
        add("tags", Box::new(|o, t| o.tags_dialog(t)));
        add("add-to-album", Box::new(|o, t| o.album_dialog(t)));
        let alb = album.clone();
        add(
            "remove-from-album",
            Box::new(move |o, t| {
                let Some(id) = alb() else { return };
                let r = library::remove_from_album(&o.conn, id, &t);
                o.report(r, |k| format!("Taken out of the album: {}", count(k)));
            }),
        );
        add("rename", Box::new(|o, t| o.rename_dialog(&t[0])));
        add("copy-to", Box::new(|o, t| o.copy_or_move(t, false)));
        add("move-to", Box::new(|o, t| o.copy_or_move(t, true)));
        add("trash", Box::new(|o, t| o.confirm_trash(t)));
        group
    }

    // --- tags ----------------------------------------------------------------------------

    fn tags_dialog(self: &Rc<Self>, targets: Vec<PathBuf>) {
        let title = if targets.len() == 1 {
            format!("Tags of “{}”", name_of(&targets[0]))
        } else {
            format!("Tags of {}", count(targets.len()))
        };
        let dialog = adw::Dialog::builder().title(&title).content_width(420).build();
        let entry = adw::EntryRow::builder().title("New tag").show_apply_button(true).build();
        let on = adw::PreferencesGroup::builder().title("Tags").build();
        let other = adw::PreferencesGroup::builder()
            .title("Other tags")
            .description("Used on other pictures")
            .build();
        let page = adw::PreferencesPage::new();
        let add_group = adw::PreferencesGroup::new();
        add_group.add(&entry);
        page.add(&add_group);
        page.add(&on);
        page.add(&other);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&page));
        dialog.set_child(Some(&toolbar));

        // Lists rebuilt after every change.
        let rows: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::default();
        let fill: Refill = Rc::default();
        let (weak, f2, targets2) = (Rc::downgrade(self), fill.clone(), targets.clone());
        *fill.borrow_mut() = Some(Box::new(move || {
            let Some(o) = weak.upgrade() else { return };
            for r in rows.borrow_mut().drain(..) {
                if let Some(g) =
                    r.ancestor(adw::PreferencesGroup::static_type()).and_downcast::<adw::PreferencesGroup>()
                {
                    g.remove(&r);
                }
            }
            let mine = library::tags_of(&o.conn, &targets2).unwrap_or_default();
            let n = targets2.len();
            for (tag, k) in &mine {
                let row = adw::ActionRow::builder().title(glib::markup_escape_text(tag)).build();
                if *k < n {
                    row.set_subtitle(&format!("On {k} of {n}"));
                }
                let b = gtk::Button::builder()
                    .icon_name("list-remove-symbolic")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build();
                b.set_tooltip_text(Some(&format!("Remove “{tag}”")));
                b.update_property(&[gtk::accessible::Property::Label(&format!("Remove tag {tag}"))]);
                let (w, f, t, tag) = (Rc::downgrade(&o), f2.clone(), targets2.clone(), tag.clone());
                b.connect_clicked(move |_| {
                    if let Some(o) = w.upgrade() {
                        let r = library::remove_tag(&o.conn, &t, &tag);
                        o.report(r, |_| format!("Tag “{tag}” removed"));
                        if let Some(f) = f.borrow().as_ref() {
                            f();
                        }
                    }
                });
                row.add_suffix(&b);
                on.add(&row);
                rows.borrow_mut().push(row);
            }
            on.set_description(if mine.is_empty() { Some("None yet") } else { None });
            let others: Vec<library::Named> = library::tags(&o.conn)
                .unwrap_or_default()
                .into_iter()
                .filter(|t| !mine.iter().any(|(m, k)| m == &t.name && *k == n))
                .take(40)
                .collect();
            other.set_visible(!others.is_empty());
            for t in others {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&t.name))
                    .activatable(true)
                    .build();
                let b = gtk::Button::builder()
                    .icon_name("list-add-symbolic")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build();
                b.set_tooltip_text(Some(&format!("Add “{}”", t.name)));
                b.update_property(&[gtk::accessible::Property::Label(&format!("Add tag {}", t.name))]);
                row.add_suffix(&b);
                row.set_activatable_widget(Some(&b));
                let (w, f, tg, name) = (Rc::downgrade(&o), f2.clone(), targets2.clone(), t.name.clone());
                b.connect_clicked(move |_| {
                    if let Some(o) = w.upgrade() {
                        let r = library::add_tag(&o.conn, &tg, &name);
                        o.report(r, |k| format!("Tagged “{name}”: {}", count(k)));
                        if let Some(f) = f.borrow().as_ref() {
                            f();
                        }
                    }
                });
                other.add(&row);
                rows.borrow_mut().push(row);
            }
        }));
        if let Some(f) = fill.borrow().as_ref() {
            f();
        }
        let (weak, f) = (Rc::downgrade(self), fill.clone());
        entry.connect_apply(move |e| {
            let Some(o) = weak.upgrade() else { return };
            let text = e.text().to_string();
            if library::clean_name(&text).is_none() {
                return;
            }
            let r = library::add_tag(&o.conn, &targets, &text);
            o.report(r, |k| {
                format!("Tagged “{}”: {}", library::clean_name(&text).unwrap_or_default(), count(k))
            });
            e.set_text("");
            if let Some(f) = f.borrow().as_ref() {
                f();
            }
        });
        dialog.present(Some(&self.window));
        entry.grab_focus();
    }

    // --- albums --------------------------------------------------------------------------

    fn album_dialog(self: &Rc<Self>, targets: Vec<PathBuf>) {
        let dialog = adw::Dialog::builder()
            .title(format!("Add {} to an Album", count(targets.len())))
            .content_width(420)
            .build();
        let entry = adw::EntryRow::builder().title("New album").show_apply_button(true).build();
        let page = adw::PreferencesPage::new();
        let new_group = adw::PreferencesGroup::new();
        new_group.add(&entry);
        page.add(&new_group);
        let list = adw::PreferencesGroup::builder().title("Albums").build();
        let albums = library::albums(&self.conn).unwrap_or_default();
        if albums.is_empty() {
            list.set_description(Some("None yet: name a new one above"));
        }
        for a in albums {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&a.name))
                .subtitle(count(a.count))
                .activatable(true)
                .build();
            let (weak, d, t) = (Rc::downgrade(self), dialog.clone(), targets.clone());
            row.connect_activated(move |_| {
                if let Some(o) = weak.upgrade() {
                    d.close();
                    o.bring_in(Plan { album: a.name.clone(), files: t.clone(), how: None, to: None }, None);
                }
            });
            list.add(&row);
        }
        page.add(&list);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&page));
        dialog.set_child(Some(&toolbar));
        let (weak, d) = (Rc::downgrade(self), dialog.clone());
        entry.connect_apply(move |e| {
            let Some(o) = weak.upgrade() else { return };
            let name = e.text().to_string();
            match library::album_named(&o.conn, &name) {
                _ if library::clean_name(&name).is_none() => o.tell("An album needs a name"),
                Ok(Some(_)) => o.tell("An album has that name already: pick it from the list"),
                Ok(None) => {
                    d.close();
                    o.bring_in(Plan { album: name, files: targets.clone(), how: None, to: None }, None);
                }
                Err(e) => o.tell(&format!("Couldn't make the album: {e}")),
            }
        });
        dialog.present(Some(&self.window));
        entry.grab_focus();
    }

    /// Puts pictures into an album by name (made if needed), asking what to do with pictures from
    /// outside the library unless `plan` says. The work runs off the main thread, on its own
    /// connection. `done` (from the command line or D-Bus) is told the end; without one, it's
    /// said in a toast.
    pub fn bring_in(self: &Rc<Self>, plan: Plan, done: Option<BringDone>) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let given = plan.files.len();
            let p = plan.clone();
            let r = gio::spawn_blocking(move || {
                let mut conn =
                    library::open(&library::default_path()).map_err(|e| format!("The library: {e}"))?;
                bring::run(&mut conn, &p)
            })
            .await
            .unwrap_or_else(|_| Err("Snaps stumbled".into()));
            let Some(o) = weak.upgrade() else { return };
            let finish = |done: Option<BringDone>, r: Result<(String, usize), String>| match done {
                Some(d) => d(r),
                None => match r {
                    Ok((text, _)) => o.tell(&text),
                    Err(e) => o.tell(&e),
                },
            };
            match r {
                Ok(Outcome::Done { album, added, roots_added }) => {
                    if !roots_added.is_empty() {
                        o.changed(Change::Roots(roots_added));
                    }
                    o.changed(Change::Marks);
                    finish(done, Ok((bring::done_text(&album, added, given), added)));
                }
                Ok(Outcome::Ask { outside, folder }) => o.ask_how(plan, outside, folder, done),
                Err(e) => finish(done, Err(e)),
            }
        });
    }

    /// Pictures from outside the library: copy or move them into a library folder (which can be
    /// changed), or add their folders.
    fn ask_how(
        self: &Rc<Self>,
        plan: Plan,
        outside: Vec<PathBuf>,
        folder: Option<PathBuf>,
        done: Option<BringDone>,
    ) {
        let heading = if outside.len() == 1 {
            format!("“{}” isn't in your library", name_of(&outside[0]))
        } else {
            format!("{} aren't in your library", count(outside.len()))
        };
        let album = library::clean_name(&plan.album).unwrap_or_default();
        let body = format!(
            "The album “{album}” holds only pictures from your library. Copy or move {} into a library folder, or add the folder {} in to the library.",
            if outside.len() == 1 { "it" } else { "them" },
            if outside.len() == 1 { "it's" } else { "they're" },
        );
        let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
        let folder = Rc::new(RefCell::new(folder));
        let row = adw::ActionRow::builder().title("Into").build();
        let shown = |f: &Option<PathBuf>| match f {
            Some(f) => f.display().to_string(),
            None => "No library folder yet: add one first".into(),
        };
        row.set_subtitle(&glib::markup_escape_text(&shown(&folder.borrow())));
        let change = gtk::Button::builder().label("Change…").valign(gtk::Align::Center).build();
        change.update_property(&[gtk::accessible::Property::Label("Change the folder")]);
        row.add_suffix(&change);
        let list = gtk::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk::SelectionMode::None)
            .build();
        list.append(&row);
        dialog.set_extra_child(Some(&list));
        let dirs = outside.iter().filter_map(|f| f.parent()).collect::<std::collections::HashSet<_>>().len();
        dialog.add_responses(&[
            ("cancel", "Cancel"),
            ("add-folder", if dirs == 1 { "Add Its Folder" } else { "Add Their Folders" }),
            ("move", "Move"),
            ("copy", "Copy"),
        ]);
        dialog.set_response_appearance("copy", adw::ResponseAppearance::Suggested);
        let default = match plan.how {
            Some(How::Move) => "move",
            Some(How::AddFolder) => "add-folder",
            _ => "copy",
        };
        dialog.set_default_response(Some(default));
        dialog.set_close_response("cancel");
        let enable = {
            let d = dialog.clone();
            move |on: bool| {
                d.set_response_enabled("copy", on);
                d.set_response_enabled("move", on);
            }
        };
        enable(folder.borrow().is_some());
        {
            let (weak, folder, row, enable) =
                (Rc::downgrade(self), folder.clone(), row.clone(), enable.clone());
            change.connect_clicked(move |b| {
                let Some(o) = weak.upgrade() else { return };
                let picker = gtk::FileDialog::builder()
                    .title("Copy or Move Into")
                    .accept_label("Choose")
                    .modal(true)
                    .build();
                if let Some(f) = folder.borrow().as_ref() {
                    picker.set_initial_folder(Some(&gio::File::for_path(f)));
                }
                let (folder, row, enable) = (folder.clone(), row.clone(), enable.clone());
                let parent =
                    b.root().and_downcast::<gtk::Window>().unwrap_or_else(|| o.window.clone().upcast());
                glib::spawn_future_local(async move {
                    let Some(dest) =
                        picker.select_folder_future(Some(&parent)).await.ok().and_then(|f| f.path())
                    else {
                        return;
                    };
                    if !library::in_library(&o.conn, &dest).unwrap_or(false) {
                        o.tell(&format!(
                            "“{}” isn't in the library: pick one of its folders",
                            name_of(&dest)
                        ));
                        return;
                    }
                    row.set_subtitle(&glib::markup_escape_text(&dest.display().to_string()));
                    *folder.borrow_mut() = Some(dest);
                    enable(true);
                });
            });
        }
        // `done` is used once, by whichever response comes.
        let done = Rc::new(RefCell::new(done));
        let weak = Rc::downgrade(self);
        dialog.connect_response(None, move |_, r| {
            let Some(o) = weak.upgrade() else { return };
            let done = done.borrow_mut().take();
            let how = match r {
                "copy" => How::Copy,
                "move" => How::Move,
                "add-folder" => How::AddFolder,
                _ => {
                    if let Some(d) = done {
                        d(Err("Cancelled: nothing was added".into()));
                    }
                    return;
                }
            };
            let to = if how == How::AddFolder { None } else { folder.borrow().clone() };
            o.bring_in(Plan { how: Some(how), to, ..plan.clone() }, done);
        });
        dialog.present(Some(&self.window));
    }

    /// Asks for a name, then calls `done` with it (cleaned up). For new and renamed albums.
    pub fn ask_name(&self, heading: &str, button: &str, start: &str, done: impl Fn(String) + 'static) {
        let dialog = adw::AlertDialog::new(Some(heading), None);
        let entry = gtk::Entry::builder().text(start).activates_default(true).build();
        entry.update_property(&[gtk::accessible::Property::Label("Name")]);
        dialog.set_extra_child(Some(&entry));
        dialog.add_responses(&[("cancel", "Cancel"), ("ok", button)]);
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("ok"));
        dialog.set_close_response("cancel");
        let e = entry.clone();
        dialog.connect_response(None, move |_, r| {
            if r == "ok" {
                if let Some(name) = library::clean_name(&e.text()) {
                    done(name);
                }
            }
        });
        dialog.present(Some(&self.window));
        entry.grab_focus();
    }

    // --- files ---------------------------------------------------------------------------

    fn rename_dialog(self: &Rc<Self>, path: &Path) {
        let path = path.to_path_buf();
        let weak = Rc::downgrade(self);
        let old = name_of(&path);
        self.ask_name(&format!("Rename “{old}”"), "Rename", &old, move |name| {
            let Some(o) = weak.upgrade() else { return };
            if name.contains('/') || name == "." || name == ".." {
                o.tell("A name can't hold “/”");
                return;
            }
            let to = path.with_file_name(&name);
            if to == path {
                return;
            }
            if to.exists() {
                o.tell(&format!("“{name}” is there already"));
                return;
            }
            match std::fs::rename(&path, &to) {
                Ok(()) => {
                    let _ = library::moved(&o.conn, &path, &to);
                    o.tell(&format!("Renamed to “{name}”"));
                    o.changed(Change::Files { moved: vec![(path.clone(), to)], removed: vec![] });
                }
                Err(e) => o.tell(&format!("Couldn't rename it: {e}")),
            }
        });
    }

    fn copy_or_move(self: &Rc<Self>, targets: Vec<PathBuf>, moving: bool) {
        let what = count(targets.len());
        let dialog = gtk::FileDialog::builder()
            .title(if moving { format!("Move {what} to…") } else { format!("Copy {what} to…") })
            .accept_label(if moving { "Move Here" } else { "Copy Here" })
            .modal(true)
            .build();
        if let Some(dir) = targets[0].parent() {
            dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(o) = weak.upgrade() else { return };
            let Some(dest) = dialog.select_folder_future(Some(&o.window)).await.ok().and_then(|f| f.path())
            else {
                return;
            };
            let jobs = targets.clone();
            let d = dest.clone();
            let results = gio::spawn_blocking(move || {
                jobs.into_iter()
                    .map(|from| {
                        let to = d.join(from.file_name().unwrap_or_default());
                        let r = if to.exists() {
                            Err(format!("“{}” is there already", name_of(&to)))
                        } else if moving {
                            std::fs::rename(&from, &to)
                                .or_else(|_| {
                                    std::fs::copy(&from, &to).and_then(|_| std::fs::remove_file(&from))
                                })
                                .map_err(|e| e.to_string())
                        } else {
                            std::fs::copy(&from, &to).map(|_| ()).map_err(|e| e.to_string())
                        };
                        (from, to, r)
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let roots = library::roots(&o.conn).unwrap_or_default();
            let mut moved = vec![];
            let mut errors = vec![];
            for (from, to, r) in results {
                match r {
                    Ok(()) if moving => {
                        if roots.iter().any(|r| to.starts_with(r)) {
                            let _ = library::moved(&o.conn, &from, &to);
                        } else {
                            // Out of the library: its marks are kept a while, in case it comes back.
                            let _ = library::mark_missing(&o.conn, std::slice::from_ref(&from));
                        }
                        moved.push((from, to));
                    }
                    Ok(()) => moved.push((from, to)),
                    Err(e) => errors.push(e),
                }
            }
            let folder = name_of(&dest);
            let done = moved.len();
            if let Some(e) = errors.first() {
                o.tell(&format!("{} of {} done; {e}", done, done + errors.len()));
            } else {
                o.tell(&format!(
                    "{} {} “{folder}”",
                    count(done),
                    if moving { "moved to" } else { "copied to" }
                ));
            }
            if moving {
                o.changed(Change::Files { moved, removed: vec![] });
            }
        });
    }

    fn confirm_trash(self: &Rc<Self>, targets: Vec<PathBuf>) {
        let heading = if targets.len() == 1 {
            format!("Move “{}” to the trash?", name_of(&targets[0]))
        } else {
            format!("Move {} to the trash?", count(targets.len()))
        };
        let body = if targets.len() == 1 {
            "You can get it back from the trash."
        } else {
            "You can get them back from the trash."
        };
        let dialog = adw::AlertDialog::new(Some(&heading), Some(body));
        dialog.add_responses(&[("cancel", "Cancel"), ("trash", "Move to Trash")]);
        dialog.set_response_appearance("trash", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("trash"));
        dialog.set_close_response("cancel");
        let weak = Rc::downgrade(self);
        dialog.connect_response(None, move |_, r| {
            let Some(o) = weak.upgrade().filter(|_| r == "trash") else { return };
            let targets = targets.clone();
            glib::spawn_future_local(async move {
                let mut removed = vec![];
                let mut error = None;
                for p in targets {
                    match gio::File::for_path(&p).trash_future(glib::Priority::DEFAULT).await {
                        Ok(()) => removed.push(p),
                        Err(e) => error = Some(e.to_string()),
                    }
                }
                let _ = library::mark_missing(&o.conn, &removed);
                match error {
                    Some(e) => o.tell(&format!("{} in the trash; {e}", count(removed.len()))),
                    None => o.tell(&format!("{} in the trash", count(removed.len()))),
                }
                o.changed(Change::Files { moved: vec![], removed });
            });
        });
        dialog.present(Some(&self.window));
    }
}
