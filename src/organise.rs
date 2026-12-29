//! Organising: rating, favourites, tags, albums, and the file actions (copy, move, rename,
//! trash). Both pages use it, each on its own pictures: the grid's selection, the viewer's picture.

mod albums;
#[cfg(test)]
mod copy_tests;
mod damaged;
mod editing;
mod files;
#[cfg(test)]
pub use files::TEST_TRASH_DELAY_MS;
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

use crate::ui;
use apertiph_core::commands::{self, CommandResult, add_to_album_answer};
use apertiph_core::fsx::{self, name_of};
use apertiph_core::library;
use apertiph_core::library::add_to_album::{self, AddToAlbumPlan, AddToAlbumResult, AlbumChoice};
use apertiph_core::turn_log::{TurnLog, Turns};

pub use editing::can_edit;

/// What `action` returns, or an error if it panics, as a decoder may on a damaged file. So the work with the other
/// files goes on, and what is done counts.
fn catch_panic<T>(action: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(action))
        .unwrap_or_else(|_| Err(t!("error.stumbled")))
}

/// Called once with the result of adding pictures to an album: the text for the user, or why it failed.
pub type AddToAlbumResultFn = Box<dyn FnOnce(CommandResult)>;

/// Adds the pictures of `plan` to its album, off the main thread, on a connection of its own. Errors are
/// sentences for the user.
pub async fn add_to_album_in_background(plan: AddToAlbumPlan) -> Result<AddToAlbumResult, String> {
    gio::spawn_blocking(move || commands::add_to_album(&plan))
        .await
        .unwrap_or_else(|_| Err(t!("error.stumbled")))
}

/// What changed. The pages listen for it and update what they show.
pub enum Change {
    /// Ratings, favourites, tags or albums.
    Marks,
    /// Files Apertiph moved or renamed (from, to), and those it put in the trash.
    Files { moved: Vec<(PathBuf, PathBuf)>, removed: Vec<PathBuf> },
    /// The user put these pictures in the trash, and it worked for every one. (If some failed, `Files` is
    /// sent instead.)
    Trashed(Vec<PathBuf>),
    /// Undo took back a change to these pictures. `moved`: the files it moved back (from, to).
    /// `is_from_trash`: it took the pictures out of the trash.
    Undone { moved: Vec<(PathBuf, PathBuf)>, pictures: Vec<PathBuf>, is_from_trash: bool },
    /// The library was replaced by a backup or by an empty one.
    LibraryReplaced,
    /// The library may have new entries for pictures outside its folders. The scanner must watch those too.
    OutsideEntriesAdded,
    /// Files were turned `quarter_turns` clockwise (`turned`), or couldn't be (`failed`). `turns_after`: how
    /// far each file in `turned` has been turned in all (see `turn_log`). `showing_id`: set if the viewer
    /// asked; the number the viewer had given to showing that picture. It has already turned the picture on
    /// screen.
    Turned {
        turned: Vec<PathBuf>,
        turns_after: Vec<Turns>,
        failed: Vec<PathBuf>,
        quarter_turns: u32,
        showing_id: Option<u64>,
    },
    /// A picture's quick edits.
    Edited(PathBuf),
}

/// What the picture menu needs to know about the chosen pictures. It shows only what can be done with them.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct PictureMenuContext {
    /// In an album: Remove from This Album.
    pub is_in_album: bool,
    /// More than one picture.
    pub has_many: bool,
    /// The files are missing, so there are no file actions. For a single picture there is Find File.
    pub is_missing: bool,
    /// A picture that can be shown: Rotate.
    pub can_turn: bool,
    /// One picture, not animated: Edit.
    pub can_edit: bool,
    /// A picture lacks its file ending: Repair File Name.
    pub has_misnamed: bool,
}

