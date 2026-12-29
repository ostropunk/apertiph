//! The grid's cells: a thumbnail and the file name; thumbnails asked for while a cell is shown.

use super::*;
use crate::fsx::name_of;

fn small_icon(name: &str) -> gtk::Image {
    gtk::Image::builder().icon_name(name).pixel_size(12).build()
}

fn clear(marks: &gtk::Box) {
    while let Some(c) = marks.first_child() {
        marks.remove(&c);
    }
}

impl LibraryView {
    pub(super) fn setup_grid_factory(self: &Rc<Self>, factory: &gtk::SignalListItemFactory) {
        let weak = Rc::downgrade(self);
        factory.connect_setup(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let picture = gtk::Picture::builder()
                .content_fit(gtk::ContentFit::Contain)
                .width_request(180)
                .height_request(180)
                .can_shrink(true)
                .build();
            let label = gtk::Label::builder()
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .max_width_chars(18)
                .css_classes(["caption"])
                .build();
            let b = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(6)
                .margin_top(6)
                .margin_bottom(6)
                .build();
            let marks = gtk::Box::builder().spacing(2).halign(gtk::Align::Center).height_request(12).build();
            // A sub-folder's tile: a folder with four of its pictures on it, two by two, small,
            // in place of the picture (the same room, so the rows line up).
            let grid = gtk::Grid::builder()
                .row_spacing(4)
                .column_spacing(4)
                .row_homogeneous(true)
                .column_homogeneous(true)
                .build();
            for i in 0..4 {
                let p = gtk::Picture::builder()
                    .content_fit(gtk::ContentFit::Cover)
                    .width_request(52)
                    .height_request(52)
                    .can_shrink(true)
                    .css_classes(["apertiph-folder-picture"])
                    .build();
                grid.attach(&p, i % 2, i / 2, 1, 1);
            }
            let tab = gtk::Box::builder()
                .halign(gtk::Align::Start)
                .width_request(52)
                .height_request(10)
                .css_classes(["apertiph-folder-tab"])
                .build();
            let body = gtk::Box::builder().css_classes(["apertiph-folder-body"]).build();
            // A picture asks for its thumbnail's size: the clamps keep the four small.
            let wide = adw::Clamp::builder().maximum_size(112).tightening_threshold(112).child(&grid).build();
            let tall = adw::Clamp::builder()
                .orientation(gtk::Orientation::Vertical)
                .maximum_size(112)
                .tightening_threshold(112)
                .child(&wide)
                .build();
            body.append(&tall);
            let folder = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .vexpand(true)
                .build();
            folder.append(&tab);
            folder.append(&body);
            let tiles = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .width_request(180)
                .height_request(180)
                .visible(false)
                .build();
            tiles.append(&folder);
            b.append(&picture);
            b.append(&tiles);
            b.append(&label);
            b.append(&marks);
            // The picture menu on a right click or a long press: for this picture, chosen first
            // unless it's one of those chosen already.
            let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
            let (w, it, bx) = (weak.clone(), item.downgrade(), b.downgrade());
            click.connect_pressed(move |g, _, x, y| {
                g.set_state(gtk::EventSequenceState::Claimed);
                if let (Some(v), Some(it), Some(bx)) = (w.upgrade(), it.upgrade(), bx.upgrade()) {
                    v.menu_on(&it, &bx, x, y);
                }
            });
            b.add_controller(click);
            let press = gtk::GestureLongPress::builder().touch_only(true).build();
            let (w, it, bx) = (weak.clone(), item.downgrade(), b.downgrade());
            press.connect_pressed(move |_, x, y| {
                if let (Some(v), Some(it), Some(bx)) = (w.upgrade(), it.upgrade(), bx.upgrade()) {
                    v.menu_on(&it, &bx, x, y);
                }
            });
            b.add_controller(press);
            // A click on a sub-folder's tile, which can't be chosen, leaves nothing chosen, as one on
            // a picture leaves only that.
            let click = gtk::GestureClick::new();
            let (w, it) = (weak.clone(), item.downgrade());
            click.connect_pressed(move |g, _, _, _| {
                let is_plain = (g.current_event_state() & gtk::accelerator_get_default_mod_mask()).is_empty();
                let (Some(v), Some(it)) = (w.upgrade(), it.upgrade().filter(|_| is_plain)) else { return };
                if it.item().is_some_and(|o| tile_of(&o).is_some()) {
                    v.grid_sel.unselect_all();
                }
            });
            b.add_controller(click);
            item.set_child(Some(&b));
            if let Some(v) = weak.upgrade() {
                let mut cells = v.cells.borrow_mut();
                cells.retain(|c| c.upgrade().is_some());
                cells.push(item.downgrade());
            }
        });
        let weak = Rc::downgrade(self);
        factory.connect_bind(move |_, item| {
            let Some(v) = weak.upgrade() else { return };
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(obj) = item.item() else { return };
            let Some(b) = item.child().and_downcast::<gtk::Box>() else { return };
            let Some((picture, tiles, label, marks)) = parts(&b) else { return };
            v.tile_cells.borrow_mut().retain(|(c, _)| c.upgrade().is_some_and(|c| c != b));
            item.set_selectable(tile_of(&obj).is_none());
            if let Some(tile) = tile_of(&obj) {
                v.tile_cells.borrow_mut().push((b.downgrade(), tile.clone()));
                picture.set_visible(false);
                tiles.set_visible(true);
                label.set_label(&tile.name);
                clear(&marks);
                let pictures = pictures_text(tile.total);
                let (icon, spoken) = match tile.view {
                    View::Album(_) => (
                        "apertiph-album-symbolic",
                        t!("cell.album_spoken", name = tile.name, pictures = pictures),
                    ),
                    _ => (
                        "apertiph-folder-symbolic",
                        t!("cell.folder_spoken", name = tile.name, pictures = pictures),
                    ),
                };
                marks.append(&small_icon(icon));
                item.set_accessible_label(&spoken);
                for (i, slot) in preview_slots(&tiles).into_iter().enumerate() {
                    match tile.previews.get(i) {
                        Some(path) => v.show_thumb(&slot, path, item.position()),
                        None => slot.set_paintable(None::<&gdk::Paintable>),
                    }
                }
                return;
            }
            let Some(pic) = picture_of(&obj) else { return };
            picture.set_visible(true);
            tiles.set_visible(false);
            let name = name_of(&pic.path);
            label.set_label(&name);
            picture.set_alternative_text(Some(&name));
            v.show_marks(item, &marks, &pic);
            if pic.missing {
                picture.set_paintable(Some(&v.broken_icon()));
            } else {
                v.show_thumb(&picture, &pic.path, item.position());
            }
        });
        let weak = Rc::downgrade(self);
        factory.connect_unbind(move |_, item| {
            let Some(v) = weak.upgrade() else { return };
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let (Some(obj), Some(b)) = (item.item(), item.child().and_downcast::<gtk::Box>()) else { return };
            v.tile_cells.borrow_mut().retain(|(c, _)| c.upgrade().is_some_and(|c| c != b));
            let Some((picture, tiles, ..)) = parts(&b) else { return };
            let shown: Vec<(PathBuf, gtk::Picture)> = match (tile_of(&obj), picture_of(&obj)) {
                (Some(f), _) => f.previews.into_iter().zip(preview_slots(&tiles)).collect(),
                (_, Some(p)) => vec![(p.path, picture)],
                _ => vec![],
            };
            let mut bound = v.bound.borrow_mut();
            for (path, widget) in shown {
                if let Some(list) = bound.get_mut(&path) {
                    list.retain(|w| w.upgrade().is_some_and(|p| p != widget));
                    if list.is_empty() {
                        bound.remove(&path);
                        v.loader.cancel(&path);
                    }
                }
            }
        });
        let weak = Rc::downgrade(self);
        self.grid.connect_activate(move |_, pos| {
            let Some(v) = weak.upgrade() else { return };
            // A tile: into the folder or album, as from the sidebar.
            if let Some(tile) = v.pictures.item(pos).and_then(|o| tile_of(&o)) {
                v.show_view(tile.view, tile.name);
                return;
            }
            if let Some(p) = v.pictures.item(pos).and_then(|o| picture_of(&o)).filter(|p| p.missing) {
                return v.organiser.tell_missing(&[p.path]);
            }
            let (files, start) = v.files_from(pos);
            if let Some(f) = v.on_open.borrow().as_ref() {
                f(files, start);
            }
        });
    }

    /// What the picture menu can do with what is chosen.
    pub(super) fn menu_for(&self) -> crate::organise::MenuFor {
        // A few tell enough: whether it is one, and whether one is misnamed.
        let chosen = self.first_chosen(crate::organise::LOOKED_AT as u64);
        let (many, any) = (chosen.len() > 1, !chosen.is_empty());
        let chosen: Vec<PathBuf> = chosen.into_iter().filter(|p| !p.missing).map(|p| p.path).collect();
        let missing = any && chosen.is_empty();
        crate::organise::MenuFor {
            in_album: self.in_album(),
            many,
            missing,
            rotate: !missing,
            edit: crate::organise::can_edit(&chosen),
            misnamed: crate::organise::any_misnamed(&chosen),
        }
    }

    fn picture_menu(&self) -> gio::Menu {
        crate::organise::picture_menu(self.menu_for())
    }

    /// A picture's pencil, heart and stars, on screen and spoken.
    fn show_marks(&self, item: &gtk::ListItem, marks: &gtk::Box, pic: &Picture) {
        clear(marks);
        if pic.missing {
            marks.append(&gtk::Label::builder().label(t!("cell.missing")).css_classes(["caption"]).build());
        }
        if pic.outside {
            let icon = small_icon("apertiph-outside-symbolic");
            icon.set_tooltip_text(Some(&t!("cell.outside_note")));
            marks.append(&icon);
        }
        if pic.edited {
            let icon = small_icon("apertiph-pencil-symbolic");
            icon.set_tooltip_text(Some(&t!("cell.edited_note")));
            marks.append(&icon);
        }
        if pic.favourite {
            marks.append(&small_icon("apertiph-heart-symbolic"));
        }
        for _ in 0..pic.rating {
            marks.append(&small_icon("apertiph-star-symbolic"));
        }
        item.set_accessible_label(&self.spoken(pic));
    }

    /// The cells of pictures whose marks changed in place show them.
    pub(super) fn refresh_marks(&self) {
        for item in self.cells.borrow().iter().filter_map(|c| c.upgrade()) {
            let Some(pic) = item.item().and_then(|o| picture_of(&o)) else { continue };
            let Some(b) = item.child().and_downcast::<gtk::Box>() else { continue };
            let Some((_, _, _, marks)) = parts(&b) else { continue };
            self.show_marks(&item, &marks, &pic);
        }
    }

    /// What a screen reader says of a picture in the grid.
    pub(super) fn spoken(&self, pic: &Picture) -> String {
        let mut spoken = t!("cell.spoken", name = name_of(&pic.path), date = date_text(pic.date));
        let mut and = |more: String| spoken = t!("cell.and", text = spoken, more = more);
        if pic.missing {
            and(t!("cell.missing_spoken"));
        } else if self.unreadable.borrow().contains(&pic.path) {
            and(t!("cell.unreadable"));
        }
        if pic.outside {
            and(t!("cell.outside"));
        }
        if pic.edited {
            and(t!("cell.edited"));
        }
        if pic.favourite {
            and(t!("cell.favourite"));
        }
        if pic.rating > 0 {
            and(tn!("menu.stars", pic.rating));
        }
        spoken
    }

    /// Whether a picture could be read for its thumbnail: its cell says when it couldn't.
    pub(super) fn set_readable(&self, path: &Path, can_be_read: bool) {
        let changed = if can_be_read {
            self.unreadable.borrow_mut().remove(path)
        } else {
            self.unreadable.borrow_mut().insert(path.to_path_buf())
        };
        if !changed {
            return;
        }
        for item in self.cells.borrow().iter().filter_map(|c| c.upgrade()) {
            if let Some(pic) = item.item().and_then(|o| picture_of(&o)).filter(|p| p.path == path) {
                item.set_accessible_label(&self.spoken(&pic));
            }
        }
    }

    /// The picture menu over a cell, at (x, y) in `cell`.
    pub(super) fn menu_on(&self, item: &gtk::ListItem, cell: &gtk::Box, x: f64, y: f64) {
        let pos = item.position();
        if pos == gtk::INVALID_LIST_POSITION {
            return;
        }
        if let Some(f) = self.pictures.item(pos).and_then(|o| tile_of(&o)) {
            self.grid_sel.unselect_all();
            self.grid.scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
            self.settle();
            self.menu_over(cell, &build::tile_menu(&f), x, y);
            return;
        }
        if !self.grid_sel.is_selected(pos) {
            self.grid_sel.select_item(pos, true);
        }
        // The keys go on from here once the menu closes.
        self.grid.scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
        self.grid.grab_focus();
        self.settle();
        self.menu_over(cell, &self.picture_menu(), x, y);
    }

    /// A menu at a point of something in the grid. It belongs to the grid, not to the cell: cells
    /// are filled anew, or go, when the list changes, also while the menu is open.
    fn menu_over(&self, widget: &impl IsA<gtk::Widget>, menu: &gio::Menu, x: f64, y: f64) {
        let point = gtk::graphene::Point::new(x as f32, y as f32);
        let Some(at) = widget.as_ref().compute_point(&self.grid, &point) else { return };
        crate::organise::popup_menu(&self.grid, menu, at.x() as f64, at.y() as f64);
    }

    /// The picture menu from the keyboard (Menu, Shift+F10), over the cell with the focus.
    pub(super) fn menu_from_keys(&self) -> bool {
        let Some(focus) = gtk::prelude::GtkWindowExt::focus(&self.window) else { return false };
        if !focus.is_ancestor(&self.grid) {
            return false;
        }
        let (w, h) = (focus.width() as f64, focus.height() as f64);
        // The focus on a sub-folder's tile: its own menu.
        let tile = self.tile_cells.borrow().iter().find_map(|(c, f)| {
            c.upgrade()
                .filter(|c| c.is_ancestor(&focus) || *c == focus || focus.is_ancestor(c))
                .map(|_| f.clone())
        });
        if let Some(f) = tile {
            self.menu_over(&focus, &build::tile_menu(&f), w / 2.0, h / 2.0);
            return true;
        }
        // None chosen: the one with the focus is, as on a right click.
        if let Err(why) = self.target_paths() {
            self.organiser.tell(&why);
            return true;
        }
        if self.chosen_pictures() == 0 {
            let Some(item) = self.focused_item() else { return false };
            self.grid_sel.select_item(item.position(), true);
            self.settle();
        }
        self.menu_over(&focus, &self.picture_menu(), w / 2.0, h / 2.0);
        true
    }

    /// A thumbnail into `widget`: at once when made already, else asked for (`pos`: the grid
    /// item, so those in view come first).
    fn show_thumb(&self, widget: &gtk::Picture, path: &Path, pos: u32) {
        self.bound.borrow_mut().entry(path.to_path_buf()).or_default().push(widget.downgrade());
        let cached = self.textures.borrow().by_path.get(path).cloned();
        match cached {
            Some(t) => widget.set_paintable(Some(&t)),
            None => {
                widget.set_paintable(None::<&gdk::Paintable>);
                self.loader.request(path, pos, self.edits_of(path));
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

/// A cell's widgets: the picture, the sub-folder's preview grid, the name, the marks. (Counted from
/// the first: GTK may put others, such as a menu, after them.)
fn parts(b: &gtk::Box) -> Option<(gtk::Picture, gtk::Box, gtk::Label, gtk::Box)> {
    let picture = b.first_child().and_downcast::<gtk::Picture>()?;
    let tiles = picture.next_sibling().and_downcast::<gtk::Box>()?;
    let label = tiles.next_sibling().and_downcast::<gtk::Label>()?;
    let marks = label.next_sibling().and_downcast::<gtk::Box>()?;
    Some((picture, tiles, label, marks))
}

/// The four pictures of a sub-folder's tile (folder › body › clamps › grid), in reading order.
fn preview_slots(tiles: &gtk::Box) -> Vec<gtk::Picture> {
    let clamp = tiles.first_child().and_then(|f| f.last_child()).and_then(|b| b.first_child());
    let grid = clamp.and_then(|c| c.first_child()).and_then(|c| c.first_child());
    let Some(grid) = grid.and_downcast::<gtk::Grid>() else { return vec![] };
    (0..4).filter_map(|i| grid.child_at(i % 2, i / 2).and_downcast::<gtk::Picture>()).collect()
}
