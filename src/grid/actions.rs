//! The library page's own actions (`library.…`): add and remove folders, sort, export and import, choose all
//! pictures, change settings, show a tab. Also what is chosen, and the buttons and the menu that depend on it.

use super::*;
use apertiph_core::commands;

/// What an item of a folder's menu does with the folder and its pictures.
type FolderAction = fn(&Rc<LibraryPage>, &Path, Vec<PathBuf>);

impl LibraryPage {
    pub(super) fn add_actions(self: &Rc<Self>, pictures_folder: Option<PathBuf>) {
        let group = gio::SimpleActionGroup::new();
        let add_action =
            |name: &str, act: fn(&Rc<LibraryPage>)| group.add_action(&ui::new_action(name, self, act));
        add_action("add-folder", |library_page| library_page.show_add_folder_dialog());
        group.add_action(&ui::new_action("add-pictures-dir", self, move |library_page| {
            if let Some(folder) = &pictures_folder {
                library_page.add_root(folder.clone());
            }
        }));
        ui::connect_action(&self.remove_folder_action, self, |library_page| {
            library_page.confirm_remove_folder()
        });
        group.add_action(&self.remove_folder_action);
        // The actions for a folder's pictures: make an album from them, rename or export them; or make an
        // album from them and its sub-folders' pictures. The action's parameter is the folder's path: from
        // the ☰ menu the folder shown, in the sidebar and the grid the one right-clicked.
        let make_album: FolderAction =
            |library_page, folder, paths| library_page.organiser.create_album_from_folder(folder, paths);
        for (name, is_with_sub_folders, folder_action) in [
            ("folder-to-album", false, make_album),
            ("folder-tree-to-album", true, make_album),
            ("folder-rename", false, |library_page, _, paths| {
                library_page.organiser.open_rename_dialog(paths)
            }),
            ("folder-export", false, |library_page, _, paths| {
                library_page.organiser.open_export_dialog(paths)
            }),
        ] {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, target| {
                let Some(library_page) = weak.upgrade() else { return };
                let Some(folder) = target.and_then(|target| target.get::<String>()).map(PathBuf::from) else {
                    return;
                };
                let pictures = if is_with_sub_folders {
                    match library::folder_node(&library_page.conn, &folder) {
                        Ok(Some(node)) => {
                            library::pictures_below(&library_page.conn, &node, library_page.sort.get())
                        }
                        result => result.map(|_| vec![]),
                    }
                } else {
                    library::pictures_in(
                        &library_page.conn,
                        &View::Folder(folder.clone()),
                        library_page.sort.get(),
                    )
                };
                let paths: Vec<PathBuf> =
                    pictures.unwrap_or_default().into_iter().map(|picture| picture.path).collect();
                if paths.is_empty() {
                    return library_page.organiser.tell_user(&t!("empty.folder", name = folder.display()));
                }
                folder_action(&library_page, &folder, paths);
            });
            group.add_action(&action);
        }
        // The pictures, not the sub-folders' tiles before them.
        add_action("select-all", |library_page| {
            let tile_count = library_page.tile_count();
            library_page.grid_selection.select_range(
                tile_count,
                library_page.grid_items.n_items() - tile_count,
                true,
            );
        });
        self.add_album_actions(&group);
        self.add_sub_album_action(&group);
        // Sorting: by what (library.sort: "taken", "name" …), and whether in reverse (library.sort-reverse).
        // Both are kept in the settings.
        let sort = self.sort.get();
        let sort_by_action = gio::SimpleAction::new_stateful(
            "sort",
            Some(glib::VariantTy::STRING),
            &sort.by.key().to_variant(),
        );
        let weak = Rc::downgrade(self);
        sort_by_action.connect_change_state(move |action, value| {
            let Some(library_page) = weak.upgrade() else { return };
            let Some(sort_by) = value.and_then(|variant| variant.str()).and_then(library::SortBy::from_key)
            else {
                return;
            };
            action.set_state(&sort_by.key().to_variant());
            library_page.set_sort(library::Sort { by: sort_by, ..library_page.sort.get() });
        });
        group.add_action(&sort_by_action);
        let weak = Rc::downgrade(self);
        group.add_action(&ui::new_switch_action("sort-reverse", sort.is_reversed, move |reverse| {
            let Some(library_page) = weak.upgrade() else { return };
            library_page.set_sort(library::Sort { is_reversed: reverse, ..library_page.sort.get() });
        }));
        add_action("export", |library_page| library_page.show_library_export_dialog());
        add_action("import", |library_page| library_page.show_library_import_dialog());
        add_action("import-pictures", |library_page| library_page.organiser.open_import_dialog());
        // The settings in the ☰ menu. `sidecars`: write ratings and tags to files next to the pictures too, for
        // other programs.
        use apertiph_core::settings;
        group.add_action(&ui::new_switch_action(
            "sidecars",
            settings::writes_sidecars(),
            settings::set_writes_sidecars,
        ));
        group.add_action(&ui::new_switch_action(
            "import-move",
            settings::import_moves_files(),
            settings::set_import_moves_files,
        ));
        group.add_action(&ui::new_switch_action(
            "places-online",
            settings::looks_up_places_online(),
            settings::set_looks_up_places_online,
        ));
        for tab in LibraryTab::ALL {
            group.add_action(&ui::new_action(&format!("tab-{}", tab.id()), self, move |library_page| {
                library_page.tab_stack.set_visible_child_name(tab.id());
                library_page.organiser.announce(&t!("tab.spoken", name = tab.title()));
            }));
        }
        self.page.insert_action_group("library", Some(&group));
        self.page.add_controller(crate::keys::page_key_controller("library."));

