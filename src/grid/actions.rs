//! The library page's own actions (`library.…`): add and remove folders, albums, select all.

use super::target::{ActionFor, InGrid};
use super::*;
use crate::fsx::name_of;
use crate::library::transfer;

/// What a folder menu item does with the folder and its pictures.
type FolderFn = fn(&Rc<LibraryView>, &Path, Vec<PathBuf>);

impl LibraryView {
    pub(super) fn add_actions(self: &Rc<Self>, pictures_dir: Option<PathBuf>) {
        let group = gio::SimpleActionGroup::new();
        let add = |name: &str, f: fn(&Rc<LibraryView>)| group.add_action(&ui::action(name, self, f));
        add("add-folder", |v| v.add_folder_dialog());
        group.add_action(&ui::action("add-pictures-dir", self, move |v| {
            if let Some(dir) = &pictures_dir {
                v.add_root(dir.clone());
            }
        }));
        ui::on_activate(&self.remove_action, self, |v| v.confirm_remove());
        group.add_action(&self.remove_action);
        add("new-album", |v| {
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
        });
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
        add("select-all", |v| {
            let tiles = v.tile_count();
            v.grid_sel.select_range(tiles, v.pictures.n_items() - tiles, true);
        });
        let [rename, delete] = &self.album_actions;
        ui::on_activate(rename, self, |v| v.rename_album_dialog());
        ui::on_activate(delete, self, |v| v.confirm_delete_album());
        group.add_action(rename);
        group.add_action(delete);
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
        let weak = Rc::downgrade(self);
        group.add_action(&ui::switch_action("sort-reverse", sort.reverse, move |reverse| {
            let Some(v) = weak.upgrade() else { return };
            v.set_sort(library::Sort { reverse, ..v.sort.get() });
        }));
        add("export", |v| v.export_dialog());
        add("import", |v| v.import_dialog());
        add("import-pictures", |v| v.organiser.import_dialog());
        // The settings in the ☰ menu. Sidecars: ratings and tags also next to the pictures, for
        // other programs.
        use crate::settings as s;
        group.add_action(&ui::switch_action("sidecars", s::sidecars(), s::set_sidecars));
        group.add_action(&ui::switch_action("import-move", s::import_move(), s::set_import_move));
        group.add_action(&ui::switch_action("places-online", s::places_online(), s::set_places_online));
        for tab in Tab::ALL {
            group.add_action(&ui::action(&format!("tab-{}", tab.key()), self, move |v| {
                v.tabs.set_visible_child_name(tab.key());
                v.organiser.announce(&t!("tab.spoken", name = tab.title()));
            }));
        }
        self.page.insert_action_group("library", Some(&group));
        self.page.add_controller(crate::keys::page_keys("library."));

        // The picture actions act on the pictures chosen in the grid, else on the one with the focus.
        let weak = Rc::downgrade(self);
        let weak2 = Rc::downgrade(self);
        let pic = self.organiser.actions(
            move || weak.upgrade().map(|v| v.target_paths()).unwrap_or_else(|| Ok(vec![])),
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

    fn add_folder_dialog(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder().title(t!("library.add_folder_title")).modal(true).build();
        let v = self.clone();
        glib::spawn_future_local(async move {
            if let Some(path) = dialog.select_folder_future(Some(&v.window)).await.ok().and_then(|f| f.path())
            {
                v.add_root(path);
            }
        });
    }

    fn rename_album_dialog(self: &Rc<Self>) {
        let (View::Album(id), old) = self.current.borrow().clone() else { return };
        let weak = Rc::downgrade(self);
        self.organiser.ask_name(
            &t!("files.rename_title", name = old),
            &t!("files.rename"),
            &old,
            move |name| {
                let Some(v) = weak.upgrade() else { return };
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
    }

    fn confirm_delete_album(self: &Rc<Self>) {
        let (View::Album(id), name) = self.current.borrow().clone() else { return };
        let (weak, window) = (Rc::downgrade(self), self.window.clone());
        glib::spawn_future_local(async move {
            let (heading, body) = (t!("albums.delete_title", name = name), t!("albums.delete_body"));
            if !ui::confirm(&window, &heading, &body, &t!("albums.delete"), ui::Return::Cancels).await {
                return;
            }
            let Some(v) = weak.upgrade() else { return };
            let _ = library::delete_album(&v.conn, id);
            if v.current.borrow().0 == View::Album(id) {
                *v.current.borrow_mut() = (View::All, t!("place.all"));
            }
            v.organiser.tell(&t!("albums.deleted", name = name));
            v.refresh();
        });
    }

    pub(super) fn set_sort(&self, sort: library::Sort) {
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
        self.first_selected(u64::MAX)
    }

    /// The first `n` of the pictures chosen.
    fn first_selected(&self, n: u64) -> Vec<PathBuf> {
        let sel = self.grid_sel.selection();
        (0..sel.size().min(n))
            .filter_map(|i| self.pictures.item(sel.nth(i as u32)))
            .filter_map(|o| picture_of(&o))
            .map(|p| p.path)
            .collect()
    }

    /// The pictures an action is for: those chosen, else the one with the focus. Err: what to say
    /// instead of doing it (see `target`).
    pub(super) fn target_paths(&self) -> Result<Vec<PathBuf>, String> {
        let chosen = self.selected_paths();
        let is_any_chosen = !chosen.is_empty();
        let focused = self.focused_item().and_then(|i| i.item()).and_then(|o| Shown::of(&o));
        let action = self.target.borrow_mut().action_for(InGrid {
            chosen,
            focused: focused.as_ref().map(Shown::path),
            is_folder_focused: matches!(focused, Some(Shown::Folder(_))),
            is_in_sight: &|p| self.is_in_sight(p),
        });
        match action {
            ActionFor::These(paths) => {
                if !is_any_chosen {
                    // Its frame shows which one it is, also after a click (which hides the frame).
                    self.window.set_focus_visible(true);
                }
                Ok(paths)
            }
            ActionFor::ScrollTo(path) => {
                if let Some(place) = self.place_in_grid(&path) {
                    self.grid.grab_focus();
                    self.grid.scroll_to(place, gtk::ListScrollFlags::FOCUS, None);
                }
                self.window.set_focus_visible(true);
                Err(t!("marks.wasnt_in_sight", name = name_of(&path)))
            }
            ActionFor::PartLeft { left, chosen } => Err(tn!("marks.part_left", left, chosen = chosen)),
            ActionFor::Nothing => Err(t!("marks.choose_first")),
        }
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
        let (weak, window) = (Rc::downgrade(self), self.window.clone());
        glib::spawn_future_local(async move {
            let (heading, body) = (t!("library.remove_title", name = name), t!("library.remove_body"));
            if !ui::confirm(&window, &heading, &body, &t!("library.remove"), ui::Return::Cancels).await {
                return;
            }
            let Some(v) = weak.upgrade() else { return };
            *v.current.borrow_mut() = (View::All, t!("place.all"));
            v.scanner.send(Command::RemoveRoot(node.path));
        });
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
            View::Folder(f) if pictures || tiles > 0 => {
                Some(ShownFolder { path: f.clone(), below: tiles > 0 })
            }
            _ => None,
        };
        let misnamed =
            chosen && crate::organise::any_misnamed(&self.first_selected(crate::organise::LOOKED_AT as u64));
        let state = MenuState { chosen, misnamed, in_album: self.in_album(), pictures, folder };
        if *self.menu_state.borrow() != state {
            self.menu_button.set_menu_model(Some(&build::content_menu(&state)));
            *self.menu_state.borrow_mut() = state;
        }
        self.rotate.set_reveal_child(chosen);
        self.many.set_reveal_child(self.chosen_pictures() > 1);
    }

    pub(super) fn update_remove_button(&self) {
        let root = matches!(self.selected_place(), Some(Place::Folder { root: true, .. }));
        self.remove_action.set_enabled(root);
        self.remove_button.set_visible(root);
        let album = self.in_album();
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