/// The picture menu (`pic.*` actions). `albums`: the albums offered under Go to Album. A page that gives any
/// must have the action `library.go-to-album`.
pub fn picture_menu(context: PictureMenuContext, albums: &[library::ListedAlbum]) -> gio::Menu {
    let PictureMenuContext { is_in_album, has_many, is_missing, can_turn, can_edit, has_misnamed } = context;
    let plural_count = if has_many { 2 } else { 1 };
    let menu = gio::Menu::new();
    if is_missing && !has_many {
        let section = gio::Menu::new();
        section.append(Some(&t!("menu.find_file")), Some("pic.find-file"));
        menu.append_section(None, &section);
    }
    if can_edit {
        let section = gio::Menu::new();
        section.append(Some(&t!("menu.edit")), Some("pic.edit"));
        menu.append_section(None, &section);
    }
    if can_turn {
        let turn_section = gio::Menu::new();
        turn_section.append(Some(&t!("menu.rotate_right")), Some("pic.turn-right"));
        turn_section.append(Some(&t!("menu.rotate_left")), Some("pic.turn-left"));
        menu.append_section(None, &turn_section);
    }
    let rating_menu = gio::Menu::new();
    for stars in 0..=5u8 {
        let label = if stars == 0 { t!("menu.no_rating") } else { tn!("menu.stars", stars) };
        rating_menu.append(Some(&label), Some(&format!("pic.rate-{stars}")));
    }
    let marks_section = gio::Menu::new();
    marks_section.append_submenu(Some(&t!("menu.rating")), &rating_menu);
    marks_section.append(Some(&t!("menu.favourite")), Some("pic.favourite"));
    marks_section.append(Some(&t!("menu.tags")), Some("pic.tags"));
    marks_section.append(Some(&t!("menu.add_to_album")), Some("pic.add-to-album"));
    if is_in_album {
        marks_section.append(Some(&t!("menu.remove_from_album")), Some("pic.remove-from-album"));
    }
    if !albums.is_empty() {
        let go_to_album_menu = gio::Menu::new();
        for album in albums {
            let item = gio::MenuItem::new(Some(&album.full_name().replace('_', "__")), None);
            item.set_action_and_target_value(Some("library.go-to-album"), Some(&album.id.to_variant()));
            go_to_album_menu.append_item(&item);
        }
        marks_section.append_submenu(Some(&t!("menu.go_to_album")), &go_to_album_menu);
    }
    menu.append_section(None, &marks_section);
    if is_missing {
        return menu;
    }
    let files_section = gio::Menu::new();
    if apertiph_core::settings::share_command().is_some() {
        files_section.append(Some(&t!("menu.send_to")), Some("pic.send-to"));
    }
    files_section.append(Some(&tn!("menu.copy_to", plural_count)), Some("pic.copy-to"));
    files_section.append(Some(&tn!("menu.move_to", plural_count)), Some("pic.move-to"));
    files_section.append(Some(&tn!("menu.rename", plural_count)), Some("pic.rename"));
    files_section.append(Some(&t!("menu.export_pictures")), Some("pic.export"));
    if has_misnamed {
        files_section.append(Some(&t!("menu.repair_name")), Some("pic.repair-names"));
    }
    files_section.append(Some(&tn!("menu.trash", plural_count)), Some("pic.trash"));
    menu.append_section(None, &files_section);
    menu
}

