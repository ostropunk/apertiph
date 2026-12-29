//! The actions for an album itself (`library.…`): make one (also in another album), rename, move, delete.
//! Each is given the id of its album: the one shown (from ☰), or the one right-clicked in the sidebar.

use super::*;

/// What an album's menu item does with the album.
type AlbumAction = fn(&Rc<LibraryPage>, i64);

impl LibraryPage {
    pub(super) fn add_album_actions(self: &Rc<Self>, group: &gio::SimpleActionGroup) {
        group.add_action(&ui::new_action("new-album", self, |library_page| {
            library_page.show_new_album_dialog(None)
        }));
        let actions: [(&str, AlbumAction); 5] = [
            ("new-sub-album", |library_page, album_id| library_page.show_new_album_dialog(Some(album_id))),
            ("move-album", |library_page, album_id| library_page.show_move_album_dialog(album_id)),
            ("rename-album", |library_page, album_id| library_page.show_rename_album_dialog(album_id)),
            ("delete-album", |library_page, album_id| library_page.confirm_delete_album(album_id)),
            ("go-to-album", |library_page, album_id| library_page.go_to_album_keeping_choice(album_id)),
        ];
        for (action_name, album_action) in actions {
            let action = gio::SimpleAction::new(action_name, Some(glib::VariantTy::INT64));
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, target| {
                if let (Some(library_page), Some(album_id)) =
                    (weak.upgrade(), target.and_then(|target| target.get::<i64>()))
                {
                    album_action(&library_page, album_id);
                }
            });
            group.add_action(&action);
        }
    }

    /// The album's name, and the album it is in, if any. If the album is gone, tells the user so and gives
    /// None.
    pub(super) fn find_album_or_tell_user(&self, id: i64) -> Option<(String, Option<library::ParentAlbum>)> {
        let album = library::album_and_parent(&self.conn, id).ok().flatten();
        if album.is_none() {
            self.organiser.tell_user(&t!("albums.gone"));
        }
        album
    }

    /// Asks for the name of a new album, and makes it: in the album `parent_id`, if given.
    fn show_new_album_dialog(self: &Rc<Self>, parent_id: Option<i64>) {
        let title = match parent_id {
            None => t!("albums.new_title"),
            Some(parent_id) => {
                let Some((parent_name, _)) = self.find_album_or_tell_user(parent_id) else { return };
                t!("albums.new_sub_title", name = parent_name)
            }
        };
        let weak = Rc::downgrade(self);
        self.organiser.ask_album_name(&title, &t!("albums.make"), "", move |name| {
            let Some(library_page) = weak.upgrade() else { return };
            let (album_name, weak) = (name.clone(), Rc::downgrade(&library_page));
            library_page.organiser.change_library(
                move |conn| library::create_album_in(conn, &album_name, parent_id),
                move |organiser, result| match result {
                    Ok(Some(id)) => {
                        let Some(library_page) = weak.upgrade() else { return };
                        library_page.organiser.tell_user(&t!("albums.made", name = name));
                        library_page.show_view(View::Album(id), name.clone());
                    }
                    Ok(None) => {
                        let Some(library_page) = weak.upgrade() else { return };
                        let parent_album =
                            parent_id.map(|parent_id| library_page.find_album_or_tell_user(parent_id));
                        organiser.tell_user(&match parent_album {
                            None => t!("albums.name_taken_short"),
                            Some(Some((parent_name, _))) => {
                                t!("albums.name_taken_in", to = parent_name, name = name)
                            }
                            Some(None) => return, // (that one is gone, and the user has been told)
                        })
                    }
                    Err(e) => organiser.tell_user(&t!("albums.couldnt_make", error = e)),
                },
            );
        });
    }

    fn show_rename_album_dialog(self: &Rc<Self>, id: i64) {
        let Some((old_name, _)) = self.find_album_or_tell_user(id) else { return };
        let weak = Rc::downgrade(self);
        self.organiser.ask_album_name(
            &t!("albums.rename_title", name = old_name),
            &t!("files.rename"),
            &old_name,
            move |name| {
                if let Some(library_page) = weak.upgrade() {
                    library_page.rename_album(id, name);
                }
            },
        );
    }

    pub(super) fn rename_album(self: &Rc<Self>, id: i64, name: String) {
        let (new_name, weak) = (name.clone(), Rc::downgrade(self));
        self.organiser.change_library(
            move |conn| library::rename_album(conn, id, &new_name),
            move |organiser, result| match result {
                Ok(true) => {
                    let Some(library_page) = weak.upgrade() else { return };
                    if library_page.shown_view.borrow().0 == View::Album(id) {
                        library_page.shown_view.borrow_mut().1 = name.clone();
                    }
                    library_page.organiser.tell_user(&t!("albums.renamed", name = name));
                    library_page.refresh();
                }
                Ok(false) => organiser.tell_user(&t!("albums.another_has_name")),
                Err(e) => organiser.tell_user(&t!("files.couldnt_rename", error = e)),
            },
        );
    }

    /// Asks which album to move this one into, and offers to put it in none.
    fn show_move_album_dialog(self: &Rc<Self>, id: i64) {
        let Some((name, parent)) = self.find_album_or_tell_user(id) else { return };
        let album_tree = library::album_tree_without_counts(&self.conn).unwrap_or_default();
        let mut destinations: Vec<(Option<i64>, String)> = vec![];
        if parent.is_some() {
            destinations.push((None, t!("albums.in_none")));
        }
        let other_albums = library::flat_album_list(&album_tree, Some(id)).into_iter();
        let destination_albums =
            other_albums.filter(|album| Some(album.id) != parent.as_ref().map(|parent_album| parent_album.0));
        destinations.extend(destination_albums.map(|album| (Some(album.id), album.full_name())));
        if destinations.is_empty() {
            return self.organiser.tell_user(&t!("albums.no_other"));
        }
        let title = t!("albums.move_title", name = name);
        let dialog = adw::Dialog::builder().title(&title).content_width(420).build();
        let destination_list = adw::PreferencesGroup::new();
        if let Some((_, parent_name)) = parent {
            destination_list.set_description(Some(&t!("albums.now_in", name = parent_name)));
        }
        let mut first_button = None;
        for (new_parent_id, destination_name) in destinations {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&destination_name))
                .activatable(true)
                .build();
            // (A button in the row: see `open_add_to_album_dialog`.)
            let spoken_text = match new_parent_id {
                Some(_) => t!("albums.move_spoken", to = destination_name),
                None => destination_name.clone(),
            };
            let move_button = ui::row_button("go-next-symbolic", &t!("albums.move_here"), &spoken_text);
            ui::add_row_button(&row, &move_button);
            let (weak, dialog, name) = (Rc::downgrade(self), dialog.clone(), name.clone());
            move_button.connect_clicked(move |_| {
                dialog.close();
                if let Some(library_page) = weak.upgrade() {
                    library_page.move_album(id, name.clone(), new_parent_id, destination_name.clone());
                }
            });
            destination_list.add(&row);
            first_button.get_or_insert(move_button);
        }
        let preferences_page = adw::PreferencesPage::new();
        preferences_page.add(&destination_list);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&ui::dialog_header(&title));
        toolbar.set_content(Some(&preferences_page));
        dialog.set_child(Some(&toolbar));
        dialog.present(Some(&self.window));
        if let Some(first_button) = first_button {
            first_button.grab_focus();
        }
    }

    pub(super) fn move_album(
        self: &Rc<Self>,
        id: i64,
        name: String,
        new_parent_id: Option<i64>,
        destination_name: String,
    ) {
        let weak = Rc::downgrade(self);
        self.organiser.change_library(
            move |conn| library::move_album(conn, id, new_parent_id),
            move |organiser, result| match result {
                Ok(library::MoveAlbumResult::Moved) => {
                    organiser.tell_user(&match new_parent_id {
                        Some(_) => t!("albums.moved", name = name, to = destination_name),
                        None => t!("albums.moved_out", name = name),
                    });
                    if let Some(library_page) = weak.upgrade() {
                        library_page.refresh();
                    }
                }
                Ok(library::MoveAlbumResult::NameTaken) => organiser.tell_user(&match new_parent_id {
                    Some(_) => t!("albums.name_taken_in", to = destination_name, name = name),
                    None => t!("albums.name_taken_short"),
                }),
                Ok(library::MoveAlbumResult::Impossible) => organiser.tell_user(&t!("albums.couldnt_move")),
                Err(e) => organiser.tell_user(&t!("marks.couldnt_save", error = e)),
            },
        );
    }

    fn confirm_delete_album(self: &Rc<Self>, id: i64) {
        let Some((name, parent)) = self.find_album_or_tell_user(id) else { return };
        let album = library::album_node(&self.conn, id).ok().flatten();
        let (sub_album_count, picture_count) =
            album.map_or((0, 0), |album| (album.sub_album_count(), album.count));
        let mut body = t!("albums.delete_body");
        if sub_album_count > 0 {
            body = format!("{body} {}", tn!("albums.delete_those_in_it", sub_album_count));
        }
        if let Some((_, parent_name)) = parent.as_ref().filter(|_| picture_count > 0) {
            body = format!("{body} {}", t!("albums.delete_keeps_in", name = parent_name));
        }
        let (weak, window) = (Rc::downgrade(self), self.window.clone());
        glib::spawn_future_local(async move {
            let heading = t!("albums.delete_title", name = name);
            if !ui::confirm(&window, &heading, &body, &t!("albums.delete"), ui::ReturnKeyAction::Cancels)
                .await
            {
                return;
            }
            let Some(library_page) = weak.upgrade() else { return };
            let weak = Rc::downgrade(&library_page);
            library_page.organiser.change_library(
                move |conn| library::delete_album(conn, id),
                move |organiser, result| {
                    if let Err(e) = result {
                        return organiser.tell_user(&t!("marks.couldnt_save", error = e));
                    }
                    let Some(library_page) = weak.upgrade() else { return };
                    // The album shown is gone: it was the one deleted, or was in it.
                    let shown_view = library_page.shown_view.borrow().0.clone();
                    let is_gone = |album_id| {
                        matches!(library::album_and_parent(&library_page.conn, album_id), Ok(None))
                    };
                    if matches!(shown_view, View::Album(shown_album_id) if is_gone(shown_album_id)) {
                        match parent {
                            Some((parent_id, parent_name)) => {
                                library_page.set_shown_view(View::Album(parent_id), parent_name)
                            }
                            None => library_page.set_shown_view(View::AllPictures, t!("place.all")),
                        }
                    }
                    library_page.organiser.tell_user(&t!("albums.deleted", name = name));
                    library_page.refresh();
                },
            );
        });
    }
}
