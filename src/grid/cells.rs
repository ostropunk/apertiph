//! The grid's cells: a thumbnail and the file name; thumbnails asked for while a cell is shown.

use super::*;

impl LibraryView {
    pub(super) fn setup_grid_factory(self: &Rc<Self>, factory: &gtk::SignalListItemFactory) {
        let weak = Rc::downgrade(self);
        factory.connect_setup(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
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
            b.append(&picture);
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
            item.set_child(Some(&b));
        });
        let weak = Rc::downgrade(self);
        factory.connect_bind(move |_, item| {
            let Some(v) = weak.upgrade() else { return };
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(pic) = item.item().and_then(|o| picture_of(&o)) else { return };
            let b = item.child().and_downcast::<gtk::Box>().unwrap();
            let picture = b.first_child().and_downcast::<gtk::Picture>().unwrap();
            let label = picture.next_sibling().and_downcast::<gtk::Label>().unwrap();
            let marks = b.last_child().and_downcast::<gtk::Box>().unwrap();
            let name = pic.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            label.set_label(&name);
            picture.set_alternative_text(Some(&name));
            while let Some(c) = marks.first_child() {
                marks.remove(&c);
            }
            let icon = |name: &str| gtk::Image::builder().icon_name(name).pixel_size(12).build();
            if pic.favourite {
                marks.append(&icon("snaps-heart-symbolic"));
            }
            for _ in 0..pic.rating {
                marks.append(&icon("snaps-star-symbolic"));
            }
            let mut spoken = t!("cell.spoken", name = name, date = date_text(pic.date));
            if pic.favourite {
                spoken = t!("cell.and", text = spoken, more = t!("cell.favourite"));
            }
            if pic.rating > 0 {
                spoken = t!("cell.and", text = spoken, more = tn!("menu.stars", pic.rating));
            }
            item.set_accessible_label(&spoken);
            v.bound.borrow_mut().entry(pic.path.clone()).or_default().push(picture.downgrade());
            let cached = v.textures.borrow().0.get(&pic.path).cloned();
            match cached {
                Some(t) => picture.set_paintable(Some(&t)),
                None => {
                    picture.set_paintable(None::<&gdk::Paintable>);
                    v.loader.request(&pic.path, item.position());
                }
            }
        });
        let weak = Rc::downgrade(self);
        factory.connect_unbind(move |_, item| {
            let Some(v) = weak.upgrade() else { return };
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(pic) = item.item().and_then(|o| picture_of(&o)) else { return };
            let picture = item
                .child()
                .and_downcast::<gtk::Box>()
                .and_then(|b| b.first_child())
                .and_downcast::<gtk::Picture>();
            let mut bound = v.bound.borrow_mut();
            if let Some(list) = bound.get_mut(&pic.path) {
                list.retain(|w| w.upgrade().is_some_and(|p| Some(&p) != picture.as_ref()));
                if list.is_empty() {
                    bound.remove(&pic.path);
                    v.loader.cancel(&pic.path);
                }
            }
        });
        let weak = Rc::downgrade(self);
        self.grid.connect_activate(move |_, pos| {
            let Some(v) = weak.upgrade() else { return };
            let files: Vec<PathBuf> = (0..v.pictures.n_items())
                .filter_map(|i| v.pictures.item(i))
                .filter_map(|o| picture_of(&o))
                .map(|p| p.path)
                .collect();
            if let Some(f) = v.on_open.borrow().as_ref() {
                f(files, pos as usize);
            }
        });
    }

    /// The picture menu over a cell, at (x, y) in `cell`.
    fn menu_on(&self, item: &gtk::ListItem, cell: &gtk::Box, x: f64, y: f64) {
        let pos = item.position();
        if pos == gtk::INVALID_LIST_POSITION {
            return;
        }
        if !self.grid_sel.is_selected(pos) {
            self.grid_sel.select_item(pos, true);
        }
        // The keys go on from here once the menu closes.
        self.grid.scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
        self.grid.grab_focus();
        let misnamed = crate::organise::any_misnamed(&self.selected_paths());
        crate::organise::popup_menu(cell, &crate::organise::picture_menu(self.in_album(), true, misnamed), x, y);
    }

    /// The picture menu from the keyboard (Menu, Shift+F10), over the cell with the focus.
    pub(super) fn menu_from_keys(&self) -> bool {
        let Some(focus) = gtk::prelude::GtkWindowExt::focus(&self.window) else { return false };
        if !focus.is_ancestor(&self.grid) || self.grid_sel.selection().is_empty() {
            return false;
        }
        let (w, h) = (focus.width() as f64, focus.height() as f64);
        let misnamed = crate::organise::any_misnamed(&self.selected_paths());
        let menu = crate::organise::picture_menu(self.in_album(), true, misnamed);
        crate::organise::popup_menu(&focus, &menu, w / 2.0, h / 2.0);
        true
    }

    /// What the grid shows for a picture it can't make a thumbnail of.
    pub(super) fn broken_icon(&self) -> gdk::Paintable {
        let theme = gtk::IconTheme::for_display(&WidgetExt::display(&self.window));
        theme
            .lookup_icon(
                "snaps-picture-missing-symbolic",
                &[],
                64,
                1,
                gtk::TextDirection::None,
                gtk::IconLookupFlags::empty(),
            )
            .upcast()
    }
}