        // The picture actions act on the pictures chosen in the grid, else on the one with the focus.
        let weak = Rc::downgrade(self);
        let weak_for_album = Rc::downgrade(self);
        let picture_actions = self.organiser.picture_actions(
            move || {
                weak.upgrade()
                    .map(|library_page| library_page.paths_for_action())
                    .unwrap_or_else(|| Ok(vec![]))
            },
            move || match weak_for_album.upgrade()?.shown_view.borrow().0 {
                View::Album(album_id) => Some(album_id),
                _ => None,
            },
        );
        self.page.insert_action_group("pic", Some(&picture_actions));
        *self.picture_actions.borrow_mut() = Some(picture_actions);
        self.page.add_controller(crate::keys::page_key_controller("pic."));
        let key_controller = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        key_controller.connect_key_pressed(move |_, key, _, modifier_state| {
            let Some(library_page) = weak.upgrade() else { return glib::Propagation::Proceed };
            let modifiers = modifier_state & gtk::accelerator_get_default_mod_mask();
            let is_menu_key = (key == gdk::Key::Menu && modifiers.is_empty())
                || (key == gdk::Key::F10 && modifiers == gdk::ModifierType::SHIFT_MASK);
            if is_menu_key && library_page.open_focused_cell_menu() {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        self.page.add_controller(key_controller);
    }

    fn show_add_folder_dialog(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder().title(t!("library.add_folder_title")).modal(true).build();
        let library_page = self.clone();
        glib::spawn_future_local(async move {
            if let Some(path) = dialog
                .select_folder_future(Some(&library_page.window))
                .await
                .ok()
                .and_then(|file| file.path())
            {
                library_page.add_root(path);
            }
        });
    }

    pub(super) fn set_sort(&self, sort: library::Sort) {
        if sort != self.sort.get() {
            self.sort.set(sort);
            apertiph_core::settings::set_sort(sort);
            self.show_pictures();
        }
    }

    /// How many pictures are chosen.
    pub(super) fn chosen_count(&self) -> u64 {
        // (Tiles are never chosen: see `connect_focus`.)
        self.grid_selection.selection().size()
    }

    pub(super) fn chosen_paths(&self) -> Vec<PathBuf> {
        self.first_chosen_pictures(u64::MAX).into_iter().map(|picture| picture.path).collect()
    }

    /// The pictures chosen, but no more than the first `limit`.
    pub(super) fn first_chosen_pictures(&self, limit: u64) -> Vec<Picture> {
        let selection = self.grid_selection.selection();
        (0..selection.size().min(limit))
            .filter_map(|i| self.grid_items.item(selection.nth(i as u32)))
            .filter_map(|item| picture_of(&item))
            .collect()
    }

    pub(super) fn add_root(&self, path: PathBuf) {
        // Go to All Pictures, where the new ones appear as they are found. This is done before the scan, so
        // that what the user chooses meanwhile stays chosen.
        self.set_shown_view(View::AllPictures, t!("place.all"));
        self.refresh();
        self.scanner.send(ScannerCommand::AddRoot(path));
    }

    fn toml_filters() -> gio::ListStore {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(&t!("transfer.filter")));
        filter.add_suffix("toml");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        filters
    }

    /// Asks for a file, and writes ratings, favourites, tags and albums to it.
    fn show_library_export_dialog(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder()
            .title(t!("transfer.export_title"))
            .accept_label(t!("transfer.export"))
            .initial_name("apertiph-library.toml")
            .filters(&Self::toml_filters())
            .modal(true)
            .build();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(library_page) = weak.upgrade() else { return };
            if let Some(path) =
                dialog.save_future(Some(&library_page.window)).await.ok().and_then(|file| file.path())
            {
                library_page.export_library(path);
            }
        });
    }

    pub fn export_library(self: &Rc<Self>, path: PathBuf) {
        self.organiser.run_to_end(|organiser| async move {
            let result = gio::spawn_blocking(move || commands::export_library(&path))
                .await
                .unwrap_or_else(|_| Ok(t!("error.stumbled")));
            match result {
                Ok(text) => organiser.tell_user(&text),
                Err(e) => organiser.tell_user(&t!("transfer.couldnt_export", error = e)),
            }
        });
    }

    /// Asks for a file that was exported so, and adds its marks to the library. Nothing is taken away.
    fn show_library_import_dialog(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder()
            .title(t!("transfer.import_title"))
            .accept_label(t!("transfer.import"))
            .filters(&Self::toml_filters())
            .modal(true)
            .build();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(library_page) = weak.upgrade() else { return };
            if let Some(path) =
                dialog.open_future(Some(&library_page.window)).await.ok().and_then(|file| file.path())
            {
                library_page.import_library(path);
            }
        });
    }

    fn import_library(self: &Rc<Self>, path: PathBuf) {
        self.organiser.run_to_end(|organiser| async move {
            let result = gio::spawn_blocking(move || commands::import_library(&path))
                .await
                .unwrap_or_else(|_| Ok(t!("error.stumbled")));
            match result {
                Ok(text) => {
                    organiser.tell_user(&text);
                    organiser.notify_marks_changed();
                }
                Err(e) => organiser.tell_user(&t!("transfer.couldnt_import", error = e)),
            }
        });
    }

    pub(super) fn chosen_sidebar_entry(&self) -> Option<SidebarEntry> {
        self.sidebar_selection.selected_item().and_then(|row| sidebar_entry_of(&row))
    }

    pub(super) fn confirm_remove_folder(self: &Rc<Self>) {
        let Some(SidebarEntry::Folder { node, is_root: true }) = self.chosen_sidebar_entry() else { return };
        let name = SidebarEntry::Folder { node: node.clone(), is_root: true }.label();
        let (weak, window) = (Rc::downgrade(self), self.window.clone());
        glib::spawn_future_local(async move {
            let (heading, body) = (t!("library.remove_title", name = name), t!("library.remove_body"));
            if !ui::confirm(&window, &heading, &body, &t!("library.remove"), ui::ReturnKeyAction::Cancels)
                .await
            {
                return;
            }
            let Some(library_page) = weak.upgrade() else { return };
            // (Once the folder is gone, `refresh` shows something else.)
            library_page.scanner.send(ScannerCommand::RemoveRoot(node.path));
        });
    }

    pub(super) fn is_album_shown(&self) -> bool {
        matches!(self.shown_view.borrow().0, View::Album(_))
    }

    /// Shows only what can be done now: the buttons for chosen pictures (rotate, Rename…, Export…), and a ☰
    /// menu made for what is chosen and shown.
    pub(super) fn update_controls(&self) {
        let are_pictures_chosen = self.chosen_count() > 0;
        let tile_count = self.tile_count();
        let are_pictures_shown = self.grid_items.n_items() > tile_count;
        let shown_folder = match &self.shown_view.borrow().0 {
            View::Folder(folder) if are_pictures_shown || tile_count > 0 => {
                Some(ShownFolder { path: folder.clone(), has_sub_folder_pictures: tile_count > 0 })
            }
            _ => None,
        };
        let shown_album_id = match self.shown_view.borrow().0 {
            View::Album(album_id) => Some(album_id),
            _ => None,
        };
        let picture_menu_context = self.picture_menu_context();
        let has_file = !picture_menu_context.is_missing;
        let albums_to_go_to = self.albums_to_go_to();
        let menu_state = MenuState {
            are_pictures_chosen,
            picture_menu_context,
            are_pictures_shown,
            shown_folder,
            shown_album_id,
            albums_to_go_to,
        };
        if *self.menu_state.borrow() != menu_state {
            self.menu_button.set_menu_model(Some(&build::library_menu(&menu_state)));
            *self.menu_state.borrow_mut() = menu_state;
        }
        self.turn_buttons.set_reveal_child(are_pictures_chosen && has_file);
        self.rename_export_buttons.set_reveal_child(self.chosen_count() > 1 && has_file);
    }

    pub(super) fn update_remove_folder_button(&self) {
        let is_root = matches!(self.chosen_sidebar_entry(), Some(SidebarEntry::Folder { is_root: true, .. }));
        self.remove_folder_action.set_enabled(is_root);
        self.remove_folder_button.set_visible(is_root);
        let is_album_shown = self.is_album_shown();
        if let Some(group) = self.picture_actions.borrow().as_ref() {
            ui::set_action_enabled(group, "remove-from-album", is_album_shown);
        }
        self.update_controls();
    }
}
