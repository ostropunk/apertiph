//! The focus and the choice in the grid, and the page's layout, which moves the focus too. What
//! GTK does of itself (cells are used again for other pictures, a closed menu gives the focus back to
//! its cell) is told apart here from what the user does, so that `target`, which has the rule, only
//! hears of the latter; and what the rule says is done here.

use super::target::{ActionFor, Choice, InGrid, Listed};
use super::*;
use crate::fsx::name_of;

/// GTK may move the focus until this many frames have begun after a change of the list.
const FRAMES_TO_SETTLE: u32 = 3;

/// A new layout is waited for no longer than this.
const MOST_FRAMES: u32 = 30;
const TIMES_PUT_BACK: u32 = 4;

/// A part of the page that can have the focus.
#[derive(Clone, Copy, Default, PartialEq)]
enum Side {
    Sidebar,
    #[default]
    Content,
}

/// What has happened to the focus, the choice and the layout.
#[derive(Default)]
pub(super) struct Watch {
    /// The grid's list is changing: GTK moves the focus and the choice, not the user.
    is_list_changing: Cell<bool>,
    /// How many frames it still takes to settle.
    frames_to_settle: Cell<u32>,
    /// The next list is of another place.
    is_place_new: Cell<bool>,
    /// The user changed the choice, or the focus came to where it may not belong: `settle` sees
    /// to it, once GTK is done.
    has_choice_changed: Cell<bool>,
    is_focus_doubted: Cell<bool>,
    will_settle: Cell<bool>,
    /// The focus was last in a menu, a dialog or a message, which give it back when they close.
    is_focus_away: Cell<bool>,
    is_focus_in_grid: Cell<bool>,
    /// Where in the page the focus was when the layout last stood still, and whether it does.
    side: Cell<Side>,
    widget: glib::WeakRef<gtk::Widget>,
    is_layout_changing: Cell<bool>,
}

fn listed(list: &[Shown]) -> Vec<Listed<'_>> {
    list.iter().map(|s| Listed { path: s.path(), is_folder: matches!(s, Shown::Folder(_)) }).collect()
}

fn is_in_menu(widget: &gtk::Widget) -> bool {
    widget.ancestor(gtk::Popover::static_type()).is_some()
}

