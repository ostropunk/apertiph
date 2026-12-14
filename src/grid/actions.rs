//! The library page's own actions (`library.…`): add and remove folders, albums, select all.

use super::*;
use crate::library::transfer;

/// What a folder menu item does with the folder and its pictures.
type FolderFn = fn(&Rc<LibraryView>, &Path, Vec<PathBuf>);

impl LibraryView {
    pub(super) fn add_actions(self: &Rc<Self>, pictures_dir: Option<PathBuf>) {
        let group = gio::SimpleActionGroup::new();
        let add = gio::SimpleAction::new("add-folder", None);
        let weak = Rc::downgrade(self);
        add.connect_activate(move |_, _| {
            let Some(v) = weak.upgrade() else { return };
            let dialog = gtk::FileDialog::builder().title(t!("library.add_folder_title")).modal(true).build();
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
            let Some(v) = weak.upgrade() else { return };
            v.confirm_remove();
        });
        group.add_action(&remove);
        let simple = |name: &str, f: fn(&Rc<LibraryView>)| {
            let a = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(self);
            a.connect_activate(move |_, _| {
                let Some(v) = weak.upgrade() else { return };
                f(&v);
            });
            a
        };
        group.add_action(&simple("new-album", |v| {
            let weak = Rc::downgrade(v);
            v.organiser.ask_name(&t!("albums.new_title"), &t!("albums.make"), "", move |name| {
                let Some(v) = weak.upgrade() else { return };
                match library::create_album(&v.conn, &name) {
                    Ok(Some(id)) => {
                        v.organiser.tell(&t!("albums.made", name = name));
                        v.show_view(View::Album(id), name.clone());
                    }
                    Ok(None) => v.organiser.tell(&t!("albums.name_taken_short")),
                    Err(e) => v.organiser.tell(&t!("albums.couldnt_make", error = e)),
                }
            });
        }));
        // A folder's pictures (the folder's path the target: the ☰ menu's is the folder shown,
        // the sidebar's and the grid's the folder right-clicked): into an album, renamed,
        // exported; or with its sub-folders' pictures (below), into an album.
        let to_album: FolderFn = |v, folder, paths| v.organiser.album_from_folder(folder, paths);
        for (name, below, f) in [
            ("folder-to-album", false, to_album),
            ("folder-tree-to-album", true, to_album),
            ("folder-rename", false, |v, _, paths| v.organiser.rename_dialog(paths)),
            ("folder-export", false, |v, _, paths| v.organiser.export_dialog(paths)),
        ] {
            let a = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let weak = Rc::downgrade(self);
            a.connect_activate(move |_, p| {
                let Some(v) = weak.upgrade() else { return };
                let Some(folder) = p.and_then(|p| p.get::<String>()).map(PathBuf::from) else { return };
                let list = if below {
                    match library::folder_node(&v.conn, &folder) {
                        Ok(Some(node)) => library::pictures_below(&v.conn, &node, v.sort.get()),
                        other => other.map(|_| vec![]),
                    }
                } else {
                    library::pictures_in(&v.conn, &View::Folder(folder.clone()), v.sort.get())
                };
                let paths: Vec<PathBuf> = list.unwrap_or_default().into_iter().map(|p| p.path).collect();
                if paths.is_empty() {
                    return v.organiser.tell(&t!("empty.folder", name = folder.display()));
                }
                f(&v, &folder, paths);
            });
            group.add_action(&a);
        }
        // The pictures, not the sub-folders' tiles before them.
        group.add_action(&simple("select-all", |v| {
            let tiles = v.tile_count();
            v.grid_sel.select_range(tiles, v.pictures.n_items() - tiles, true);
        }));
        let [rename, delete] = self.album_actions.clone();
        let weak = Rc::downgrade(self);
        rename.connect_activate(move |_, _| {
            let Some(v) = weak.upgrade() else { return };
            let (View::Album(id), old) = v.current.borrow().clone() else { return };
            let w = Rc::downgrade(&v);
            v.organiser.ask_name(
                &t!("files.rename_title", name = old),
                &t!("files.rename"),
                &old,
                move |name| {
                    let Some(v) = w.upgrade() else { return };
                    match library::rename_album(&v.conn, id, &name) {
                        Ok(true) => {
                            v.current.borrow_mut().1 = name.clone();
                            v.organiser.tell(&t!("albums.renamed", name = name));
                            v.refresh();
                        }
                        Ok(false) => v.organiser.tell(&t!("albums.another_has_name")),
                        Err(e) => v.organiser.tell(&t!("files.couldnt_rename", error = e)),
                    }
                },
            );
        });
        group.add_action(&rename);
        let weak = Rc::downgrade(self);
        delete.connect_activate(move |_, _| {
            let Some(v) = weak.upgrade() else { return };
            let (View::Album(id), name) = v.current.borrow().clone() else { return };
            let dialog = adw::AlertDialog::new(
                Some(&t!("albums.delete_title", name = name)),
                Some(&t!("albums.delete_body")),
            );
            dialog.add_responses(&[("cancel", &t!("common.cancel")), ("delete", &t!("albums.delete"))]);
            dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");
            let w = Rc::downgrade(&v);
            dialog.connect_response(None, move |_, r| {
                if let Some(v) = w.upgrade().filter(|_| r == "delete") {
                    let _ = library::delete_album(&v.conn, id);
                    *v.current.borrow_mut() = (View::All, t!("place.all"));
                    v.organiser.tell(&t!("albums.deleted", name = name));
                    v.refresh();
                }
            });
            dialog.present(Some(&v.window));
        });
        group.add_action(&delete);
        // Sorting: by what (library.sort, "taken", "name" …) and turned round
        // (library.sort-reverse); remembered.
        let sort = self.sort.get();
        let by = gio::SimpleAction::new_stateful(
            "sort",
            Some(glib::VariantTy::STRING),
            &sort.by.key().to_variant(),
        );
        let weak = Rc::downgrade(self);
        by.connect_change_state(move |a, value| {
            let Some(v) = weak.upgrade() else { return };
            let Some(by) = value.and_then(|x| x.str()).and_then(library::SortBy::from_key) else { return };
            a.set_state(&by.key().to_variant());
            v.set_sort(library::Sort { by, ..v.sort.get() });
        });
        group.add_action(&by);
        let reverse = gio::SimpleAction::new_stateful("sort-reverse", None, &sort.reverse.to_variant());
        let weak = Rc::downgrade(self);
        reverse.connect_change_state(move |a, value| {
            let Some(v) = weak.upgrade() else { return };
            let Some(on) = value.and_then(|x| x.get::<bool>()) else { return };
            a.set_state(&on.to_variant());
            v.set_sort(library::Sort { reverse: on, ..v.sort.get() });
        });
        group.add_action(&reverse);
        group.add_action(&simple("export", |v| v.export_dialog()));
        group.add_action(&simple("import", |v| v.import_dialog()));
        // Ratings and tags also next to the pictures, for other programs (off by default).
        let sidecars =
            gio::SimpleAction::new_stateful("sidecars", None, &crate::settings::sidecars().to_variant());
        sidecars.connect_activate(|a, _| {
            let on = !a.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
            a.set_state(&on.to_variant());
            crate::settings::set_sidecars(on);
        });
        group.add_action(&sidecars);
        group.add_action(&simple("import-pictures", |v| v.organiser.import_dialog()));
        for (name, get, set) in [
            (
                "import-move",
                crate::settings::import_move as fn() -> bool,
                crate::settings::set_import_move as fn(bool),
            ),
            ("places-online", crate::settings::places_online, crate::settings::set_places_online),
        ] {
            let a = gio::SimpleAction::new_stateful(name, None, &get().to_variant());
            a.connect_activate(move |a, _| {
                let on = !a.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
                a.set_state(&on.to_variant());
                set(on);
            });
            group.add_action(&a);
        }
        for tab in Tab::ALL {
            let a = gio::SimpleAction::new(&format!("tab-{}", tab.key()), None);
            let weak = Rc::downgrade(self);
            a.connect_activate(move |_, _| {
                if let Some(v) = weak.upgrade() {
                    v.tabs.set_visible_child_name(tab.key());
                    v.organiser.announce(&t!("tab.spoken", name = tab.title()));
                }
            });
            group.add_action(&a);
        }
        self.page.insert_action_group("library", Some(&group));
        self.page.add_controller(crate::keys::page_keys("library."));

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
        self.page.add_controller(crate::keys::page_keys("pic."));
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(v) = weak.upgrade() else { return glib::Propagation::Proceed };
            let mods = state & gtk::accelerator_get_default_mod_mask();
            let asked = (key == gdk::Key::Menu && mods.is_empty())
                || (key == gdk::Key::F10 && mods == gdk::ModifierType::SHIFT_MASK);
            if asked && v.menu_from_keys() { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        self.page.add_controller(keys);
    }

    fn set_sort(&self, sort: library::Sort) {
        if sort != self.sort.get() {
            self.sort.set(sort);
            crate::settings::set_sort(sort);
            self.show_pictures();
        }
    }

    /// How many pictures are chosen.
    pub(super) fn chosen_pictures(&self) -> u64 {
        // Tiles are never chosen (see the selection's handler).
        self.grid_sel.selection().size()
    }

    pub(super) fn selected_paths(&self) -> Vec<PathBuf> {
        let sel = self.grid_sel.selection();
        (0..sel.size())
            .filter_map(|i| self.pictures.item(sel.nth(i as u32)))
            .filter_map(|o| picture_of(&o))
            .map(|p| p.path)
            .collect()
    }

    pub(super) fn add_root(&self, path: PathBuf) {
        // Afterwards, all pictures: the new ones among them.
        *self.current.borrow_mut() = (View::All, t!("place.all"));
        self.scanner.send(Command::AddRoot(path));
    }

    fn toml_filter() -> gio::ListStore {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(&t!("transfer.filter")));
        filter.add_suffix("toml");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        filters
    }