/// Opens a menu at a point in `parent` (for a right click, a long press or the Menu key). GTK looks for its
/// actions in `parent` and the widgets around it, so the page's `pic` actions work.
pub fn open_popup_menu(parent: &impl IsA<gtk::Widget>, menu: &gio::Menu, x: f64, y: f64) -> gtk::PopoverMenu {
    let popover = gtk::PopoverMenu::from_model(Some(menu));
    popover.set_parent(parent);
    popover.set_has_arrow(false);
    popover.set_halign(gtk::Align::Start);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    // Once the menu is closed and the chosen action has run, remove it and put the focus back where it was.
    // Otherwise GTK may put the focus anywhere, even on a page that isn't shown.
    let focus_before = parent
        .as_ref()
        .root()
        .and_then(|root| gtk::prelude::RootExt::focus(&root))
        .map(|widget| widget.downgrade());
    popover.connect_closed(move |popover| {
        let (popover, focus_before) = (popover.clone(), focus_before.clone());
        glib::idle_add_local_once(move || {
            popover.unparent();
            if let Some(widget) = focus_before.and_then(|widget| widget.upgrade()) {
                widget.grab_focus();
            }
        });
    });
    // Open it at once, so that the next key pressed goes to the menu.
    popover.popup();
    // GTK adds the lines between the sections later, when it is idle. Without this, the menu would keep the
    // height it had without them, and its last item would be out of sight.
    let weak = popover.downgrade();
    glib::idle_add_local_once(move || {
        if let Some(popover) =
            weak.upgrade().filter(|popover| popover.parent().is_some() && popover.is_visible())
        {
            popover.queue_resize();
            popover.present();
        }
    });
    popover
}

/// The most pictures that `has_misnamed` looks at.
pub const MISNAMED_CHECK_LIMIT: usize = 200;

/// Whether any of these pictures lacks its file ending. Looks only at the first `MISNAMED_CHECK_LIMIT`.
pub fn has_misnamed(paths: &[PathBuf]) -> bool {
    paths.iter().take(MISNAMED_CHECK_LIMIT).any(|path| apertiph_core::folder::repaired_path(path).is_some())
}

/// The menu items Open Picture and Open Folder, for the ☰ menu of both pages.
pub fn menu_items_for_opening() -> gio::Menu {
    let items = gio::Menu::new();
    items.append(Some(&t!("menu.open_picture")), Some("win.open"));
    items.append(Some(&t!("menu.open_folder")), Some("win.open-folder"));
    items
}

/// The pictures an action is for, or what to say instead of doing it.
pub type ActionPictures = Result<Vec<PathBuf>, String>;
type ChangeListener = Box<dyn Fn(&Change)>;
type ToastsListener = Box<dyn Fn(bool)>;
type PictureActionFn = Box<dyn Fn(&Rc<Organiser>, Vec<PathBuf>)>;
type TagRowsRefiller = Rc<RefCell<Option<Box<dyn Fn()>>>>;

pub struct Organiser {
    /// Only for reading; what changes the library goes through `write`.
    conn: Rc<Connection>,
    writer: library::Writer,
    window: adw::ApplicationWindow,
    toast_overlay: adw::ToastOverlay,
    change_listeners: RefCell<Vec<ChangeListener>>,
    /// How far each file was turned while Apertiph runs. Code that read a file meanwhile can see that it must
    /// read it again.
    pub turn_log: TurnLog,
    /// The changes that Undo can take back.
    history: undo::History,
    /// The toasts that are shown or waiting, and the functions to call when the first one comes and when the
    /// last one goes (the viewer's bar makes room for toasts).
    current_toasts: Rc<RefCell<Vec<adw::Toast>>>,
    toasts_listeners: Rc<RefCell<Vec<ToastsListener>>>,
    edit_state: editing::EditState,
    library_damage: damaged::LibraryDamage,
    /// The change that the latest toast is about, if it is about one.
    latest_toast_change: Cell<Option<undo::ChangeId>>,
    /// Sidecars to write once the library knows the new names of their pictures.
    due_sidecars: RefCell<std::collections::HashSet<(i64, sidecars::SidecarKind)>>,
    /// How many tasks are running, and whether the window was closed during one (see `work`).
    work_count: Cell<usize>,
    is_closed_during_work: Cell<bool>,
}

fn picture_count_text(count: usize) -> String {
    tn!("count.pictures", count)
}

/// The pictures as words for a message: a single one by its name, several by their number (`count`).
fn describe_pictures(paths: &[PathBuf], count: usize) -> String {
    match paths {
        [picture] => t!("count.named", name = name_of(picture)),
        _ => picture_count_text(count),
    }
}

