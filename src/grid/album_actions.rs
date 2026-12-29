//! What is done with an album itself (`library.…`): made, also in another, renamed, moved, deleted.
//! Each acts on the album whose id it is given: the one shown (☰), or the one right-clicked.

use super::*;

/// What an album's menu item does with the album.
type AlbumFn = fn(&Rc<LibraryView>, i64);

impl LibraryView {
    pub(super) fn add_album_actions(self: &Rc<Self>, group: &gio::SimpleActionGroup) {
        group.add_action(&ui::action("new-album", self, |v| v.new_album_dialog(None)));
        let actions: [(&str, AlbumFn); 5] = [
            ("new-sub-album", |v, id| v.new_album_dialog(Some(id))),
            ("move-album", |v, id| v.move_album_dialog(id)),
            ("rename-album", |v, id| v.rename_album_dialog(id)),
            ("delete-album", |v, id| v.confirm_delete_album(id)),
            ("go-to-album", |v, id| v.go_to_album_with_picture(id)),
        ];
        for (name, f) in actions {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::INT64));
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, id| {
                if let (Some(v), Some(id)) = (weak.upgrade(), id.and_then(|id| id.get::<i64>())) {
                    f(&v, id);
                }
            });
            group.add_action(&action);
        }
    }

    /// The album's name and the one it is in. None, and the user is told, if it is gone.
    pub(super) fn album_now(&self, id: i64) -> Option<(String, Option<library::Parent>)> {
        let album = library::album_and_parent(&self.conn, id).ok().flatten();
        if album.is_none() {
            self.organiser.tell(&t!("albums.gone"));
        }
        album
    }

    /// Asks for a new album's name, and makes it: in the album `parent`, if any.
    fn new_album_dialog(self: &Rc<Self>, parent: Option<i64>) {
        let title = match parent {
            None => t!("albums.new_title"),
            Some(id) => {
                let Some((name, _)) = self.album_now(id) else { return };
                t!("albums.new_sub_title", name = name)
            }
        };
        let weak = Rc::downgrade(self);
        self.organiser.ask_name(&title, &t!("albums.make"), "", move |name| {
            let Some(v) = weak.upgrade() else { return };
            let (album, weak) = (name.clone(), Rc::downgrade(&v));
            v.organiser.write(
                move |c| library::create_album_in(c, &album, parent),
                move |o, r| match r {
                    Ok(Some(id)) => {
                        let Some(v) = weak.upgrade() else { return };
                        v.organiser.tell(&t!("albums.made", name = name));
                        v.show_view(View::Album(id), name.clone());
                    }
                    Ok(None) => {
                        let Some(v) = weak.upgrade() else { return };
                        let around = parent.map(|p| v.album_now(p));
                        o.tell(&match around {
                            None => t!("albums.name_taken_short"),
                            Some(Some((up, _))) => t!("albums.name_taken_in", to = up, name = name),
                            Some(None) => return, // (told)
                        })
                    }
                    Err(e) => o.tell(&t!("albums.couldnt_make", error = e)),
                },
            );
        });
    }

    fn rename_album_dialog(self: &Rc<Self>, id: i64) {
        let Some((old, _)) = self.album_now(id) else { return };
        let weak = Rc::downgrade(self);
        self.organiser.ask_name(
            &t!("albums.rename_title", name = old),
            &t!("files.rename"),
            &old,
            move |name| {
                if let Some(v) = weak.upgrade() {
                    v.rename_album(id, name);
                }
            },
        );
    }

    pub(super) fn rename_album(self: &Rc<Self>, id: i64, name: String) {
        let (album, weak) = (name.clone(), Rc::downgrade(self));
        self.organiser.write(
            move |c| library::rename_album(c, id, &album),
            move |o, r| match r {
                Ok(true) => {
                    let Some(v) = weak.upgrade() else { return };
                    if v.current.borrow().0 == View::Album(id) {
                        v.current.borrow_mut().1 = name.clone();
                    }
                    v.organiser.tell(&t!("albums.renamed", name = name));
                    v.refresh();
                }
                Ok(false) => o.tell(&t!("albums.another_has_name")),
                Err(e) => o.tell(&t!("files.couldnt_rename", error = e)),
            },
        );
    }

    /// Asks which album this one goes into, or whether it is to be in none.
    fn move_album_dialog(self: &Rc<Self>, id: i64) {
        let Some((name, parent)) = self.album_now(id) else { return };
        let tree = library::album_names(&self.conn).unwrap_or_default();
        let mut places: Vec<(Option<i64>, String)> = vec![];
        if parent.is_some() {
            places.push((None, t!("albums.in_none")));
        }
        let others = library::listed(&tree, Some(id)).into_iter();
        let others = others.filter(|a| Some(a.id) != parent.as_ref().map(|p| p.0));
        places.extend(others.map(|a| (Some(a.id), a.way())));
        if places.is_empty() {
            return self.organiser.tell(&t!("albums.no_other"));
        }
        let title = t!("albums.move_title", name = name);
        let dialog = adw::Dialog::builder().title(&title).content_width(420).build();
        let list = adw::PreferencesGroup::new();
        if let Some((_, parent)) = parent {
            list.set_description(Some(&t!("albums.now_in", name = parent)));
        }
        let mut first = None;
        for (to, way) in places {
            let row =
                adw::ActionRow::builder().title(glib::markup_escape_text(&way)).activatable(true).build();
            // (A button in the row: see `album_dialog`.)
            let spoken = match to {
                Some(_) => t!("albums.move_spoken", to = way),
                None => way.clone(),
            };
            let go = ui::row_button("go-next-symbolic", &t!("albums.move_here"), &spoken);
            ui::row_presses(&row, &go);
            let (weak, d, name) = (Rc::downgrade(self), dialog.clone(), name.clone());
            go.connect_clicked(move |_| {
                d.close();
                if let Some(v) = weak.upgrade() {
                    v.move_album(id, name.clone(), to, way.clone());
                }
            });
            list.add(&row);
            first.get_or_insert(go);
        }
        let page = adw::PreferencesPage::new();
        page.add(&list);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&ui::dialog_header(&title));
        toolbar.set_content(Some(&page));
        dialog.set_child(Some(&toolbar));
        dialog.present(Some(&self.window));
        if let Some(first) = first {
            first.grab_focus();
        }
    }

    pub(super) fn move_album(self: &Rc<Self>, id: i64, name: String, to: Option<i64>, way: String) {
        let weak = Rc::downgrade(self);
        self.organiser.write(
            move |c| library::move_album(c, id, to),
            move |o, r| match r {
                Ok(library::Move::Done) => {
                    o.tell(&match to {
                        Some(_) => t!("albums.moved", name = name, to = way),
                        None => t!("albums.moved_out", name = name),
                    });
                    if let Some(v) = weak.upgrade() {
                        v.refresh();
                    }
                }
                Ok(library::Move::NameTaken) => o.tell(&match to {
                    Some(_) => t!("albums.name_taken_in", to = way, name = name),
                    None => t!("albums.name_taken_short"),
                }),
                Ok(library::Move::Impossible) => o.tell(&t!("albums.couldnt_move")),
                Err(e) => o.tell(&t!("marks.couldnt_save", error = e)),
            },
        );
    }

    fn confirm_delete_album(self: &Rc<Self>, id: i64) {
        let Some((name, parent)) = self.album_now(id) else { return };
        let album = library::album_node(&self.conn, id).ok().flatten();
        let (others, pictures) = album.map_or((0, 0), |a| (a.albums_in_it(), a.count));
        let mut body = t!("albums.delete_body");
        if others > 0 {
            body = format!("{body} {}", tn!("albums.delete_those_in_it", others));
        }
        if let Some((_, up)) = parent.as_ref().filter(|_| pictures > 0) {
            body = format!("{body} {}", t!("albums.delete_keeps_in", name = up));
        }
        let (weak, window) = (Rc::downgrade(self), self.window.clone());
        glib::spawn_future_local(async move {
            let heading = t!("albums.delete_title", name = name);
            if !ui::confirm(&window, &heading, &body, &t!("albums.delete"), ui::Return::Cancels).await {
                return;
            }
            let Some(v) = weak.upgrade() else { return };
            let weak = Rc::downgrade(&v);
            v.organiser.write(
                move |c| library::delete_album(c, id),
                move |o, r| {
                    if let Err(e) = r {
                        return o.tell(&t!("marks.couldnt_save", error = e));
                    }
                    let Some(v) = weak.upgrade() else { return };
                    // The album shown went, or one around it.
                    let shown = v.current.borrow().0.clone();
                    let is_gone = |id| matches!(library::album_and_parent(&v.conn, id), Ok(None));
                    if matches!(shown, View::Album(id) if is_gone(id)) {
                        match parent {
                            Some((id, up)) => v.go_to_place(View::Album(id), up),
                            None => v.go_to_place(View::All, t!("place.all")),
                        }
                    }
                    v.organiser.tell(&t!("albums.deleted", name = name));
                    v.refresh();
                },
            );
        });
    }
}