    /// Ratings, favourites, tags and albums into one file.
    fn export_dialog(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder()
            .title(t!("transfer.export_title"))
            .accept_label(t!("transfer.export"))
            .initial_name("snaps-library.toml")
            .filters(&Self::toml_filter())
            .modal(true)
            .build();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(v) = weak.upgrade() else { return };
            let Some(to) = dialog.save_future(Some(&v.window)).await.ok().and_then(|f| f.path()) else {
                return;
            };
            let r = gio::spawn_blocking(move || {
                transfer::in_default_library(|c| transfer::export(c, &to)).map(|e| e.text(&to))
            })
            .await
            .unwrap_or_else(|_| Ok(t!("error.stumbled")));
            match r {
                Ok(text) => v.organiser.tell(&text),
                Err(e) => v.organiser.tell(&t!("transfer.couldnt_export", error = e)),
            }
        });
    }

    /// A file's marks into the library (added; nothing taken away).
    fn import_dialog(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder()
            .title(t!("transfer.import_title"))
            .accept_label(t!("transfer.import"))
            .filters(&Self::toml_filter())
            .modal(true)
            .build();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(v) = weak.upgrade() else { return };
            let Some(from) = dialog.open_future(Some(&v.window)).await.ok().and_then(|f| f.path()) else {
                return;
            };
            let r = gio::spawn_blocking(move || {
                transfer::in_default_library(|c| transfer::import(c, &from)).map(|i| i.text())
            })
            .await
            .unwrap_or_else(|_| Ok(t!("error.stumbled")));
            match r {
                Ok(text) => {
                    v.organiser.tell(&text);
                    v.organiser.marks_changed();
                }
                Err(e) => v.organiser.tell(&t!("transfer.couldnt_import", error = e)),
            }
        });
    }

    pub(super) fn selected_place(&self) -> Option<Place> {
        self.sidebar_sel.selected_item().and_then(|o| place_of(&o))
    }

    pub(super) fn confirm_remove(self: &Rc<Self>) {
        let Some(Place::Folder { node, root: true }) = self.selected_place() else { return };
        let name = Place::Folder { node: node.clone(), root: true }.label();
        let dialog = adw::AlertDialog::new(
            Some(&t!("library.remove_title", name = name)),
            Some(&t!("library.remove_body")),
        );
        dialog.add_responses(&[("cancel", &t!("common.cancel")), ("remove", &t!("library.remove"))]);
        dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let weak = Rc::downgrade(self);
        dialog.connect_response(None, move |_, response| {
            if let Some(v) = weak.upgrade().filter(|_| response == "remove") {
                *v.current.borrow_mut() = (View::All, t!("place.all"));
                v.scanner.send(Command::RemoveRoot(node.path.clone()));
            }
        });
        dialog.present(Some(&self.window));
    }

    pub(super) fn in_album(&self) -> bool {
        matches!(self.current.borrow().0, View::Album(_))
    }

    /// Only what can be done shows: the rotate buttons with pictures chosen, and a ☰ menu made
    /// for what is chosen and shown.
    pub(super) fn update_controls(&self) {
        let chosen = self.chosen_pictures() > 0;
        let tiles = self.tile_count();
        let pictures = self.pictures.n_items() > tiles;
        let folder = match &self.current.borrow().0 {
            View::Folder(f) => Some((f.clone(), pictures, tiles > 0)),
            _ => None,
        };
        let misnamed = chosen && crate::organise::any_misnamed(&self.selected_paths());
        let state = (chosen, self.in_album(), pictures, folder, misnamed);
        if *self.menu_state.borrow() != state {
            let menu = build::content_menu(
                chosen,
                state.1,
                pictures,
                state.3.as_ref().map(|(f, o, b)| (f.as_path(), *o, *b)),
                misnamed,
            );
            self.menu_button.set_menu_model(Some(&menu));
            *self.menu_state.borrow_mut() = state;
        }
        self.rotate.set_reveal_child(chosen);
        self.many.set_reveal_child(self.chosen_pictures() > 1);
    }

    pub(super) fn update_remove_button(&self) {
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
        self.update_controls();
    }
}
