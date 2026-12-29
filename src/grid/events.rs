//! What the library page does when something happens: the scanner found something, a thumbnail is made, the
//! organiser changed the library, or the user clicks or presses a key in the sidebar.

use super::*;

impl LibraryPage {
    pub(super) fn connect_signals(
        self: &Rc<Self>,
        scanner_events: async_channel::Receiver<ScannerEvent>,
        thumbnail_receiver: async_channel::Receiver<MadeThumbnail>,
    ) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(event) = scanner_events.recv().await {
                let Some(library_page) = weak.upgrade() else { return };
                match event {
                    ScannerEvent::Scanning(is_busy) => library_page.busy_spinner.set_visible(is_busy),
                    ScannerEvent::LibraryChanged => library_page.refresh_when_shown(),
                    ScannerEvent::Misnamed(paths) => library_page.organiser.offer_to_repair_names(paths),
                    ScannerEvent::Error(e) => glib::g_warning!("apertiph", "library: {e}"),
                    ScannerEvent::LibraryDamaged(e) => library_page.organiser.handle_damaged_library(&e),
                    ScannerEvent::BackupFailed(e) => {
                        library_page.organiser.tell_user_later(&t!("backup.failed", error = e))
                    }
                }
            }
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(MadeThumbnail { path, image, turns, edits }) = thumbnail_receiver.recv().await {
                let Some(library_page) = weak.upgrade() else { return };
                library_page.thumbnail_loader.remove_request(&path);
                // Turned, or edited, since it was read.
                if library_page.organiser.turn_log.turns_now(&path) != Some(turns)
                    || library_page.edits_of(&path) != edits
                {
                    library_page.request_shown_thumbnails(&HashSet::from([path]));
                    continue;
                }
                library_page.set_readable(&path, image.is_ok());
                let texture: gdk::Paintable = match image {
                    Ok(image) => {
                        let (w, h) = image.dimensions();
                        let pixels = glib::Bytes::from_owned(image.into_raw());
                        gdk::MemoryTexture::new(
                            w as i32,
                            h as i32,
                            gdk::MemoryFormat::R8g8b8a8,
                            &pixels,
                            w as usize * 4,
                        )
                        .upcast()
                    }
                    Err(_) => library_page.broken_icon(),
                };
                library_page.thumbnail_textures.borrow_mut().insert(path.clone(), texture.clone());
                if let Some(widgets) = library_page.thumbnail_widgets.borrow().get(&path) {
                    for widget in widgets.iter().filter_map(|weak_widget| weak_widget.upgrade()) {
                        widget.set_paintable(Some(&texture));
                    }
                }
            }
        });
        let weak = Rc::downgrade(self);
        self.sidebar_selection.connect_selected_notify(move |selection| {
            let Some(library_page) = weak.upgrade() else { return };
            if library_page.is_rebuilding_sidebar.get() {
                return;
            }
            let Some(entry) = selection.selected_item().and_then(|row| sidebar_entry_of(&row)) else {
                return;
            };
            let Some(view) = entry.view() else { return };
            library_page.set_shown_view(view, entry.label());
            library_page.update_remove_folder_button();
            library_page.show_sidebar_choice();
        });
        let weak = Rc::downgrade(self);
        self.tab_stack.connect_visible_child_name_notify(move |tab_stack| {
            let Some(library_page) = weak.upgrade() else { return };
            if let Some(tab) = tab_stack.visible_child_name().and_then(|tab_id| LibraryTab::from_id(&tab_id))
            {
                library_page.show_tab(tab);
            }
        });
        // `max-columns` is set to the number of columns that fit. GTK keeps cells for about 32 rows of
        // `max-columns`, so with 30, every picture of a folder got a cell at once.
        if let Some(adjustment) = self.grid.hadjustment() {
            let grid = self.grid.clone();
            adjustment.connect_page_size_notify(move |adjustment| {
                let cell_width = grid
                    .first_child()
                    .map(|cell| cell.measure(gtk::Orientation::Horizontal, -1).0)
                    .filter(|&width| width > 0)
                    .unwrap_or(192);
                let column_count = ((adjustment.page_size() as i32) / cell_width).clamp(1, 30) as u32;
                if grid.max_columns() != column_count {
                    grid.set_max_columns(column_count);
                }
            });
        }
        // The thumbnail loader is told where the grid is scrolled to: those pictures come first.
        if let Some(adjustment) = self.grid.vadjustment() {
            let weak = Rc::downgrade(self);
            adjustment.connect_value_changed(move |adjustment| {
                let Some(library_page) = weak.upgrade() else { return };
                let item_count = library_page.grid_items.n_items() as f64;
                let first_visible_position = if adjustment.upper() > 0.0 {
                    adjustment.value() / adjustment.upper() * item_count
                } else {
                    0.0
                };
                library_page.thumbnail_loader.set_first_visible_position(first_visible_position as u32);
            });
        }
        // Return opens or closes a heading (which has no pictures of its own). On any other row, Return and a
        // click go on to its pictures, if the sidebar shows alone.
        let split_view = self.split_view.clone();
        let row_click = gtk::GestureClick::new();
        row_click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let sidebar_list = self.sidebar_list.clone();
        row_click.connect_released(move |_, _, x, y| {
            let row = sidebar_list
                .pick(x, y, gtk::PickFlags::DEFAULT)
                .and_then(|widget| sidebar_row_of(&widget, &sidebar_list));
            if row
                .and_then(|row| sidebar_entry_of(row.upcast_ref()))
                .is_some_and(|entry| entry.view().is_some())
                && split_view.is_collapsed()
            {
                split_view.set_show_content(true);
            }
        });
        self.sidebar_list.add_controller(row_click);
        let split_view = self.split_view.clone();
        self.sidebar_list.connect_activate(move |sidebar_list, position| {
            let row =
                sidebar_list.model().and_then(|rows| rows.item(position)).and_downcast::<gtk::TreeListRow>();
            if let Some(row) = row.filter(|row| row.is_expandable()) {
                if sidebar_entry_of(row.upcast_ref()).is_some_and(|entry| entry.view().is_none()) {
                    row.set_expanded(!row.is_expanded());
                    return;
                }
            }
            if split_view.is_collapsed() {
                split_view.set_show_content(true);
            }
        });
        // Right opens a folder (or goes into it, open already), Left closes it (or goes up to
        // the one it's in); plus and minus open and close.
        let key_controller = gtk::EventControllerKey::new();
        key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let sidebar_list = self.sidebar_list.clone();
        key_controller.connect_key_pressed(move |_, key, _, modifiers| {
            use gtk::gdk::Key;
            if modifiers.intersects(gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::ALT_MASK) {
                return glib::Propagation::Proceed;
            }
            let Some(row) = focused_sidebar_row(&sidebar_list) else { return glib::Propagation::Proceed };
            let is_menu_key = (key == Key::Menu && modifiers.is_empty())
                || (key == Key::F10 && modifiers == gtk::gdk::ModifierType::SHIFT_MASK);
            if is_menu_key {
                // On the list (a row's widgets are reused), at the focused row's middle.
                let focus = sidebar_list.root().and_then(|root| gtk::prelude::RootExt::focus(&root));
                let menu_point = focus
                    .and_then(|widget| widget.compute_bounds(&sidebar_list))
                    .map(|bounds| bounds.center());
                if let (Some(menu), Some(menu_point)) = (sidebar_entry_menu(row.upcast_ref()), menu_point) {
                    crate::organise::open_popup_menu(
                        &sidebar_list,
                        &menu,
                        menu_point.x() as f64,
                        menu_point.y() as f64,
                    );
                }
                return glib::Propagation::Stop;
            }
            let is_open = row.is_expandable() && row.is_expanded();
            match key {
                Key::Right | Key::KP_Right if row.is_expandable() && !is_open => row.set_expanded(true),
                Key::Right | Key::KP_Right if is_open => focus_sidebar_row(&sidebar_list, row.position() + 1),
                Key::plus | Key::KP_Add if row.is_expandable() => row.set_expanded(true),
                Key::Left | Key::KP_Left if is_open => row.set_expanded(false),
                Key::Left | Key::KP_Left => match row.parent() {
                    Some(parent) => focus_sidebar_row(&sidebar_list, parent.position()),
                    None => return glib::Propagation::Proceed,
                },
                Key::minus | Key::KP_Subtract if is_open => row.set_expanded(false),
                Key::minus | Key::KP_Subtract => {
                    if let Some(parent) = row.parent() {
                        parent.set_expanded(false);
                        focus_sidebar_row(&sidebar_list, parent.position());
                    }
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.sidebar_list.add_controller(key_controller);
        // A right click or a long press on a row opens its menu.
        let sidebar_list = self.sidebar_list.clone();
        let open_row_menu = move |x: f64, y: f64| {
            let Some(row) = sidebar_list
                .pick(x, y, gtk::PickFlags::DEFAULT)
                .and_then(|widget| sidebar_row_of(&widget, &sidebar_list))
            else {
                return;
            };
            if let Some(menu) = sidebar_entry_menu(row.upcast_ref()) {
                crate::organise::open_popup_menu(&sidebar_list, &menu, x, y);
            }
        };
        let right_click = gtk::GestureClick::builder().button(gtk::gdk::BUTTON_SECONDARY).build();
        let open_on_click = open_row_menu.clone();
        right_click.connect_pressed(move |_, _, x, y| open_on_click(x, y));
        self.sidebar_list.add_controller(right_click);
        let long_press = gtk::GestureLongPress::new();
        long_press.set_touch_only(true);
        long_press.connect_pressed(move |_, x, y| open_row_menu(x, y));
        self.sidebar_list.add_controller(long_press);
        let weak = Rc::downgrade(self);
        self.organiser.connect_changed(move |change: &Change| {
            let Some(library_page) = weak.upgrade() else { return };
            match change {
                Change::LibraryReplaced => library_page.scanner.send(ScannerCommand::LibraryReplaced),
                Change::OutsideEntriesAdded => {
                    library_page.scanner.send(ScannerCommand::Scan { is_full: false, forced_folders: vec![] })
                }
                Change::Files { moved: renamed_files, .. } => {
                    library_page.focus_and_choice.borrow_mut().files_renamed(renamed_files)
                }
                Change::Trashed(paths) => library_page.focus_and_choice.borrow_mut().user_deleted(paths),
                Change::Undone { moved: renamed_files, pictures: paths, is_from_trash } => {
                    let mut focus_and_choice = library_page.focus_and_choice.borrow_mut();
                    focus_and_choice.files_renamed(renamed_files);
                    focus_and_choice.undo_restored(paths, *is_from_trash);
                }
                Change::Turned { turned: turned_paths, .. } => library_page.reload_edits(turned_paths),
                _ => {}
            }
            library_page.refresh_when_shown();
        });
    }
}

/// The sidebar row with the keyboard focus.
pub(super) fn focused_sidebar_row(sidebar_list: &gtk::ListView) -> Option<gtk::TreeListRow> {
    let focus = sidebar_list.root()?.focus()?;
    sidebar_row_of(&focus, sidebar_list)
}

/// The menu for a sidebar row, if it has one: a folder with pictures in it or below, or an album.
fn sidebar_entry_menu(row: &glib::Object) -> Option<gio::Menu> {
    match sidebar_entry_of(row)? {
        SidebarEntry::Folder { node, .. } if node.total_count() > 0 => {
            Some(build::folder_menu(&node.path, node.own_count > 0, !node.children.is_empty()))
        }
        SidebarEntry::View { view: View::Album(album_id), .. } => Some(build::album_menu(album_id)),
        _ => None,
    }
}

/// The sidebar row a widget in it belongs to.
fn sidebar_row_of(widget: &gtk::Widget, sidebar_list: &gtk::ListView) -> Option<gtk::TreeListRow> {
    if !widget.is_ancestor(sidebar_list) {
        return None;
    }
    let mut next_widget = Some(widget.clone());
    while let Some(widget) = next_widget {
        if let Some(expander) = widget.downcast_ref::<gtk::TreeExpander>() {
            return expander.list_row();
        }
        if let Some(expander) = widget.first_child().and_downcast::<gtk::TreeExpander>() {
            return expander.list_row();
        }
        next_widget = widget.parent();
    }
    None
}

/// Moves the focus to a sidebar row (without choosing it).
pub(super) fn focus_sidebar_row(sidebar_list: &gtk::ListView, position: u32) {
    sidebar_list.scroll_to(position, gtk::ListScrollFlags::FOCUS, None);
}
