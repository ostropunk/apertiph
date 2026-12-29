//! The grid's cells: each shows a picture's thumbnail, name and marks, or a sub-folder's tile. A cell asks for
//! its thumbnails when it is filled, and no longer needs them when it is emptied.

use super::*;
use apertiph_core::fsx::name_of;

fn small_icon(icon_name: &str) -> gtk::Image {
    gtk::Image::builder().icon_name(icon_name).pixel_size(12).build()
}

fn clear_marks(marks_box: &gtk::Box) {
    while let Some(mark) = marks_box.first_child() {
        marks_box.remove(&mark);
    }
}

impl LibraryPage {
    pub(super) fn setup_grid_factory(self: &Rc<Self>, factory: &gtk::SignalListItemFactory) {
        let weak = Rc::downgrade(self);
        factory.connect_setup(move |_, object| {
            let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else { return };
            let picture_widget = gtk::Picture::builder()
                .content_fit(gtk::ContentFit::Contain)
                .width_request(180)
                .height_request(180)
                .can_shrink(true)
                .build();
            let name_label = gtk::Label::builder()
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .max_width_chars(18)
                .css_classes(["caption"])
                .build();
            let cell = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(6)
                .margin_top(6)
                .margin_bottom(6)
                .build();
            let marks_box =
                gtk::Box::builder().spacing(2).halign(gtk::Align::Center).height_request(12).build();
            // For a sub-folder's tile: a drawn folder with four small pictures on it, two by two. It shows in
            // place of the picture and is as large, so the rows line up.
            let preview_grid = gtk::Grid::builder()
                .row_spacing(4)
                .column_spacing(4)
                .row_homogeneous(true)
                .column_homogeneous(true)
                .build();
            for i in 0..4 {
                let preview_widget = gtk::Picture::builder()
                    .content_fit(gtk::ContentFit::Cover)
                    .width_request(52)
                    .height_request(52)
                    .can_shrink(true)
                    .css_classes(["apertiph-folder-picture"])
                    .build();
                preview_grid.attach(&preview_widget, i % 2, i / 2, 1, 1);
            }
            let folder_tab = gtk::Box::builder()
                .halign(gtk::Align::Start)
                .width_request(52)
                .height_request(10)
                .css_classes(["apertiph-folder-tab"])
                .build();
            let folder_body = gtk::Box::builder().css_classes(["apertiph-folder-body"]).build();
            // A picture asks for its thumbnail's size: the clamps keep the four small.
            let width_clamp = adw::Clamp::builder()
                .maximum_size(112)
                .tightening_threshold(112)
                .child(&preview_grid)
                .build();
            let height_clamp = adw::Clamp::builder()
                .orientation(gtk::Orientation::Vertical)
                .maximum_size(112)
                .tightening_threshold(112)
                .child(&width_clamp)
                .build();
            folder_body.append(&height_clamp);
            let folder_widget = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .vexpand(true)
                .build();
            folder_widget.append(&folder_tab);
            folder_widget.append(&folder_body);
            let tile_widget = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .width_request(180)
                .height_request(180)
                .visible(false)
                .build();
            tile_widget.append(&folder_widget);
            cell.append(&picture_widget);
            cell.append(&tile_widget);
            cell.append(&name_label);
            cell.append(&marks_box);
            // A right click or a long press opens the picture menu. If this picture isn't among those
            // chosen, it is chosen first.
            let right_click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
            let (weak_page, weak_item, weak_cell) = (weak.clone(), list_item.downgrade(), cell.downgrade());
            right_click.connect_pressed(move |gesture, _, x, y| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if let (Some(library_page), Some(list_item), Some(cell)) =
                    (weak_page.upgrade(), weak_item.upgrade(), weak_cell.upgrade())
                {
                    library_page.open_cell_menu(&list_item, &cell, x, y);
                }
            });
            cell.add_controller(right_click);
            let long_press = gtk::GestureLongPress::builder().touch_only(true).build();
            let (weak_page, weak_item, weak_cell) = (weak.clone(), list_item.downgrade(), cell.downgrade());
            long_press.connect_pressed(move |_, x, y| {
                if let (Some(library_page), Some(list_item), Some(cell)) =
                    (weak_page.upgrade(), weak_item.upgrade(), weak_cell.upgrade())
                {
                    library_page.open_cell_menu(&list_item, &cell, x, y);
                }
            });
            cell.add_controller(long_press);
            // A click on a picture leaves only that one chosen. A sub-folder's tile can't be chosen, so a click
            // on it leaves nothing chosen.
            let primary_click = gtk::GestureClick::new();
            let (weak_page, weak_item) = (weak.clone(), list_item.downgrade());
            primary_click.connect_pressed(move |gesture, _, _, _| {
                let is_plain =
                    (gesture.current_event_state() & gtk::accelerator_get_default_mod_mask()).is_empty();
                let (Some(library_page), Some(list_item)) =
                    (weak_page.upgrade(), weak_item.upgrade().filter(|_| is_plain))
                else {
                    return;
                };
                if list_item.item().is_some_and(|item| tile_of(&item).is_some()) {
                    library_page.grid_selection.unselect_all();
                }
            });
            cell.add_controller(primary_click);
            list_item.set_child(Some(&cell));
            if let Some(library_page) = weak.upgrade() {
                let mut list_items = library_page.list_items.borrow_mut();
                list_items.retain(|weak_item| weak_item.upgrade().is_some());
                list_items.push(list_item.downgrade());
            }
        });
        let weak = Rc::downgrade(self);
        factory.connect_bind(move |_, object| {
            let Some(library_page) = weak.upgrade() else { return };
            let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else { return };
            let Some(item) = list_item.item() else { return };
            let Some(cell) = list_item.child().and_downcast::<gtk::Box>() else { return };
            let Some((picture_widget, tile_widget, name_label, marks_box)) = cell_widgets(&cell) else {
                return;
            };
            library_page
                .tile_cells
                .borrow_mut()
                .retain(|(weak_cell, _)| weak_cell.upgrade().is_some_and(|tile_cell| tile_cell != cell));
            list_item.set_selectable(tile_of(&item).is_none());
            if let Some(tile) = tile_of(&item) {
                library_page.tile_cells.borrow_mut().push((cell.downgrade(), tile.clone()));
                picture_widget.set_visible(false);
                tile_widget.set_visible(true);
                name_label.set_label(&tile.name);
                clear_marks(&marks_box);
                let picture_count_text = pictures_text(tile.picture_count);
                marks_box.append(&small_icon("apertiph-folder-symbolic"));
                list_item.set_accessible_label(&t!(
                    "cell.folder_spoken",
                    name = tile.name,
                    pictures = picture_count_text
                ));
                for (i, preview_widget) in preview_widgets(&tile_widget).into_iter().enumerate() {
                    match tile.preview_paths.get(i) {
                        Some(path) => {
                            library_page.show_thumbnail(&preview_widget, path, list_item.position())
                        }
                        None => preview_widget.set_paintable(None::<&gdk::Paintable>),
                    }
                }
                return;
            }
            let Some(picture) = picture_of(&item) else { return };
            picture_widget.set_visible(true);
            tile_widget.set_visible(false);
            let name = name_of(&picture.path);
            name_label.set_label(&name);
            picture_widget.set_alternative_text(Some(&name));
            library_page.show_marks(list_item, &marks_box, &picture);
            if picture.is_missing {
                picture_widget.set_paintable(Some(&library_page.broken_icon()));
            } else {
                library_page.show_thumbnail(&picture_widget, &picture.path, list_item.position());
            }
        });
        let weak = Rc::downgrade(self);
        factory.connect_unbind(move |_, object| {
            let Some(library_page) = weak.upgrade() else { return };
            let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else { return };
            let (Some(item), Some(cell)) = (list_item.item(), list_item.child().and_downcast::<gtk::Box>())
            else {
                return;
            };
            library_page
                .tile_cells
                .borrow_mut()
                .retain(|(weak_cell, _)| weak_cell.upgrade().is_some_and(|tile_cell| tile_cell != cell));
            let Some((picture_widget, tile_widget, ..)) = cell_widgets(&cell) else { return };
            let shown_thumbnails: Vec<(PathBuf, gtk::Picture)> = match (tile_of(&item), picture_of(&item)) {
                (Some(tile), _) => {
                    tile.preview_paths.into_iter().zip(preview_widgets(&tile_widget)).collect()
                }
                (_, Some(picture)) => vec![(picture.path, picture_widget)],
                _ => vec![],
            };
            let mut thumbnail_widgets = library_page.thumbnail_widgets.borrow_mut();
            for (path, widget) in shown_thumbnails {
                if let Some(widgets) = thumbnail_widgets.get_mut(&path) {
                    widgets.retain(|weak_widget| {
                        weak_widget.upgrade().is_some_and(|other_widget| other_widget != widget)
                    });
                    if widgets.is_empty() {
                        thumbnail_widgets.remove(&path);
                        library_page.thumbnail_loader.remove_request(&path);
                    }
                }
            }
        });
        let weak = Rc::downgrade(self);
        self.grid.connect_activate(move |_, position| {
            let Some(library_page) = weak.upgrade() else { return };
            // A tile: show its folder, as the sidebar does.
            if let Some(tile) = library_page.grid_items.item(position).and_then(|item| tile_of(&item)) {
                library_page.show_view(View::Folder(tile.path), tile.name);
                return;
            }
            if let Some(missing_picture) = library_page
                .grid_items
                .item(position)
                .and_then(|item| picture_of(&item))
                .filter(|picture| picture.is_missing)
            {
                return library_page.organiser.tell_files_missing(&[missing_picture.path]);
            }
            let (files, start_index) = library_page.files_and_start_index(position);
            if let Some(open_pictures) = library_page.on_open.borrow().as_ref() {
                open_pictures(files, start_index);
            }
        });
    }

    /// What the picture menu can do with what is chosen.
    pub(super) fn picture_menu_context(&self) -> crate::organise::PictureMenuContext {
        // The first ones are enough to tell whether it is more than one, and whether one is misnamed.
        let chosen_pictures = self.first_chosen_pictures(crate::organise::MISNAMED_CHECK_LIMIT as u64);
        let (are_several_chosen, is_any_chosen) = (chosen_pictures.len() > 1, !chosen_pictures.is_empty());
        let chosen_paths: Vec<PathBuf> = chosen_pictures
            .into_iter()
            .filter(|picture| !picture.is_missing)
            .map(|picture| picture.path)
            .collect();
        let are_all_missing = is_any_chosen && chosen_paths.is_empty();
        crate::organise::PictureMenuContext {
            is_in_album: self.is_album_shown(),
            has_many: are_several_chosen,
            is_missing: are_all_missing,
            can_turn: !are_all_missing,
            can_edit: crate::organise::can_edit(&chosen_paths),
            has_misnamed: crate::organise::has_misnamed(&chosen_paths),
        }
    }

    fn picture_menu(&self) -> gio::Menu {
        crate::organise::picture_menu(self.picture_menu_context(), &self.albums_to_go_to())
    }

    /// Shows a picture's marks under it (missing, outside the library, edited, favourite, rating), and tells a
    /// screen reader of them.
    fn show_marks(&self, list_item: &gtk::ListItem, marks_box: &gtk::Box, picture: &Picture) {
        clear_marks(marks_box);
        if picture.is_missing {
            marks_box
                .append(&gtk::Label::builder().label(t!("cell.missing")).css_classes(["caption"]).build());
        }
        if picture.is_outside {
            let icon = small_icon("apertiph-outside-symbolic");
            icon.set_tooltip_text(Some(&t!("cell.outside_note")));
            marks_box.append(&icon);
        }
        if picture.has_edits {
            let icon = small_icon("apertiph-pencil-symbolic");
            icon.set_tooltip_text(Some(&t!("cell.edited_note")));
            marks_box.append(&icon);
        }
        if picture.is_favourite {
            marks_box.append(&small_icon("apertiph-heart-symbolic"));
        }
        for _ in 0..picture.rating {
            marks_box.append(&small_icon("apertiph-star-symbolic"));
        }
        list_item.set_accessible_label(&self.spoken_text(picture));
    }

    /// Shows the marks again in every cell: GTK isn't told when a picture's marks change inside its list item.
    pub(super) fn refresh_marks(&self) {
        for list_item in self.list_items.borrow().iter().filter_map(|weak_item| weak_item.upgrade()) {
            let Some(picture) = list_item.item().and_then(|item| picture_of(&item)) else { continue };
            let Some(cell) = list_item.child().and_downcast::<gtk::Box>() else { continue };
            let Some((_, _, _, marks_box)) = cell_widgets(&cell) else { continue };
            self.show_marks(&list_item, &marks_box, &picture);
        }
    }

    /// What a screen reader says of a picture in the grid.
    pub(super) fn spoken_text(&self, picture: &Picture) -> String {
        let mut spoken_text =
            t!("cell.spoken", name = name_of(&picture.path), date = date_text(picture.date));
        let mut add_text =
            |added_text: String| spoken_text = t!("cell.and", text = spoken_text, more = added_text);
        if picture.is_missing {
            add_text(t!("cell.missing_spoken"));
        } else if self.unreadable_pictures.borrow().contains(&picture.path) {
            add_text(t!("cell.unreadable"));
        }
        if picture.is_outside {
            add_text(t!("cell.outside"));
        }
        if picture.has_edits {
            add_text(t!("cell.edited"));
        }
        if picture.is_favourite {
            add_text(t!("cell.favourite"));
        }
        if picture.rating > 0 {
            add_text(tn!("menu.stars", picture.rating));
        }
        spoken_text
    }

    /// Notes whether a picture could be read for its thumbnail. If not, its cell tells a screen reader so.
    pub(super) fn set_readable(&self, path: &Path, can_be_read: bool) {
        let has_changed = if can_be_read {
            self.unreadable_pictures.borrow_mut().remove(path)
        } else {
            self.unreadable_pictures.borrow_mut().insert(path.to_path_buf())
        };
        if !has_changed {
            return;
        }
        for list_item in self.list_items.borrow().iter().filter_map(|weak_item| weak_item.upgrade()) {
            if let Some(picture) =
                list_item.item().and_then(|item| picture_of(&item)).filter(|picture| picture.path == path)
            {
                list_item.set_accessible_label(&self.spoken_text(&picture));
            }
        }
    }

    /// Opens the menu of a cell's picture (or of its sub-folder), at (x, y) in `cell`.
    pub(super) fn open_cell_menu(&self, list_item: &gtk::ListItem, cell: &gtk::Box, x: f64, y: f64) {
        let position = list_item.position();
        if position == gtk::INVALID_LIST_POSITION {
            return;
        }
        if let Some(tile) = self.grid_items.item(position).and_then(|item| tile_of(&item)) {
            self.grid_selection.unselect_all();
            self.grid.scroll_to(position, gtk::ListScrollFlags::FOCUS, None);
            self.sync_choice_and_focus();
            self.open_menu_at(
                cell,
                &build::folder_menu(&tile.path, tile.has_own_pictures, tile.has_sub_folder_pictures),
                x,
                y,
            );
            return;
        }
        if !self.grid_selection.is_selected(position) {
            self.grid_selection.select_item(position, true);
        }
        // When the menu closes, the arrow keys go on from here.
        self.grid.scroll_to(position, gtk::ListScrollFlags::FOCUS, None);
        self.grid.grab_focus();
        self.sync_choice_and_focus();
        self.open_menu_at(cell, &self.picture_menu(), x, y);
    }

    /// Opens a menu at (x, y) in `widget`, which is in the grid. The menu belongs to the grid, not to the cell:
    /// when the list changes, also while the menu is open, cells go or show another picture.
    fn open_menu_at(&self, widget: &impl IsA<gtk::Widget>, menu: &gio::Menu, x: f64, y: f64) {
        let point = gtk::graphene::Point::new(x as f32, y as f32);
        let Some(grid_point) = widget.as_ref().compute_point(&self.grid, &point) else { return };
        crate::organise::open_popup_menu(&self.grid, menu, grid_point.x() as f64, grid_point.y() as f64);
    }

    /// Opens the menu of the cell with the focus (for Menu and Shift+F10). False if the focus isn't in the
    /// grid.
    pub(super) fn open_focused_cell_menu(&self) -> bool {
        let Some(focus) = gtk::prelude::GtkWindowExt::focus(&self.window) else { return false };
        if !focus.is_ancestor(&self.grid) {
            return false;
        }
        let (w, h) = (focus.width() as f64, focus.height() as f64);
        // The focus on a sub-folder's tile: its own menu.
        let tile = self.tile_cells.borrow().iter().find_map(|(weak_cell, tile)| {
            weak_cell
                .upgrade()
                .filter(|cell| cell.is_ancestor(&focus) || *cell == focus || focus.is_ancestor(cell))
                .map(|_| tile.clone())
        });
        if let Some(tile) = tile {
            self.open_menu_at(
                &focus,
                &build::folder_menu(&tile.path, tile.has_own_pictures, tile.has_sub_folder_pictures),
                w / 2.0,
                h / 2.0,
            );
            return true;
        }
        // If nothing is chosen, the picture with the focus is chosen, as on a right click.
        if let Err(reason) = self.paths_for_action() {
            self.organiser.tell_user(&reason);
            return true;
        }
        if self.chosen_count() == 0 {
            let Some(list_item) = self.focused_list_item() else { return false };
            self.grid_selection.select_item(list_item.position(), true);
            self.sync_choice_and_focus();
        }
        self.open_menu_at(&focus, &self.picture_menu(), w / 2.0, h / 2.0);
        true
    }

    /// Shows a thumbnail in `widget`: at once if it is in memory, else it is asked for. `position` is the
    /// cell's, so that those on the screen are made first.
    fn show_thumbnail(&self, widget: &gtk::Picture, path: &Path, position: u32) {
        self.thumbnail_widgets.borrow_mut().entry(path.to_path_buf()).or_default().push(widget.downgrade());
        let kept_texture = self.thumbnail_textures.borrow().by_path.get(path).cloned();
        match kept_texture {
            Some(texture) => widget.set_paintable(Some(&texture)),
            None => {
                widget.set_paintable(None::<&gdk::Paintable>);
                self.thumbnail_loader.request(path, position, self.edits_of(path));
            }
        }
    }

    /// What the grid shows for a picture it can't make a thumbnail of.
    pub(super) fn broken_icon(&self) -> gdk::Paintable {
        let theme = gtk::IconTheme::for_display(&WidgetExt::display(&self.window));
        theme
            .lookup_icon(
                "apertiph-picture-missing-symbolic",
                &[],
                64,
                1,
                gtk::TextDirection::None,
                gtk::IconLookupFlags::empty(),
            )
            .upcast()
    }
}