/// A builder for a toast that shows `text` as plain text. (With markup, a screen reader would read `&apos;`
/// aloud.)
fn toast_builder(text: &str) -> adw::builders::ToastBuilder {
    adw::Toast::builder().use_markup(false).title(text)
}

/// Logs that the library couldn't record files that were moved or removed. The user isn't told: the next scan
/// finds the change by itself.
pub fn log_if_library_not_updated<T>(result: rusqlite::Result<T>) {
    if let Err(e) = result {
        glib::g_warning!("apertiph", "the library wasn't brought up to date: {e}");
    }
}

impl Organiser {
    pub fn new(
        conn: Rc<Connection>,
        writer: library::Writer,
        window: &adw::ApplicationWindow,
        toast_overlay: &adw::ToastOverlay,
    ) -> Rc<Self> {
        Rc::new(Organiser {
            conn,
            writer,
            window: window.clone(),
            toast_overlay: toast_overlay.clone(),
            change_listeners: RefCell::default(),
            turn_log: TurnLog::default(),
            history: undo::History::default(),
            current_toasts: Rc::default(),
            toasts_listeners: Rc::default(),
            edit_state: editing::EditState::default(),
            library_damage: damaged::LibraryDamage::default(),
            latest_toast_change: Cell::new(None),
            due_sidecars: RefCell::default(),
            work_count: Cell::new(0),
            is_closed_during_work: Cell::new(false),
        })
    }

    pub fn connect_changed(&self, listener: impl Fn(&Change) + 'static) {
        self.change_listeners.borrow_mut().push(Box::new(listener));
    }

    fn emit_change(&self, change: Change) {
        for listener in self.change_listeners.borrow().iter() {
            listener(&change);
        }
    }

    /// Calls `listener` with true when the first toast comes, and with false when the last one has gone.
    pub fn connect_toasts_changed(&self, listener: impl Fn(bool) + 'static) {
        self.toasts_listeners.borrow_mut().push(Box::new(listener));
    }

    /// Shows a toast in place of the current ones, which are out of date now. libadwaita also has it read out
    /// by a screen reader, so there is no need to call `announce`.
    fn show_toast(&self, toast: adw::Toast) {
        // If the focus is in an old toast, take it away. `Window::new` then puts it back on the page.
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        let page = self.toast_overlay.child();
        if focus.is_some_and(|widget| {
            widget.is_ancestor(&self.toast_overlay) && !page.is_some_and(|page| widget.is_ancestor(&page))
        }) {
            gtk::prelude::GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
        }
        let older_toasts = self.current_toasts.borrow().clone();
        self.queue_toast(toast);
        for toast in older_toasts {
            toast.dismiss();
        }
    }

    /// Shows a toast after the current ones have gone. For messages that the user didn't ask for: they
    /// mustn't take away an Undo button.
    fn queue_toast(&self, toast: adw::Toast) {
        self.latest_toast_change.set(None);
        let (current_toasts, listeners) = (self.current_toasts.clone(), self.toasts_listeners.clone());
        current_toasts.borrow_mut().push(toast.clone());
        if current_toasts.borrow().len() == 1 {
            listeners.borrow().iter().for_each(|listener| listener(true));
        }
        toast.connect_dismissed(move |dismissed| {
            current_toasts.borrow_mut().retain(|other| other != dismissed);
            if current_toasts.borrow().is_empty() {
                listeners.borrow().iter().for_each(|listener| listener(false));
            }
        });
        self.toast_overlay.add_toast(toast);
    }

    /// Tells the pages that the library's marks were changed by something else (an import).
    pub fn notify_marks_changed(&self) {
        self.emit_change(Change::Marks);
    }

    /// Says something to a screen reader only.
    pub fn announce(&self, text: &str) {
        ui::announce(&self.window, text);
    }