impl LibraryView {
    pub(super) fn connect_focus(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.grid_sel.connect_selection_changed(move |sel, _, _| {
            let Some(v) = weak.upgrade().filter(|v| !v.watch.is_list_changing.get()) else { return };
            // Sub-folders' tiles are never chosen (Ctrl+A and the rubber band take them in).
            let tiles = v.tile_count();
            if (0..tiles).any(|i| sel.is_selected(i)) {
                sel.unselect_range(0, tiles);
                return;
            }
            v.watch.has_choice_changed.set(true);
            v.settle_soon();
            v.update_controls();
        });
        let weak = Rc::downgrade(self);
        self.window.connect_focus_widget_notify(move |_| {
            if let Some(v) = weak.upgrade() {
                v.focus_changed();
                v.note_side_soon();
            }
        });
        // What is shown in the grid's place, or a button there, changed: the focus follows, once it
        // is on screen (a widget that isn't can't take it).
        let weak = Rc::downgrade(self);
        let changed = move || {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(v) = weak.upgrade() {
                    v.keep_focus();
                }
            });
        };
        let c = changed.clone();
        self.stack.connect_visible_child_notify(move |_| c());
        self.new_album.connect_visible_notify(move |_| changed());
        let weak = Rc::downgrade(self);
        self.split.connect_collapsed_notify(move |_| {
            let Some(v) = weak.upgrade() else { return };
            v.watch.is_layout_changing.set(true);
            // Once the sides are on screen in their new places (what isn't can't have the focus), and
            // for some frames more: the page that comes up takes the focus itself.
            let (weak, frames, put_back) = (Rc::downgrade(&v), Cell::new(0), Cell::new(0));
            v.page.add_tick_callback(move |_, _| {
                let Some(v) = weak.upgrade() else { return glib::ControlFlow::Break };
                frames.set(frames.get() + 1);
                if !v.are_sides_mapped() && frames.get() < MOST_FRAMES {
                    return glib::ControlFlow::Continue;
                }
                v.put_focus_back();
                put_back.set(put_back.get() + 1);
                if put_back.get() < TIMES_PUT_BACK {
                    return glib::ControlFlow::Continue;
                }
                v.watch.is_layout_changing.set(false);
                v.note_side_soon();
                glib::ControlFlow::Break
            });
        });
        // Between the sidebar and the grid, when only one of them shows: the focus goes along.
        let weak = Rc::downgrade(self);
        self.split.connect_show_content_notify(move |split| {
            let Some(v) = weak.upgrade().filter(|_| split.is_collapsed()) else { return };
            glib::idle_add_local_once(move || v.focus_grid());
        });
    }

    // --- the place -----------------------------------------------------------------------

    /// The user goes to `view` (named `label`): the next list is that place's.
    pub(super) fn go_to_place(&self, view: View, label: String) {
        if self.current.borrow().0 != view {
            self.leave_place();
        }
        *self.current.borrow_mut() = (view, label);
    }

    /// The user leaves the place shown: what is chosen there isn't any more.
    pub(super) fn leave_place(&self) {
        self.watch.is_place_new.set(true);
        self.watch.is_list_changing.set(true);
        self.grid_sel.unselect_all();
        self.watch.is_list_changing.set(false);
        self.watch.has_choice_changed.set(false);
        self.target.borrow_mut().place_changes();
        self.update_controls();
    }

    // --- the list ------------------------------------------------------------------------

    /// The grid shows `items`: another place's from the top; the same place's where it is
    /// scrolled to (only what differs changes), with the choice and the focus the rule gives.
    pub(super) fn set_items(&self, items: Vec<Shown>) {
        self.settle();
        let is_place_new = self.watch.is_place_new.take();
        let old: Vec<Shown> = (0..self.pictures.n_items())
            .filter_map(|i| self.pictures.item(i))
            .filter_map(|o| Shown::of(&o))
            .collect();
        if old == items && !is_place_new && !self.target.borrow().is_waiting_for_list() {
            return;
        }
        let paths: Vec<&Path> = items.iter().map(Shown::path).collect();
        let before: Vec<&Path> = old.iter().map(Shown::path).collect();
        let chosen = if is_place_new { vec![] } else { self.selected_paths() };
        self.watch.is_list_changing.set(true);
        let changes = if is_place_new {
            // (Also what the user did with the old list meanwhile.)
            self.target.borrow_mut().place_changes();
            vec![list_change::Replace { at: 0, removed: old.len(), added: 0..items.len() }]
        } else {
            list_change::changes(&before, &paths)
        };
        // The picture with the focus is taken out and put in again (another order): GTK loses it.
        let had_focus = self.target.borrow().focus().and_then(|f| before.iter().position(|p| *p == f));
        let is_focus_lost = had_focus.is_some_and(|i| {
            changes.iter().any(|c| (c.at..c.at + c.removed).contains(&i)) && paths.contains(&before[i])
        });
        let was_in_grid = self.focused_item().is_some();
        for change in changes {
            let added: Vec<glib::BoxedAnyObject> =
                items[change.added].iter().cloned().map(Shown::object).collect();
            self.pictures.splice(change.at as u32, change.removed as u32, &added);
        }
        // Those that stay, with other marks or previews.
        for (i, new) in items.iter().enumerate() {
            let i = i as u32;
            let Some(item) = self.pictures.item(i).and_downcast::<glib::BoxedAnyObject>() else { continue };
            match new {
                _ if Shown::of(item.upcast_ref()).as_ref() == Some(new) => {}
                // In its item, without telling the list: that costs the more, the more there are
                // (seconds for 5,000 pictures).
                Shown::Picture(p) => drop(item.replace(p.clone())),
                Shown::Folder(_) => self.pictures.splice(i, 1, &[new.clone().object()]),
            }
        }
        let Choice { paths: choose, is_focus_moved } = self.target.borrow_mut().list_changes(
            &listed(if is_place_new { &[] } else { &old }),
            chosen,
            &listed(&items),
        );
        let positions = gtk::Bitset::new_empty();
        for (i, path) in paths.iter().enumerate() {
            if choose.contains(*path) {
                positions.add(i as u32);
            }
        }
        if !self.grid_sel.selection().equals(&positions) {
            self.grid_sel.set_selection(&positions, &gtk::Bitset::new_range(0, paths.len() as u32));
        }
        // (While the focus is elsewhere, a picture that only comes in place of another isn't scrolled
        // to.)
        let is_choice_moved = is_focus_moved && !choose.is_empty();
        if was_in_grid || self.focused_item().is_some() || is_place_new || is_choice_moved || is_focus_lost {
            self.focus_target();
        }
        // While a window over this one has the keyboard, GTK leaves the focus on the cell that is gone,
        // and then takes it to the start of the page.
        if was_in_grid && self.focused_item().is_none() && !items.is_empty() {
            self.grid.grab_focus();
        }
        self.wait_for_list_to_settle();
        self.watch.is_list_changing.set(false);
        self.refresh_marks();
        self.update_controls();
    }

    fn wait_for_list_to_settle(&self) {
        if self.watch.frames_to_settle.replace(FRAMES_TO_SETTLE) > 0 {
            return;
        }
        let weak = self.itself.clone();
        self.window.add_tick_callback(move |_, _| {
            let Some(v) = weak.upgrade() else { return glib::ControlFlow::Break };
            let left = v.watch.frames_to_settle.get() - 1;
            v.watch.frames_to_settle.set(left);
            if left > 0 { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
        });
    }

    /// GTK may be moving the focus after a change of the list.
    pub(super) fn has_list_just_changed(&self) -> bool {
        self.watch.frames_to_settle.get() > 0
    }

    // --- the focus -----------------------------------------------------------------------

    /// The focus went elsewhere in the window: the user moved it, unless a menu or a dialog gave it
    /// back or the list just changed; or it came into the grid from elsewhere, where a single
    /// chosen picture is to have it.
    fn focus_changed(&self) {
        let watch = &self.watch;
        if watch.is_list_changing.get() {
            return;
        }
        let Some(focus) = gtk::prelude::GtkWindowExt::focus(&self.window) else { return };
        let Some(path) = self.focused_path() else {
            watch.is_focus_away.set(is_in_menu(&focus) || !focus.is_ancestor(&self.page));
            watch.is_focus_in_grid.set(focus == self.grid || focus.is_ancestor(&self.grid));
            return;
        };
        let was_away = watch.is_focus_away.replace(false);
        let was_in_grid = watch.is_focus_in_grid.replace(true);
        let is_single = self.chosen_pictures() == 1;
        if was_away || self.has_list_just_changed() || !was_in_grid && is_single {
            watch.is_focus_doubted.set(true);
            self.settle_soon();
        } else if !watch.has_choice_changed.get() {
            self.target.borrow_mut().user_focused(&path, self.chosen_pictures() > 0);
        }
    }

    fn settle_soon(&self) {
        if self.watch.will_settle.replace(true) {
            return;
        }
        let weak = self.itself.clone();
        glib::idle_add_local_full(glib::Priority::DEFAULT, move || {
            if let Some(v) = weak.upgrade() {
                v.settle();
            }
            glib::ControlFlow::Break
        });
    }

    /// Tells `target` of the choice the user made, and brings the focus to where it belongs.
    pub(super) fn settle(&self) {
        self.watch.will_settle.set(false);
        let is_doubted = self.watch.is_focus_doubted.take();
        if self.watch.has_choice_changed.take() {
            let single =
                if self.chosen_pictures() == 1 { self.first_chosen(1).pop().map(|p| p.path) } else { None };
            self.target.borrow_mut().user_chose(single.as_deref(), self.focused_path().as_deref());
            if single.is_some() {
                self.focus_target();
            }
        } else if is_doubted {
            self.focus_target();
        }
    }

    /// The grid's focus to the picture it belongs to (GTK moves it only if the grid has it; else it
    /// is there when the grid gets it).
    fn focus_target(&self) {
        // A menu in the grid gives it back when it closes.
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        if focus.is_some_and(|f| f.is_ancestor(&self.grid) && is_in_menu(&f)) {
            return;
        }
        let wanted = self.target.borrow().focus().map(Path::to_path_buf);
        if let Some(wanted) = wanted {
            // (Also when it seems to be there: GTK may go on from another place at the next key.)
            if let Some(place) = self.place_in_grid(&wanted) {
                self.grid.scroll_to(place, gtk::ListScrollFlags::FOCUS, None);
            }
        } else if let Some(focused) = self.focused_path() {
            self.target.borrow_mut().user_focused(&focused, false);
        }
    }

    /// The grid's picture (or folder) with the focus.
    pub(super) fn focused_item(&self) -> Option<gtk::ListItem> {
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window)?;
        let holds = |item: &gtk::ListItem| {
            item.child().is_some_and(|c| c.is_ancestor(&focus) || c == focus || focus.is_ancestor(&c))
        };
        let found = self.cells.borrow().iter().filter_map(|c| c.upgrade()).find(holds);
        found.filter(|_| focus.is_ancestor(&self.grid))
    }

    /// The path of the picture or folder with the focus.
    pub(super) fn focused_path(&self) -> Option<PathBuf> {
        let shown = Shown::of(&self.focused_item()?.item()?)?;
        Some(shown.path().to_path_buf())
    }

    /// Where in the grid a picture or folder is.
    pub(super) fn place_in_grid(&self, path: &Path) -> Option<u32> {
        let is_it = |o: glib::Object| Shown::of(&o).is_some_and(|s| s.path() == path);
        (0..self.pictures.n_items()).find(|&i| self.pictures.item(i).is_some_and(is_it))
    }

    /// The pictures of which at least half can be seen (or as much as the grid has room for).
    pub(super) fn pictures_in_sight(&self) -> HashSet<PathBuf> {
        let height = self.grid.height() as f32;
        let is_in_sight = |cell: gtk::Widget| {
            let Some(bounds) = cell.compute_bounds(&self.grid).filter(|_| cell.is_mapped()) else {
                return false;
            };
            let seen = (bounds.y() + bounds.height()).min(height) - bounds.y().max(0.0);
            seen >= bounds.height().min(height) / 2.0
        };
        let cells = self.cells.borrow();
        let in_sight =
            cells.iter().filter_map(|c| c.upgrade()).filter(|i| i.child().is_some_and(is_in_sight));
        in_sight.filter_map(|i| i.item()).filter_map(|o| picture_of(&o)).map(|p| p.path).collect()
    }

    // --- actions -------------------------------------------------------------------------

    /// The pictures an action is for, by the rule (see `target`). Err: what to say instead of doing
    /// it.
    pub(super) fn target_paths(&self) -> Result<Vec<PathBuf>, String> {
        self.settle();
        let chosen = self.selected_paths();
        let is_any_chosen = !chosen.is_empty();
        let focused = self.focused_item().and_then(|i| i.item()).and_then(|o| Shown::of(&o));
        let action = self.target.borrow_mut().action_for(InGrid {
            chosen,
            focused: focused.as_ref().map(Shown::path),
            is_folder_focused: matches!(focused, Some(Shown::Folder(_))),
            in_sight: &self.pictures_in_sight(),
        });
        match action {
            ActionFor::These(paths) => {
                if !is_any_chosen {
                    // Its frame shows which one it is, also after a click (which hides the frame).
                    self.window.set_focus_visible(true);
                }
                Ok(paths)
            }
            ActionFor::ScrollTo { path, count } => {
                self.bring_into_sight(&path);
                Err(match count {
                    1 => t!("marks.wasnt_in_sight", name = name_of(&path)),
                    _ => tn!("marks.none_in_sight", count),
                })
            }
            ActionFor::PartLeft { left, chosen, scroll_to } => {
                if let Some(path) = scroll_to {
                    self.bring_into_sight(&path);
                }
                Err(tn!("marks.part_left", left, chosen = chosen))
            }
            ActionFor::FocusElsewhere { chosen, focused } => {
                Err(t!("marks.focus_elsewhere", chosen = name_of(&chosen), focused = name_of(&focused)))
            }
            ActionFor::Nothing => Err(t!("marks.choose_first")),
        }
    }

    /// Scrolls to a picture, which gets the focus; the sidebar gives way if it covers the grid.
    fn bring_into_sight(&self, path: &Path) {
        self.split.set_show_content(true);
        if let Some(place) = self.place_in_grid(path) {
            self.grid.grab_focus();
            self.grid.scroll_to(place, gtk::ListScrollFlags::FOCUS, None);
        }
        self.window.set_focus_visible(true);
    }

    // --- the page ------------------------------------------------------------------------

    /// After the window is shown: the focus to where the user starts.
    pub fn take_focus(&self) {
        self.grid_focused.set(self.pictures.n_items() > 0);
        self.focus_grid();
        self.focus_target();
    }

    /// Whether the sidebar shows alone, in the grid's place.
    fn is_grid_covered(&self) -> bool {
        self.split.is_collapsed() && !self.split.shows_content()
    }

    /// The focus to the grid; without pictures, to what can be used instead: the page's own
    /// button, the sidebar, or the tabs.
    pub fn focus_grid(&self) {
        match self.stack.visible_child_name().as_deref() {
            _ if self.is_grid_covered() => self.sidebar_list.grab_focus(),
            Some("grid") => self.grid.grab_focus(),
            Some("welcome") => self.welcome_button.grab_focus(),
            _ if self.new_album.get_visible() => self.new_album.grab_focus(),
            _ if self.sidebar_sel.n_items() > 0 && !self.split.is_collapsed() => {
                self.sidebar_list.grab_focus()
            }
            _ => {
                let forward = gtk::DirectionType::TabForward;
                self.switcher.child_focus(forward) || self.tab_bar.child_focus(forward)
            }
        };
    }

    /// From the viewer: to the picture shown last, if the grid shows it, as if the user had moved
    /// there. (With several chosen they stay so, and only the focus goes there.)
    pub fn come_back_to(&self, last: Option<&Path>) {
        self.catch_up();
        self.settle();
        let is_grid_shown = self.stack.visible_child_name().as_deref() == Some("grid");
        let place = last.and_then(|last| self.place_in_grid(last)).filter(|_| is_grid_shown);
        let (Some(last), Some(place)) = (last, place) else { return self.focus_grid() };
        let mut how = gtk::ListScrollFlags::FOCUS;
        match self.chosen_pictures() {
            0 => self.target.borrow_mut().user_chose(None, Some(last)),
            1 => how |= gtk::ListScrollFlags::SELECT,
            _ => self.target.borrow_mut().user_focused(last, true),
        }
        self.grid.grab_focus(); // (scroll_to alone moves it only once the page is up)
        self.grid.scroll_to(place, how, None);
        self.settle();
    }

    /// The grid gave way to the page in its place, or came back: where the focus was may be hidden
    /// now, or hold nothing any more. With the focus nowhere no key works, not even those for the
    /// tabs: it goes to `focus_grid`'s place.
    fn keep_focus(&self) {
        if !self.page.is_mapped() {
            return;
        }
        let is_usable = gtk::prelude::GtkWindowExt::focus(&self.window).is_some_and(|f| {
            let is_in_sidebar = f == self.sidebar_list || f.is_ancestor(&self.sidebar_list);
            let is_nothing_there = is_in_sidebar && self.sidebar_sel.n_items() == 0
                // (An empty page's scrolled window takes the focus, without a name.)
                || !self.grid.is_mapped() && f.is_ancestor(&self.stack);
            // (When the grid hides, GTK may have moved it on to a toast.)
            let is_in_toast =
                f.ancestor(adw::ToastOverlay::static_type()).is_some() && !f.is_ancestor(&self.page);
            f.is_mapped() && !is_nothing_there && !is_in_toast
        });
        if !is_usable {
            self.focus_grid();
        }
    }

    /// Notes which side of the page the focus is on, once the layout stands still. That side shows
    /// if there comes to be room for one only.
    fn note_side_soon(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::idle_add_local_full(glib::Priority::LOW, move || {
            let Some(v) = weak.upgrade() else { return glib::ControlFlow::Break };
            let focus = gtk::prelude::GtkWindowExt::focus(&v.window).filter(|f| f.is_ancestor(&v.page));
            let Some(focus) = focus.filter(|_| !v.watch.is_layout_changing.get()) else {
                return glib::ControlFlow::Break;
            };
            let side = if focus.is_ancestor(&v.side_page) { Side::Sidebar } else { Side::Content };
            v.watch.side.set(side);
            v.watch.widget.set(Some(&focus));
            if !v.split.is_collapsed() {
                v.split.set_show_content(side == Side::Content || v.sidebar_sel.n_items() == 0);
            }
            glib::ControlFlow::Break
        });
    }

    /// Whether the sidebar and the grid (or the one that shows alone) are on screen.
    fn are_sides_mapped(&self) -> bool {
        let (sidebar, content) = (self.sidebar_list.is_mapped(), self.stack.is_mapped());
        if self.split.is_collapsed() { sidebar || content } else { sidebar && content }
    }

    /// The sidebar and the grid went beside each other, or the other way: the focus stays where it
    /// was. (GTK gives it to whatever comes first, such as a rotate button.)
    fn put_focus_back(&self) {
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        // In a dialog, a menu, a message, the viewer.
        if !self.page.is_mapped() || focus.is_some_and(|f| is_in_menu(&f) || !f.is_ancestor(&self.page)) {
            return;
        }
        let was = self.watch.widget.upgrade().filter(|w| w.is_mapped() && !w.is_ancestor(&self.grid));
        if was.is_some_and(|w| w.grab_focus()) {
            return;
        }
        if self.watch.side.get() == Side::Sidebar && self.sidebar_list.is_mapped() {
            self.sidebar_list.grab_focus();
        } else {
            self.focus_grid();
        }
    }

    /// The sidebar doesn't show alone with nothing in it.
    pub(super) fn keep_sidebar_of_use(&self) {
        let has_places = self.sidebar_sel.n_items() > 0;
        self.content_page.set_can_pop(has_places);
        if !has_places {
            self.split.set_show_content(true);
        }
    }
}
