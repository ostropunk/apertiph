//! What the library view hears from outside: the scanner, finished thumbnails, the organiser.

use super::*;

impl LibraryView {
    pub(super) fn connect(
        self: &Rc<Self>,
        events: async_channel::Receiver<Event>,
        thumbs: async_channel::Receiver<Thumb>,
    ) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(ev) = events.recv().await {
                let Some(v) = weak.upgrade() else { return };
                match ev {
                    Event::Busy(b) => v.busy.set_visible(b),
                    Event::Changed => v.library_changed(),
                    Event::Misnamed(paths) => v.organiser.offer_repair(paths),
                    Event::Error(e) => glib::g_warning!("apertiph", "library: {e}"),
                    Event::Damaged(e) => v.organiser.library_is_damaged(&e),
                    Event::NoBackup(e) => v.organiser.tell_later(&t!("backup.failed", error = e)),
                }
            }
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(Thumb { path, image, turns, edits }) = thumbs.recv().await {
                let Some(v) = weak.upgrade() else { return };
                v.loader.done(&path);
                // Turned, or edited, since it was read.
                if v.organiser.turn_log.now(&path) != Some(turns) || v.edits_of(&path) != edits {
                    v.ask_for_thumbs_again(&HashSet::from([path]));
                    continue;
                }
                v.set_readable(&path, image.is_ok());
                let tex: gdk::Paintable = match image {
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
                v.textures.borrow_mut().insert(path.clone(), tex.clone());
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
            v.go_to_place(view, place.label());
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
        // Return expands a heading (it can't be chosen itself); on a place, or with a click, it goes
        // on to the place's pictures when the sidebar shows alone.
        let split = self.split.clone();
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let list = self.sidebar_list.clone();
        click.connect_released(move |_, _, x, y| {
            let row = list.pick(x, y, gtk::PickFlags::DEFAULT).and_then(|w| row_of(&w, &list));
            if row.and_then(|r| place_of(r.upcast_ref())).is_some_and(|p| p.view().is_some())
                && split.is_collapsed()
            {
                split.set_show_content(true);
            }
        });
        self.sidebar_list.add_controller(click);
        let split = self.split.clone();
        self.sidebar_list.connect_activate(move |list, pos| {
            let row = list.model().and_then(|m| m.item(pos)).and_downcast::<gtk::TreeListRow>();
            if let Some(row) = row.filter(|r| r.is_expandable()) {
                if place_of(row.upcast_ref()).is_some_and(|p| p.view().is_none()) {
                    row.set_expanded(!row.is_expanded());
                    return;
                }
            }
            if split.is_collapsed() {
                split.set_show_content(true);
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
            let menu_key = (key == Key::Menu && mods.is_empty())
                || (key == Key::F10 && mods == gtk::gdk::ModifierType::SHIFT_MASK);
            if menu_key {
                // On the list (a row's widgets are reused), at the focused row's middle.
                let focus = list.root().and_then(|r| gtk::prelude::RootExt::focus(&r));
                let at = focus.and_then(|f| f.compute_bounds(&list)).map(|b| b.center());
                if let (Some(menu), Some(at)) = (place_menu(row.upcast_ref()), at) {
                    crate::organise::popup_menu(&list, &menu, at.x() as f64, at.y() as f64);
                }
                return glib::Propagation::Stop;
            }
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
        // A right click or a long press on a row: what can be done with it (a folder: an album).
        let list = self.sidebar_list.clone();
        let menu_at = move |x: f64, y: f64| {
            let Some(row) = list.pick(x, y, gtk::PickFlags::DEFAULT).and_then(|w| row_of(&w, &list)) else {
                return;
            };
            if let Some(menu) = place_menu(row.upcast_ref()) {
                crate::organise::popup_menu(&list, &menu, x, y);
            }
        };
        let click = gtk::GestureClick::builder().button(gtk::gdk::BUTTON_SECONDARY).build();
        let m = menu_at.clone();
        click.connect_pressed(move |_, _, x, y| m(x, y));
        self.sidebar_list.add_controller(click);
        let press = gtk::GestureLongPress::new();
        press.set_touch_only(true);
        press.connect_pressed(move |_, x, y| menu_at(x, y));
        self.sidebar_list.add_controller(press);
        let weak = Rc::downgrade(self);
        self.organiser.connect_changed(move |change: &Change| {
            let Some(v) = weak.upgrade() else { return };
            match change {
                Change::Library => v.scanner.send(Command::NewLibrary),
                Change::Outside => v.scanner.send(Command::Scan { full: false, force: vec![] }),
                Change::Files { moved, .. } => v.target.borrow_mut().files_renamed(moved),
                Change::Deleted(paths) => v.target.borrow_mut().user_deleted(paths),
                Change::Undone { moved, paths, from_trash } => {
                    let mut target = v.target.borrow_mut();
                    target.files_renamed(moved);
                    target.undo_brought_back(paths, *from_trash);
                }
                Change::Turned { done, .. } => v.read_edits(done),
                _ => {}
            }
            v.library_changed();
        });
    }
}

/// The sidebar row with the keyboard focus.
pub(super) fn focused_row(list: &gtk::ListView) -> Option<gtk::TreeListRow> {
    let focus = list.root()?.focus()?;
    row_of(&focus, list)
}

/// The menu for a sidebar row, if anything can be done with it: a folder with pictures can
/// become an album; an album.
fn place_menu(row: &glib::Object) -> Option<gio::Menu> {
    match place_of(row)? {
        Place::Folder { node, .. } if node.total() > 0 => {
            Some(build::folder_menu(&node.path, node.count > 0, !node.children.is_empty()))
        }
        Place::View { view: View::Album(id), .. } => Some(build::album_menu(id)),
        _ => None,
    }
}

/// The sidebar row a widget in it belongs to.
fn row_of(widget: &gtk::Widget, list: &gtk::ListView) -> Option<gtk::TreeListRow> {
    if !widget.is_ancestor(list) {
        return None;
    }
    let mut w = Some(widget.clone());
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
pub(super) fn focus_row(list: &gtk::ListView, pos: u32) {
    list.scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
}