    /// Like `tell_user`, for messages that the user didn't ask for: shows it after the current toasts.
    pub fn tell_user_later(&self, text: &str) {
        self.queue_toast(toast_builder(text).timeout(5).build());
    }

    /// Shows a message in a toast. A screen reader reads it too. If the window is closed, the desktop shows a
    /// notification.
    pub fn tell_user(&self, text: &str) {
        self.show_toast(toast_builder(text).timeout(3).build());
        self.notify_if_hidden(text);
    }

    /// Changes the library off the main thread, then calls `on_result` on the main thread. Changes are made
    /// in the order they were asked for.
    pub fn change_library<T: Send + 'static>(
        self: &Rc<Self>,
        change: impl FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
        on_result: impl FnOnce(&Rc<Self>, rusqlite::Result<T>) + 'static,
    ) {
        self.run_to_end(|organiser| async move {
            let result = organiser.writer.run(change).await;
            on_result(&organiser, result);
        });
    }

    /// Tells the user how a change of marks went. `result`: how many pictures it was for, and the step for
    /// the Undo list (None: every picture already was as asked). Returns the id of the change.
    fn report_marks_result(
        self: &Rc<Self>,
        result: rusqlite::Result<(usize, Option<undo::UndoStep>)>,
        success_text: impl FnOnce(usize) -> String,
    ) -> Option<undo::ChangeId> {
        let mut change_id = None;
        match result {
            Ok((0, _)) => self.tell_user(&t!("marks.not_in_library")),
            Ok((count, step)) => {
                change_id = self.tell_result(&success_text(count), step);
                self.emit_change(Change::Marks);
            }
            Err(e) => self.tell_user(&t!("marks.couldnt_save", error = e)),
        }
        change_id
    }

    /// The `pic` actions. When one is run it asks `action_pictures` which pictures it is for, and Remove from
    /// This Album asks `current_album` which album.
    pub fn picture_actions(
        self: &Rc<Self>,
        action_pictures: impl Fn() -> ActionPictures + 'static,
        current_album_id: impl Fn() -> Option<i64> + 'static,
    ) -> gio::SimpleActionGroup {
        let actions = gio::SimpleActionGroup::new();
        let action_pictures: Rc<dyn Fn() -> ActionPictures> = Rc::new(action_pictures);
        let current_album_id: Rc<dyn Fn() -> Option<i64>> = Rc::new(current_album_id);
        let add_action =
            |name: &str, action: PictureActionFn| {
                let action_pictures = action_pictures.clone();
                actions.add_action(&ui::new_action_no_repeat(name, self, move |organiser| {
                    match action_pictures() {
                        Ok(pictures) if pictures.is_empty() => organiser.tell_user(&t!("marks.choose_first")),
                        Ok(pictures) => action(organiser, pictures),
                        Err(reason) => organiser.tell_user(&reason),
                    }
                }));
            };
        for rating in 0..=5u8 {
            add_action(
                &format!("rate-{rating}"),
                Box::new(move |organiser, pictures| {
                    let (paths, reported_pictures) = (pictures.clone(), pictures.clone());
                    let change = move |conn: &Connection| {
                        let mut ratings_before = vec![];
                        for path in &paths {
                            ratings_before.extend(
                                library::marks_of(conn, path)?.map(|marks| (path.clone(), marks.rating)),
                            );
                        }
                        ratings_before.retain(|(_, old_rating)| *old_rating != rating);
                        let step =
                            (!ratings_before.is_empty()).then_some(undo::UndoStep::Rating(ratings_before));
                        Ok((library::set_rating(conn, &paths, rating)?, step))
                    };
                    organiser.change_marks(pictures, change, move |organiser, result| {
                        organiser.report_marks_result(result, |count| match rating {
                            0 => t!(
                                "marks.rating_removed",
                                pictures = describe_pictures(&reported_pictures, count)
                            ),
                            _ => tn!(
                                "marks.rated",
                                rating,
                                pictures = describe_pictures(&reported_pictures, count)
                            ),
                        })
                    });
                }),
            );
        }
        add_action(
            "favourite",
            Box::new(|organiser, pictures| {
                let (paths, reported_pictures) = (pictures.clone(), pictures.clone());
                let change = move |conn: &Connection| {
                    // If all are favourites, none will be. Otherwise all will be.
                    let mut favourites_before = vec![];
                    for path in &paths {
                        favourites_before.extend(
                            library::marks_of(conn, path)?.map(|marks| (path.clone(), marks.is_favourite)),
                        );
                    }
                    let are_all_favourites = favourites_before.len() == paths.len()
                        && favourites_before.iter().all(|(_, is_favourite)| *is_favourite);
                    favourites_before.retain(|(_, is_favourite)| *is_favourite == are_all_favourites);
                    let step = (!favourites_before.is_empty())
                        .then_some(undo::UndoStep::Favourite(favourites_before));
                    Ok((
                        are_all_favourites,
                        (library::set_favourite(conn, &paths, !are_all_favourites)?, step),
                    ))
                };
                organiser.change_marks(pictures, change, move |organiser, result| {
                    let are_all_favourites =
                        result.as_ref().is_ok_and(|(are_all_favourites, _)| *are_all_favourites);
                    organiser.report_marks_result(result.map(|(_, count_and_step)| count_and_step), |count| {
                        if are_all_favourites {
                            t!(
                                "marks.no_longer_favourites",
                                pictures = describe_pictures(&reported_pictures, count)
                            )
                        } else {
                            t!("marks.favourites", pictures = describe_pictures(&reported_pictures, count))
                        }
                    })
                });
            }),
        );
        add_action("tags", Box::new(|organiser, pictures| organiser.open_tags_dialog(pictures)));
        add_action(
            "add-to-album",
            Box::new(|organiser, pictures| organiser.open_add_to_album_dialog(pictures, None)),
        );
        let current_album_id = current_album_id.clone();
        add_action(
            "remove-from-album",
            Box::new(move |organiser, pictures| {
                let Some(album_id) = current_album_id() else { return };
                let paths = pictures.clone();
                let change = move |conn: &Connection| {
                    let memberships = library::album_memberships(conn, album_id, &paths)?;
                    library::remove_from_album(conn, album_id, &paths)?;
                    let removed_pictures: HashSet<&PathBuf> =
                        memberships.iter().map(|membership| &membership.path).collect();
                    let (count, is_in_inner_albums) = (
                        removed_pictures.len(),
                        memberships.iter().any(|membership| membership.album != album_id),
                    );
                    Ok((
                        count,
                        is_in_inner_albums,
                        (count > 0).then_some(undo::UndoStep::RemovedFromAlbums { album_id, memberships }),
                    ))
                };
                organiser.change_library(change, move |organiser, result| {
                    let is_in_inner_albums = result.as_ref().is_ok_and(|removal| removal.1);
                    organiser.report_marks_result(result.map(|(count, _, step)| (count, step)), |count| {
                        let pictures_text = describe_pictures(&pictures, count);
                        match is_in_inner_albums {
                            true => t!("marks.taken_out_of_albums", pictures = pictures_text),
                            false => t!("marks.taken_out_of_album", pictures = pictures_text),
                        }
                    });
                });
            }),
        );
        add_action("find-file", Box::new(|organiser, pictures| organiser.ask_for_missing_file(&pictures[0])));
        // Actions on the files themselves: only for pictures whose files exist.
        let add_file_action = |name: &str, action: PictureActionFn| {
            let checked_action = Box::new(move |organiser: &Rc<Organiser>, pictures: Vec<PathBuf>| {
                if let Some(existing_pictures) = organiser.existing_files_or_tell(pictures) {
                    action(organiser, existing_pictures);
                }
            });
            add_action(name, checked_action);
        };
        add_file_action("rename", Box::new(|organiser, pictures| organiser.open_rename_dialog(pictures)));
        add_file_action("export", Box::new(|organiser, pictures| organiser.open_export_dialog(pictures)));
        add_file_action("repair-names", Box::new(|organiser, pictures| organiser.repair_names(pictures)));
        add_file_action(
            "copy-to",
            Box::new(|organiser, pictures| organiser.ask_folder_and_copy_or_move(pictures, false)),
        );
        add_file_action(
            "move-to",
            Box::new(|organiser, pictures| organiser.ask_folder_and_copy_or_move(pictures, true)),
        );
        add_file_action("trash", Box::new(|organiser, pictures| organiser.confirm_and_trash(pictures)));
        add_file_action("send-to", Box::new(|organiser, pictures| organiser.send_pictures(pictures)));
        add_file_action(
            "turn-right",
            Box::new(|organiser, pictures| organiser.turn_files(pictures, 1, None)),
        );
        add_file_action("turn-left", Box::new(|organiser, pictures| organiser.turn_files(pictures, 3, None)));
        add_file_action("edit", Box::new(|organiser, pictures| organiser.edit_picture(pictures)));
        // Undo needs no picture chosen: it takes back the latest change.
        actions.add_action(&ui::new_action_no_repeat("undo", self, |organiser| organiser.undo_latest()));
        if apertiph_core::settings::share_command().is_none() {
            ui::set_action_enabled(&actions, "send-to", false);
        }
        actions
    }

    /// Adds pictures to an album, which is made if needed. Only the library changes, no file. If some lie in
    /// a place where files don't last, it first asks where to save them. The result goes to `on_result` (the
    /// command line or D-Bus); without one, a toast says it.
    pub fn add_to_album(self: &Rc<Self>, plan: AddToAlbumPlan, on_result: Option<AddToAlbumResultFn>) {
        self.run_to_end(|organiser| async move {
            let outcome = add_to_album_in_background(plan.clone()).await;
            organiser.handle_add_to_album_result(plan, outcome, on_result);
        });
    }

    /// Handles the outcome of `plan`: reports the result and updates the pages, or asks where to save
    /// pictures that lie in a temporary place.
    pub fn handle_add_to_album_result(
        self: &Rc<Self>,
        plan: AddToAlbumPlan,
        outcome: Result<AddToAlbumResult, String>,
        on_result: Option<AddToAlbumResultFn>,
    ) {
        match &outcome {
            Ok(AddToAlbumResult::Temporary(temporary_pictures)) => {
                self.window.present(); // (it may have been closed meanwhile)
                return self.ask_to_save_temporary(plan, temporary_pictures.clone(), on_result);
            }
            Ok(AddToAlbumResult::Added { album_id, added_pictures, is_new_album, .. }) => {
                self.emit_change(Change::OutsideEntriesAdded);
                self.emit_change(Change::Marks);
                if on_result.is_none() && !added_pictures.is_empty() {
                    let step = undo::UndoStep::AddedToAlbum {
                        album_id: *album_id,
                        paths: added_pictures.clone(),
                        is_new_album: *is_new_album,
                    };
                    if let Ok((text, _)) = add_to_album_answer(&plan, outcome) {
                        self.tell_user_with_undo(&text, step);
                    }
                    return;
                }
            }
            Err(_) => {}
        }
        match (on_result, add_to_album_answer(&plan, outcome)) {
            (Some(on_result), answer) => on_result(answer),
            (None, Ok((text, _)) | Err(text)) => self.tell_user(&text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_on_one_file_leaves_the_others_done() {
        let work = |i: u32| catch_panic(|| if i == 2 { panic!("a damaged file") } else { Ok(i) });
        assert_eq!([1, 2, 3].map(work), [Ok(1), Err(t!("error.stumbled")), Ok(3)]);
    }
}
