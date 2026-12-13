//! What the library view hears from outside: the scanner, finished thumbnails, the organiser.

use super::*;

impl LibraryView {
    pub(super) fn connect(
        self: &Rc<Self>,
        events: async_channel::Receiver<Event>,
        thumbs: async_channel::Receiver<ThumbResult>,
    ) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(ev) = events.recv().await {
                let Some(v) = weak.upgrade() else { return };
                match ev {
                    Event::Busy(b) => v.busy.set_visible(b),
                    Event::Changed => v.refresh(),
                    Event::Error(e) => glib::g_warning!("snaps", "library: {e}"),
                }
            }
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok((path, res)) = thumbs.recv().await {
                let Some(v) = weak.upgrade() else { return };
                v.loader.done(&path);
                let tex: gdk::Paintable = match res {
                    Ok(img) => {
                        let (w, h) = img.dimensions();
                        let bytes = glib::Bytes::from_owned(img.into_raw());
                        gdk::MemoryTexture::new(
                            w as i32,
                            h as i32,
                            gdk::MemoryFormat::R8g8b8a8,
                            &bytes,
                            w as usize * 4,
                        )
                        .upcast()
                    }
                    Err(_) => v.broken_icon(),
                };
                {
                    let mut t = v.textures.borrow_mut();
                    if t.0.insert(path.clone(), tex.clone()).is_none() {
                        t.1.push_back(path.clone());
                    }
                    while t.1.len() > KEEP_THUMBS {
                        if let Some(old) = t.1.pop_front() {
                            t.0.remove(&old);
                        }
                    }
                }
                if let Some(list) = v.bound.borrow().get(&path) {
                    for p in list.iter().filter_map(|w| w.upgrade()) {
                        p.set_paintable(Some(&tex));
                    }
                }
            }
        });
        let weak = Rc::downgrade(self);
        self.sidebar_sel.connect_selected_notify(move |sel| {
            let Some(v) = weak.upgrade() else { return };
            if v.rebuilding.get() {
                return;
            }
            let Some(place) = sel.selected_item().and_then(|o| place_of(&o)) else { return };
            let Some(view) = place.view() else { return };
            *v.current.borrow_mut() = (view, place.label());
            v.update_remove_button();
            v.show_chosen_place();
        });
        let weak = Rc::downgrade(self);
        self.tabs.connect_visible_child_name_notify(move |s| {
            let Some(v) = weak.upgrade() else { return };
            if let Some(tab) = s.visible_child_name().and_then(|k| Tab::from_key(&k)) {
                v.tab_chosen(tab);
            }
        });
        // As many columns as fit, and no more: GTK keeps about 32 rows of `max-columns` cells
        // alive, and with room for 30 columns a folder's every picture got a cell at once.
        if let Some(adj) = self.grid.hadjustment() {
            let grid = self.grid.clone();
            adj.connect_page_size_notify(move |adj| {
                let cell = grid
                    .first_child()
                    .map(|c| c.measure(gtk::Orientation::Horizontal, -1).0)
                    .filter(|&w| w > 0)
                    .unwrap_or(192);
                let fit = ((adj.page_size() as i32) / cell).clamp(1, 30) as u32;
                if grid.max_columns() != fit {
                    grid.set_max_columns(fit);
                }
            });
        }
        // Thumbnails are made from where the grid is scrolled to.
        if let Some(adj) = self.grid.vadjustment() {
            let weak = Rc::downgrade(self);
            adj.connect_value_changed(move |adj| {
                let Some(v) = weak.upgrade() else { return };
                let n = v.pictures.n_items() as f64;
                let at = if adj.upper() > 0.0 { adj.value() / adj.upper() * n } else { 0.0 };
                v.loader.scrolled_to(at as u32);
            });
        }
        // Expanding a heading with Return (it can't be chosen itself).
        self.sidebar_list.connect_activate(move |list, pos| {
            let row = list.model().and_then(|m| m.item(pos)).and_downcast::<gtk::TreeListRow>();
            if let Some(row) = row.filter(|r| r.is_expandable()) {
                if place_of(row.upcast_ref()).is_some_and(|p| p.view().is_none()) {
                    row.set_expanded(!row.is_expanded());
                }
            }
        });
        // Right opens a folder (or goes into it, open already), Left closes it (or goes up to
        // the one it's in); plus and minus open and close.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let list = self.sidebar_list.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            use gtk::gdk::Key;
            if mods.intersects(gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::ALT_MASK) {
                return glib::Propagation::Proceed;
            }
            let Some(row) = focused_row(&list) else { return glib::Propagation::Proceed };
            let open = row.is_expandable() && row.is_expanded();
            match key {
                Key::Right | Key::KP_Right if row.is_expandable() && !open => row.set_expanded(true),
                Key::Right | Key::KP_Right if open => focus_row(&list, row.position() + 1),
                Key::plus | Key::KP_Add if row.is_expandable() => row.set_expanded(true),
                Key::Left | Key::KP_Left if open => row.set_expanded(false),
                Key::Left | Key::KP_Left => match row.parent() {
                    Some(up) => focus_row(&list, up.position()),
                    None => return glib::Propagation::Proceed,
                },
                Key::minus | Key::KP_Subtract if open => row.set_expanded(false),
                Key::minus | Key::KP_Subtract => {
                    if let Some(up) = row.parent() {
                        up.set_expanded(false);
                        focus_row(&list, up.position());
                    }
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.sidebar_list.add_controller(keys);
        let weak = Rc::downgrade(self);
        self.organiser.connect_changed(move |change: &Change| {
            let Some(v) = weak.upgrade() else { return };
            match change {
                Change::Roots(roots) => v.roots_added(roots),
                Change::Turned { done, .. } => v.thumbs_changed(done),
                _ => {}
            }
            v.refresh();
        });
    }
}

/// The sidebar row with the keyboard focus.
fn focused_row(list: &gtk::ListView) -> Option<gtk::TreeListRow> {
    let focus = list.root()?.focus()?;
    if !focus.is_ancestor(list) {
        return None;
    }
    let mut w = Some(focus);
    while let Some(widget) = w {
        if let Some(e) = widget.downcast_ref::<gtk::TreeExpander>() {
            return e.list_row();
        }
        if let Some(e) = widget.first_child().and_downcast::<gtk::TreeExpander>() {
            return e.list_row();
        }
        w = widget.parent();
    }
    None
}

/// Moves the focus to a sidebar row (without choosing it).
fn focus_row(list: &gtk::ListView, pos: u32) {
    list.scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
}
