//! Albums: the "Add to Album" dialog, the question about pictures that won't last where they are,
//! finding the file of one that is missing, and asking for an album's name.

use super::files::{CopyMoveResult, free_destination};
use super::*;

impl Organiser {
    /// Asks which album to add `pictures` to. `on_result` gets the result, also when the user cancels.
    pub fn open_add_to_album_dialog(
        self: &Rc<Self>,
        pictures: Vec<PathBuf>,
        on_result: Option<AddToAlbumResultFn>,
    ) {
        // `on_result` is called only once: after an album is chosen, or when the dialog is closed without
        // one.
        let on_result = Rc::new(RefCell::new(on_result));
        let title = tn!("albums.add_title", pictures.len());
        let dialog = adw::Dialog::builder().title(&title).content_width(420).build();
        let new_album_row =
            adw::EntryRow::builder().title(t!("albums.new_album")).show_apply_button(true).build();
        let page = adw::PreferencesPage::new();
        let new_album_group = adw::PreferencesGroup::new();
        new_album_group.add(&new_album_row);
        page.add(&new_album_group);
        let albums_group = adw::PreferencesGroup::builder().title(t!("albums.albums")).build();
        let albums = library::flat_album_list(&library::album_tree(&self.conn).unwrap_or_default(), None);
        if albums.is_empty() {
            albums_group.set_description(Some(&t!("albums.none_yet")));
        }
        for album in albums {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&album.full_name()))
                .subtitle(picture_count_text(album.count))
                .activatable(true)
                .build();
            // A button in the row, pressed by the row too: a row alone gives a screen reader nothing
            // to press.
            let add_button = ui::row_button(
                "list-add-symbolic",
                &t!("albums.add_to", name = album.full_name()),
                &t!("albums.add_to_spoken", name = album.full_name()),
            );
            ui::add_row_button(&row, &add_button);
            let choice =
                AlbumChoice::Picked { id: album.id, name: album.names.last().cloned().unwrap_or_default() };
            let (weak, dialog, pictures, on_result) =
                (Rc::downgrade(self), dialog.clone(), pictures.clone(), on_result.clone());
            add_button.connect_clicked(move |_| {
                let Some(organiser) = weak.upgrade() else { return };
                let on_result = on_result.borrow_mut().take();
                dialog.close();
                organiser.add_to_album(
                    AddToAlbumPlan { album: choice.clone(), files: pictures.clone() },
                    on_result,
                );
            });
            albums_group.add(&row);
        }
        page.add(&albums_group);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&ui::dialog_header(&title));
        toolbar.set_content(Some(&page));
        dialog.set_child(Some(&toolbar));
        {
            let on_result = on_result.clone();
            dialog.connect_closed(move |_| {
                if let Some(on_result) = on_result.borrow_mut().take() {
                    on_result(Err(t!("albums.cancelled")));
                }
            });
        }
        let (weak, dialog_to_close) = (Rc::downgrade(self), dialog.clone());
        new_album_row.connect_apply(move |row| {
            let Some(organiser) = weak.upgrade() else { return };
            let name = row.text().to_string();
            match library::album_in_parent(&organiser.conn, &name, None) {
                _ if library::clean_name(&name).is_none() => organiser.tell_user(&t!("albums.needs_name")),
                Ok(Some(_)) => organiser.tell_user(&t!("albums.name_taken")),
                Ok(None) => {
                    let on_result = on_result.borrow_mut().take();
                    dialog_to_close.close();
                    organiser.add_to_album(
                        AddToAlbumPlan { album: AlbumChoice::New(name), files: pictures.clone() },
                        on_result,
                    );
                }
                Err(e) => organiser.tell_user(&t!("albums.couldnt_make", error = e)),
            }
        });
        dialog.present(Some(&self.window));
        new_album_row.grab_focus();
    }

    /// Some pictures of `plan` lie where files don't last (`temporary_pictures`). Asks for a folder to save
    /// them in, and adds the copies to the album.
    pub(super) fn ask_to_save_temporary(
        self: &Rc<Self>,
        plan: AddToAlbumPlan,
        temporary_pictures: Vec<PathBuf>,
        on_result: Option<AddToAlbumResultFn>,
    ) {
        let heading = match temporary_pictures.as_slice() {
            [picture] => t!("albums.temporary_one", name = name_of(picture)),
            _ => tn!("albums.temporary_many", temporary_pictures.len()),
        };
        let album_name = plan.album.name();
        let body = tn!("albums.temporary_body", temporary_pictures.len(), album = album_name);
        let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
        dialog.add_responses(&[("cancel", &t!("common.cancel")), ("save", &t!("albums.save"))]);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");
        ui::wrap_button_labels(&dialog);
        let organiser = self.clone();
        glib::spawn_future_local(async move {
            let folder = match dialog.choose_future(Some(&organiser.window)).await.as_str() {
                "save" => organiser.ask_for_save_folder().await,
                _ => None,
            };
            match (folder, on_result) {
                (Some(folder), on_result) => {
                    organiser.save_then_add_to_album(plan, temporary_pictures, folder, on_result)
                }
                (None, Some(on_result)) => on_result(Err(t!("albums.cancelled"))),
                (None, None) => organiser.tell_user(&t!("albums.cancelled")),
            }
        });
    }

    async fn ask_for_save_folder(&self) -> Option<PathBuf> {
        let folder_dialog = gtk::FileDialog::builder()
            .title(t!("albums.save_title"))
            .accept_label(t!("albums.save_here"))
            .modal(true)
            .build();
        if let Some(root) = library::roots(&self.conn).unwrap_or_default().first() {
            folder_dialog.set_initial_folder(Some(&gio::File::for_path(root)));
        }
        folder_dialog.select_folder_future(Some(&self.window)).await.ok()?.path()
    }

    /// Copies `temporary_pictures` into `folder`, then adds the pictures of `plan` to its album, with the
    /// copies in place of the temporary ones.
    pub fn save_then_add_to_album(
        self: &Rc<Self>,
        plan: AddToAlbumPlan,
        temporary_pictures: Vec<PathBuf>,
        folder: PathBuf,
        on_result: Option<AddToAlbumResultFn>,
    ) {
        self.run_to_end(|organiser| async move {
            let (pictures, folder_name) = (plan.files.clone(), name_of(&folder));
            let result = gio::spawn_blocking(move || {
                let mut copy_result = CopyMoveResult::default();
                let mut pictures_to_add = vec![];
                for picture in pictures {
                    let Some(from) =
                        picture.canonicalize().ok().filter(|path| temporary_pictures.contains(path))
                    else {
                        pictures_to_add.push(picture);
                        continue;
                    };
                    let (to, is_copied_already) = free_destination(&folder, &from);
                    if !is_copied_already {
                        copy_result.copy_or_move(from, to.clone(), false);
                    }
                    pictures_to_add.push(to);
                }
                (copy_result, pictures_to_add)
            })
            .await;
            let (copy_result, pictures_to_add) =
                result.unwrap_or_else(|_| (CopyMoveResult::after_panic(), vec![]));
            if !copy_result.copies.is_empty() {
                // On the Undo list, the copying comes before the change to the album, so Undo takes it back
                // after that.
                let text = t!(
                    "files.copied_to",
                    pictures = picture_count_text(copy_result.copies.len()),
                    folder = folder_name
                );
                organiser.add_undo_step(
                    &text,
                    undo::UndoStep::CopiedOrMoved { moved: vec![], copies: copy_result.copies.clone() },
                );
            }
            if let Some(e) = copy_result.errors.first() {
                return match on_result {
                    Some(on_result) => on_result(Err(e.clone())),
                    None => organiser.tell_user(e),
                };
            }
            organiser.add_to_album(AddToAlbumPlan { files: pictures_to_add, ..plan }, on_result);
        });
    }

    /// Returns those of `paths` whose files exist. If none does, it tells the user so and returns None.
    pub(super) fn existing_files_or_tell(self: &Rc<Self>, mut paths: Vec<PathBuf>) -> Option<Vec<PathBuf>> {
        let missing_paths = library::missing_among(&self.conn, &paths).unwrap_or_default();
        paths.retain(|path| !missing_paths.contains(path));
        if paths.is_empty() {
            let missing_paths: Vec<PathBuf> = missing_paths.into_iter().collect();
            self.tell_files_missing(&missing_paths);
            return None;
        }
        Some(paths)
    }

    /// Tells the user that the files of these pictures are missing. For a single picture, the toast has a
    /// Find File button.
    pub fn tell_files_missing(self: &Rc<Self>, paths: &[PathBuf]) {
        let [missing_path] = paths else {
            return self.tell_user(&tn!("albums.missing_many", paths.len()));
        };
        let text = t!("albums.missing_one", name = name_of(missing_path));
        let toast = toast_builder(&text).button_label(t!("menu.find_file")).timeout(10).build();
        let (weak, missing_path) = (Rc::downgrade(self), missing_path.clone());
        toast.connect_button_clicked(move |_| {
            if let Some(organiser) = weak.upgrade() {
                organiser.ask_for_missing_file(&missing_path);
            }
        });
        self.show_toast(toast);
    }

    /// Lets the user point out where a missing picture's file is now.
    pub(super) fn ask_for_missing_file(self: &Rc<Self>, missing_picture: &Path) {
        let is_missing = library::missing_among(&self.conn, &[missing_picture.to_path_buf()])
            .is_ok_and(|missing_paths| !missing_paths.is_empty());
        if !is_missing {
            return self.tell_user(&t!("albums.not_missing", name = name_of(missing_picture)));
        }
        let file_dialog = gtk::FileDialog::builder()
            .title(t!("albums.find_title", name = name_of(missing_picture)))
            .accept_label(t!("common.choose"))
            .modal(true)
            .build();
        if let Some(folder) =
            library::last_known_path(missing_picture).ancestors().skip(1).find(|folder| folder.is_dir())
        {
            file_dialog.set_initial_folder(Some(&gio::File::for_path(folder)));
        }
        let (weak, missing_picture) = (Rc::downgrade(self), missing_picture.to_path_buf());
        glib::spawn_future_local(async move {
            let Some(organiser) = weak.upgrade() else { return };
            let chosen_file =
                file_dialog.open_future(Some(&organiser.window)).await.ok().and_then(|file| file.path());
            if let Some(chosen_file) = chosen_file {
                organiser.relink_missing(missing_picture, chosen_file);
            }
        });
    }

    /// The user says that `chosen_file` is the missing picture: its places in albums and its marks go to that
    /// file.
    pub fn relink_missing(self: &Rc<Self>, missing_picture: PathBuf, chosen_file: PathBuf) {
        let name = name_of(&missing_picture);
        let change = move |conn: &Connection| {
            Ok(match add_to_album::entry_path(conn, &chosen_file, &library::temporary_folders())? {
                Ok(file) => Ok(library::relink_missing_picture(conn, &missing_picture, &file)?
                    .map(|undo_info| (file, undo_info))),
                Err(e) => Err(e.to_string()),
            })
        };
        self.change_library(change, move |organiser, result| {
            let text = match result {
                Ok(Ok(Some((file, undo_info)))) => {
                    let text = t!("albums.found", name = name, file = name_of(&file));
                    organiser.tell_user_with_undo(&text, undo::UndoStep::Relinked(undo_info));
                    organiser.emit_change(Change::OutsideEntriesAdded);
                    return organiser.emit_change(Change::Marks);
                }
                Ok(Ok(None)) => t!("add_to_album.unreadable", name = name),
                Ok(Err(e)) => e,
                Err(e) => t!("marks.couldnt_save", error = e),
            };
            organiser.tell_user(&text);
        });
    }

    /// Asks for the name of a new or renamed album, then calls `on_name` with it, cleaned up. An empty name
    /// or Cancel: `on_name` isn't called.
    pub fn ask_album_name(
        &self,
        heading: &str,
        button_label: &str,
        initial_name: &str,
        on_name: impl Fn(String) + 'static,
    ) {
        let dialog = adw::AlertDialog::new(Some(heading), None);
        let name_entry = gtk::Entry::builder().text(initial_name).activates_default(true).build();
        name_entry.update_property(&[gtk::accessible::Property::Label(&t!("common.name"))]);
        dialog.set_extra_child(Some(&name_entry));
        dialog.add_responses(&[("cancel", &t!("common.cancel")), ("ok", button_label)]);
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("ok"));
        dialog.set_close_response("cancel");
        ui::wrap_button_labels(&dialog);
        let entry_for_response = name_entry.clone();
        dialog.connect_response(None, move |_, response| {
            if response == "ok" {
                if let Some(name) = library::clean_name(&entry_for_response.text()) {
                    on_name(name);
                }
            }
        });
        dialog.present(Some(&self.window));
        name_entry.grab_focus();
    }

    /// Makes a new album with `pictures` (a folder's pictures, in the order shown). Asks the user for its
    /// name, with the folder's name filled in. Undo takes the album away again.
    pub fn create_album_from_folder(self: &Rc<Self>, folder: &Path, pictures: Vec<PathBuf>) {
        let folder_name = name_of(folder);
        let weak = Rc::downgrade(self);
        self.ask_album_name(
            &t!("albums.from_folder_title", name = folder_name),
            &t!("albums.make"),
            &folder_name,
            move |name| {
                let Some(organiser) = weak.upgrade() else { return };
                let (album_name, pictures) = (name.clone(), pictures.clone());
                let change = move |conn: &Connection| {
                    let Some(album_id) = library::create_album_in(conn, &album_name, None)? else {
                        return Ok(None);
                    };
                    Ok(Some((album_id, library::add_to_album_and_list_added(conn, album_id, &pictures)?)))
                };
                organiser.change_library(change, move |organiser, result| match result {
                    Ok(None) => organiser.tell_user(&t!("albums.name_taken_short")),
                    Ok(Some((album_id, added_pictures))) => {
                        let text = t!(
                            "albums.from_folder_done",
                            name = name,
                            pictures = picture_count_text(added_pictures.len())
                        );
                        organiser.tell_user_with_undo(
                            &text,
                            undo::UndoStep::AddedToAlbum {
                                album_id,
                                paths: added_pictures,
                                is_new_album: true,
                            },
                        );
                        organiser.emit_change(Change::Marks);
                    }
                    Err(e) => organiser.tell_user(&t!("albums.couldnt_make", error = e)),
                });
            },
        );
    }
}