/// A cell's widgets: the picture, the sub-folder's tile, the name, the marks. (Found from the first on: GTK
/// may put other widgets, such as a menu, after them.)
fn cell_widgets(cell: &gtk::Box) -> Option<(gtk::Picture, gtk::Box, gtk::Label, gtk::Box)> {
    let picture_widget = cell.first_child().and_downcast::<gtk::Picture>()?;
    let tile_widget = picture_widget.next_sibling().and_downcast::<gtk::Box>()?;
    let name_label = tile_widget.next_sibling().and_downcast::<gtk::Label>()?;
    let marks_box = name_label.next_sibling().and_downcast::<gtk::Box>()?;
    Some((picture_widget, tile_widget, name_label, marks_box))
}

/// The four pictures of a sub-folder's tile (folder › body › clamps › grid), in reading order.
fn preview_widgets(tile_widget: &gtk::Box) -> Vec<gtk::Picture> {
    let height_clamp = tile_widget
        .first_child()
        .and_then(|folder_widget| folder_widget.last_child())
        .and_then(|folder_body| folder_body.first_child());
    let preview_grid = height_clamp
        .and_then(|height_clamp| height_clamp.first_child())
        .and_then(|width_clamp| width_clamp.first_child());
    let Some(preview_grid) = preview_grid.and_downcast::<gtk::Grid>() else { return vec![] };
    (0..4).filter_map(|i| preview_grid.child_at(i % 2, i / 2).and_downcast::<gtk::Picture>()).collect()
}
