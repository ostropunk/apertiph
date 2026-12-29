//! GTK's side of the focus and the choice in the grid; and the focus when the page's layout changes, which
//! moves it too. The rule for them is in `focus_and_choice`, which must hear only of what the user does.
//! GTK moves the focus on its own too: it uses cells again for other pictures, and a menu that closes gives
//! the focus back to its cell. This file tells the two apart, and carries out what the rule decides.

use super::focus_and_choice::{ActionDecision, Choice, GridState, ListedItem};
use super::*;
use apertiph_core::fsx::name_of;

/// After a change of the list, GTK may still move the focus during this many frames.
const FRAMES_UNTIL_SETTLED: u32 = 3;

/// How many frames to wait, at most, until a new layout is on the screen.
const MAX_LAYOUT_FRAMES: u32 = 30;
/// How many times (once a frame) the focus is put back after a change of the layout: the side that comes up
/// takes the focus itself, some frames later.
const FOCUS_RESTORE_COUNT: u32 = 4;

/// A part of the page that can have the focus.
#[derive(Clone, Copy, Default, PartialEq)]
enum PageSide {
    Sidebar,
    #[default]
    Content,
}

/// What has happened to the focus, the choice and the layout.
#[derive(Default)]
pub(super) struct FocusTracking {
    /// The grid's list is changing: GTK moves the focus and the choice, not the user.
    is_list_changing: Cell<bool>,
    /// In how many more frames GTK may still move the focus after a change of the list.
    frames_to_settle: Cell<u32>,
    /// The user has gone to another view: the next list is that one's.
    is_view_new: Cell<bool>,
    /// The user changed the choice; or the focus may be in the wrong place. `sync_choice_and_focus` deals with
    /// both once GTK is done, and `is_sync_scheduled` says that it is about to run.
    has_choice_changed: Cell<bool>,
    must_check_focus: Cell<bool>,
    is_sync_scheduled: Cell<bool>,
    /// The focus was last in a menu, a dialog or a toast, which gives it back when it closes.
    is_focus_in_menu_or_dialog: Cell<bool>,
    is_focus_in_grid: Cell<bool>,
    /// The side and the widget that had the focus before the layout began to change, and whether it is
    /// changing now.
    focused_side: Cell<PageSide>,
    focused_widget: glib::WeakRef<gtk::Widget>,
    is_layout_changing: Cell<bool>,
}

fn to_listed_items(grid_items: &[GridItem]) -> Vec<ListedItem<'_>> {
    grid_items
        .iter()
        .map(|item| ListedItem { path: item.path(), is_tile: matches!(item, GridItem::Tile(_)) })
        .collect()
}

fn is_in_menu(widget: &gtk::Widget) -> bool {
    widget.ancestor(gtk::Popover::static_type()).is_some()
}

impl LibraryPage {
    pub(super) fn connect_focus(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.grid_selection.connect_selection_changed(move |selection, _, _| {
            let Some(library_page) =
                weak.upgrade().filter(|library_page| !library_page.focus_tracking.is_list_changing.get())
            else {
                return;
            };
            // Sub-folders' tiles can't be chosen, but Ctrl+A and the rubber band do it: undo that.
            let tile_count = library_page.tile_count();
            if (0..tile_count).any(|i| selection.is_selected(i)) {
                selection.unselect_range(0, tile_count);
                return;
            }
            library_page.focus_tracking.has_choice_changed.set(true);
            library_page.sync_choice_and_focus_soon();
            library_page.update_controls();
        });
        let weak = Rc::downgrade(self);
        self.window.connect_focus_widget_notify(move |_| {
            if let Some(library_page) = weak.upgrade() {
                library_page.note_focus_change();
                library_page.note_focused_side_soon();
            }
        });
        // Another page shows in the grid's place, or a button there came or went: the focus may have to move.
        // That waits until the page is on the screen: a widget that isn't can't take the focus.
        let weak = Rc::downgrade(self);
        let keep_focus_usable_soon = move || {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(library_page) = weak.upgrade() {
                    library_page.keep_focus_usable();
                }
            });
        };
        let on_stack_change = keep_focus_usable_soon.clone();
        self.content_stack.connect_visible_child_notify(move |_| on_stack_change());
        self.new_album_button.connect_visible_notify(move |_| keep_focus_usable_soon());
        let weak = Rc::downgrade(self);
        self.split_view.connect_collapsed_notify(move |_| {
            let Some(library_page) = weak.upgrade() else { return };
            library_page.focus_tracking.is_layout_changing.set(true);
            // Put the focus back once the sides are on the screen in the new layout (a widget that isn't can't
            // take it), and again in the next few frames: the page that comes up takes the focus itself.
            let (weak, frame_count, restore_count) =
                (Rc::downgrade(&library_page), Cell::new(0), Cell::new(0));
            library_page.page.add_tick_callback(move |_, _| {
                let Some(library_page) = weak.upgrade() else { return glib::ControlFlow::Break };
                frame_count.set(frame_count.get() + 1);
                if !library_page.are_sides_mapped() && frame_count.get() < MAX_LAYOUT_FRAMES {
                    return glib::ControlFlow::Continue;
                }
                library_page.restore_focus();
                restore_count.set(restore_count.get() + 1);
                if restore_count.get() < FOCUS_RESTORE_COUNT {
                    return glib::ControlFlow::Continue;
                }
                library_page.focus_tracking.is_layout_changing.set(false);
                library_page.note_focused_side_soon();
                glib::ControlFlow::Break
            });
        });
        // When only one side shows and the user goes from one to the other, the focus goes along.
        let weak = Rc::downgrade(self);
        self.split_view.connect_show_content_notify(move |split_view| {
            let Some(library_page) = weak.upgrade().filter(|_| split_view.is_collapsed()) else { return };
            glib::idle_add_local_once(move || library_page.focus_grid());
        });
    }

    // --- the view ------------------------------------------------------------------------

    /// Makes `view` (named `label`) the view shown: the next list is that one's.
    pub(super) fn set_shown_view(&self, view: View, label: String) {
        if self.shown_view.borrow().0 != view {
            self.leave_view();
        }
        *self.shown_view.borrow_mut() = (view, label);
    }

    /// Leaves the view shown: nothing in it stays chosen.
    pub(super) fn leave_view(&self) {
        self.focus_tracking.is_view_new.set(true);
        self.focus_tracking.is_list_changing.set(true);
        self.grid_selection.unselect_all();
        self.focus_tracking.is_list_changing.set(false);
        self.focus_tracking.has_choice_changed.set(false);
        self.focus_and_choice.borrow_mut().user_left_view();
        self.update_controls();
    }

    // --- the list ------------------------------------------------------------------------

    /// Shows `new_items` in the grid. Those of another view show from the top. In the same view only what
    /// differs changes, so the grid stays scrolled to where it is, and the rule (`focus_and_choice`) decides
    /// what is chosen and where the focus is.
    pub(super) fn show_items(&self, new_items: Vec<GridItem>) {
        self.sync_choice_and_focus();
        let is_view_new = self.focus_tracking.is_view_new.take();
        let old_items: Vec<GridItem> = (0..self.grid_items.n_items())
            .filter_map(|i| self.grid_items.item(i))
            .filter_map(|item| GridItem::from_model_item(&item))
            .collect();
        if old_items == new_items && !is_view_new && !self.focus_and_choice.borrow().is_waiting_for_list() {
            return;
        }
        let new_paths: Vec<&Path> = new_items.iter().map(GridItem::path).collect();
        let old_paths: Vec<&Path> = old_items.iter().map(GridItem::path).collect();
        let chosen_paths = if is_view_new { vec![] } else { self.chosen_paths() };
        self.focus_tracking.is_list_changing.set(true);
        let changes = if is_view_new {
            // (Again, as in `leave_view`: the user may have done something in the old list since.)
            self.focus_and_choice.borrow_mut().user_left_view();
            vec![list_change::ListChange {
                position: 0,
                removed_count: old_items.len(),
                added_range: 0..new_items.len(),
            }]
        } else {
            list_change::changes_between(&old_paths, &new_paths)
        };
        // In another order, the picture with the focus is taken out of the list and put in again: GTK
        // loses the focus then.
        let old_focus_index = self
            .focus_and_choice
            .borrow()
            .focus()
            .and_then(|focused_path| old_paths.iter().position(|path| *path == focused_path));
        let is_focus_lost = old_focus_index.is_some_and(|i| {
            changes
                .iter()
                .any(|change| (change.position..change.position + change.removed_count).contains(&i))
                && new_paths.contains(&old_paths[i])
        });
        let was_focus_in_grid = self.focused_list_item().is_some();
        for change in changes {
            let added_items: Vec<glib::BoxedAnyObject> =
                new_items[change.added_range].iter().cloned().map(GridItem::into_model_item).collect();
            self.grid_items.splice(change.position as u32, change.removed_count as u32, &added_items);
        }
        // Items that stay, but whose marks or previews have changed.
        for (i, new_item) in new_items.iter().enumerate() {
            let i = i as u32;
            let Some(model_item) = self.grid_items.item(i).and_downcast::<glib::BoxedAnyObject>() else {
                continue;
            };
            match new_item {
                _ if GridItem::from_model_item(model_item.upcast_ref()).as_ref() == Some(new_item) => {}
                // Changed inside its item, without telling the list: telling it takes longer the more pictures
                // change (seconds for 5,000). `refresh_marks` updates the cells.
                GridItem::Picture(picture) => drop(model_item.replace(picture.clone())),
                GridItem::Tile(_) => self.grid_items.splice(i, 1, &[new_item.clone().into_model_item()]),
            }
        }
        let Choice { paths: paths_to_choose, is_focus_moved } =
            self.focus_and_choice.borrow_mut().update_for_new_list(
                &to_listed_items(if is_view_new { &[] } else { &old_items }),
                chosen_paths,
                &to_listed_items(&new_items),
            );
        let chosen_positions = gtk::Bitset::new_empty();
        for (i, path) in new_paths.iter().enumerate() {
            if paths_to_choose.contains(*path) {
                chosen_positions.add(i as u32);
            }
        }
        if !self.grid_selection.selection().equals(&chosen_positions) {
            self.grid_selection
                .set_selection(&chosen_positions, &gtk::Bitset::new_range(0, new_paths.len() as u32));
        }
        // (If the focus is outside the grid, and only passes to a neighbour because its picture went, the
        // grid isn't scrolled to that one.)
        let is_choice_moved = is_focus_moved && !paths_to_choose.is_empty();
        if was_focus_in_grid
            || self.focused_list_item().is_some()
            || is_view_new
            || is_choice_moved
            || is_focus_lost
        {
            self.move_focus_to_its_picture();
        }
        // While a window over this one has the keyboard, GTK leaves the focus on the cell that is gone,
        // and then takes it to the start of the page.
        if was_focus_in_grid && self.focused_list_item().is_none() && !new_items.is_empty() {
            self.grid.grab_focus();
        }
        self.count_frames_until_settled();
        self.focus_tracking.is_list_changing.set(false);
        self.refresh_marks();
        self.update_controls();
    }

    fn count_frames_until_settled(&self) {
        if self.focus_tracking.frames_to_settle.replace(FRAMES_UNTIL_SETTLED) > 0 {
            return;
        }
        let weak = self.weak_self.clone();
        self.window.add_tick_callback(move |_, _| {
            let Some(library_page) = weak.upgrade() else { return glib::ControlFlow::Break };
            let frames_left = library_page.focus_tracking.frames_to_settle.get() - 1;
            library_page.focus_tracking.frames_to_settle.set(frames_left);
            if frames_left > 0 { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
        });
    }

    /// Whether the list changed so recently that GTK may still be moving the focus because of it.
    pub(super) fn has_list_just_changed(&self) -> bool {
        self.focus_tracking.frames_to_settle.get() > 0
    }

    // --- the focus -----------------------------------------------------------------------

    /// Called when the focus moves in the window. If it is on a picture now, the user moved it there, with
    /// these exceptions, where `sync_choice_and_focus` checks where it belongs: a menu or a dialog gave the
    /// focus back; the list has just changed; or the focus came into the grid from outside while one picture
    /// is chosen, which is then the one to have it.
    fn note_focus_change(&self) {
        let focus_tracking = &self.focus_tracking;
        if focus_tracking.is_list_changing.get() {
            return;
        }
        let Some(focus) = gtk::prelude::GtkWindowExt::focus(&self.window) else { return };
        let Some(path) = self.focused_path() else {
            focus_tracking
                .is_focus_in_menu_or_dialog
                .set(is_in_menu(&focus) || !focus.is_ancestor(&self.page));
            focus_tracking.is_focus_in_grid.set(focus == self.grid || focus.is_ancestor(&self.grid));
            return;
        };
        let was_in_menu_or_dialog = focus_tracking.is_focus_in_menu_or_dialog.replace(false);
        let was_in_grid = focus_tracking.is_focus_in_grid.replace(true);
        let is_one_chosen = self.chosen_count() == 1;
        if was_in_menu_or_dialog || self.has_list_just_changed() || !was_in_grid && is_one_chosen {
            focus_tracking.must_check_focus.set(true);
            self.sync_choice_and_focus_soon();
        } else if !focus_tracking.has_choice_changed.get() {
            self.focus_and_choice.borrow_mut().user_focused(&path, self.chosen_count() > 0);
        }
    }

    fn sync_choice_and_focus_soon(&self) {
        if self.focus_tracking.is_sync_scheduled.replace(true) {
            return;
        }
        let weak = self.weak_self.clone();
        glib::idle_add_local_full(glib::Priority::DEFAULT, move || {
            if let Some(library_page) = weak.upgrade() {
                library_page.sync_choice_and_focus();
            }
            glib::ControlFlow::Break
        });
    }

    /// Tells the rule (`focus_and_choice`) of the choice the user made, and moves the focus to where it
    /// belongs.
    pub(super) fn sync_choice_and_focus(&self) {
        self.focus_tracking.is_sync_scheduled.set(false);
        let must_check_focus = self.focus_tracking.must_check_focus.take();
        if self.focus_tracking.has_choice_changed.take() {
            let only_chosen_path = if self.chosen_count() == 1 {
                self.first_chosen_pictures(1).pop().map(|picture| picture.path)
            } else {
                None
            };
            self.focus_and_choice
                .borrow_mut()
                .user_chose(only_chosen_path.as_deref(), self.focused_path().as_deref());
            if only_chosen_path.is_some() {
                self.move_focus_to_its_picture();
            }
        } else if must_check_focus {
            self.move_focus_to_its_picture();
        }
    }

    /// Moves the grid's focus to the picture it belongs to. (If the focus is outside the grid, it stays there,
    /// and is on that picture when it comes into the grid.)
    fn move_focus_to_its_picture(&self) {
        // A menu in the grid gives it back when it closes.
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        if focus.is_some_and(|widget| widget.is_ancestor(&self.grid) && is_in_menu(&widget)) {
            return;
        }
        let path_to_focus = self.focus_and_choice.borrow().focus().map(Path::to_path_buf);
        if let Some(path_to_focus) = path_to_focus {
            // (Also when it seems to be there already: at the next arrow key, GTK might else go on from
            // another position.)
            if let Some(position) = self.position_in_grid(&path_to_focus) {
                self.grid.scroll_to(position, gtk::ListScrollFlags::FOCUS, None);
            }
        } else if let Some(focused_path) = self.focused_path() {
            self.focus_and_choice.borrow_mut().user_focused(&focused_path, false);
        }
    }

    /// The list item of the cell with the focus: a picture or a sub-folder's tile.
    pub(super) fn focused_list_item(&self) -> Option<gtk::ListItem> {
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window)?;
        let has_focus = |list_item: &gtk::ListItem| {
            list_item
                .child()
                .is_some_and(|cell| cell.is_ancestor(&focus) || cell == focus || focus.is_ancestor(&cell))
        };
        let focused_list_item =
            self.list_items.borrow().iter().filter_map(|weak_item| weak_item.upgrade()).find(has_focus);
        focused_list_item.filter(|_| focus.is_ancestor(&self.grid))
    }

    /// The path of the picture or folder in the grid that has the focus.
    pub(super) fn focused_path(&self) -> Option<PathBuf> {
        let focused_item = GridItem::from_model_item(&self.focused_list_item()?.item()?)?;
        Some(focused_item.path().to_path_buf())
    }

    /// The position of a picture or folder in the grid's list.
    pub(super) fn position_in_grid(&self, path: &Path) -> Option<u32> {
        let has_path = |item: glib::Object| {
            GridItem::from_model_item(&item).is_some_and(|grid_item| grid_item.path() == path)
        };
        (0..self.grid_items.n_items()).find(|&i| self.grid_items.item(i).is_some_and(has_path))
    }

    /// The pictures of which at least half can be seen (or as much as the grid has room for).
    pub(super) fn pictures_in_sight(&self) -> HashSet<PathBuf> {
        let height = self.grid.height() as f32;
        let is_in_sight = |cell: gtk::Widget| {
            let Some(bounds) = cell.compute_bounds(&self.grid).filter(|_| cell.is_mapped()) else {
                return false;
            };
            let visible_height = (bounds.y() + bounds.height()).min(height) - bounds.y().max(0.0);
            visible_height >= bounds.height().min(height) / 2.0
        };
        let list_items = self.list_items.borrow();
        let list_items_in_sight = list_items
            .iter()
            .filter_map(|weak_item| weak_item.upgrade())
            .filter(|list_item| list_item.child().is_some_and(is_in_sight));
        list_items_in_sight
            .filter_map(|list_item| list_item.item())
            .filter_map(|item| picture_of(&item))
            .map(|picture| picture.path)
            .collect()
    }

    // --- actions -------------------------------------------------------------------------

    /// The pictures an action is for, by the rule in `focus_and_choice`. Err: the action isn't to be done, and
    /// this is what to tell the user. (A picture out of sight is scrolled to.)
    pub(super) fn paths_for_action(&self) -> Result<Vec<PathBuf>, String> {
        self.sync_choice_and_focus();
        let chosen_paths = self.chosen_paths();
        let is_any_chosen = !chosen_paths.is_empty();
        let focused_item = self
            .focused_list_item()
            .and_then(|list_item| list_item.item())
            .and_then(|item| GridItem::from_model_item(&item));
        let action_decision = self.focus_and_choice.borrow_mut().decide_action(GridState {
            chosen_paths,
            focused_path: focused_item.as_ref().map(GridItem::path),
            is_tile_focused: matches!(focused_item, Some(GridItem::Tile(_))),
            paths_in_sight: &self.pictures_in_sight(),
        });
        match action_decision {
            ActionDecision::ActOn(paths) => {
                if !is_any_chosen {
                    // Its frame shows which one it is, also after a click (which hides the frame).
                    self.window.set_focus_visible(true);
                }
                Ok(paths)
            }
            ActionDecision::ScrollTo { path, picture_count } => {
                self.scroll_to_and_focus(&path);
                Err(match picture_count {
                    1 => t!("marks.wasnt_in_sight", name = name_of(&path)),
                    _ => tn!("marks.none_in_sight", picture_count),
                })
            }
            ActionDecision::PartOfChoiceLeft { left_count, chosen_count, scroll_to } => {
                if let Some(path) = scroll_to {
                    self.scroll_to_and_focus(&path);
                }
                Err(tn!("marks.part_left", left_count, chosen = chosen_count))
            }
            ActionDecision::FocusElsewhere { chosen_path, focused_path } => Err(t!(
                "marks.focus_elsewhere",
                chosen = name_of(&chosen_path),
                focused = name_of(&focused_path)
            )),
            ActionDecision::Nothing => Err(t!("marks.choose_first")),
        }
    }

    /// Scrolls to a picture and gives it the focus. If only the sidebar shows, the grid shows instead.
    fn scroll_to_and_focus(&self, path: &Path) {
        self.split_view.set_show_content(true);
        if let Some(position) = self.position_in_grid(path) {
            self.grid.grab_focus();
            self.grid.scroll_to(position, gtk::ListScrollFlags::FOCUS, None);
        }
        self.window.set_focus_visible(true);
    }

    // --- the page ------------------------------------------------------------------------

    /// Puts the focus where the user starts. For when the window has just been shown.
    pub fn focus_at_start(&self) {
        self.has_grid_had_focus.set(self.grid_items.n_items() > 0);
        self.focus_grid();
        self.move_focus_to_its_picture();
    }

    /// Whether the sidebar shows alone, in the grid's place.
    fn is_only_sidebar_shown(&self) -> bool {
        self.split_view.is_collapsed() && !self.split_view.shows_content()
    }

    /// Gives the grid the focus. If there is no grid to see: the sidebar if it covers the grid, else the button
    /// on the page in the grid's place, the sidebar, or the tabs.
    pub fn focus_grid(&self) {
        match self.content_stack.visible_child_name().as_deref() {
            _ if self.is_only_sidebar_shown() => self.sidebar_list.grab_focus(),
            Some("grid") => self.grid.grab_focus(),
            Some("welcome") => self.welcome_button.grab_focus(),
            _ if self.new_album_button.get_visible() => self.new_album_button.grab_focus(),
            _ if self.sidebar_selection.n_items() > 0 && !self.split_view.is_collapsed() => {
                self.sidebar_list.grab_focus()
            }
            _ => {
                let forward = gtk::DirectionType::TabForward;
                self.tab_switcher.child_focus(forward) || self.bottom_tab_bar.child_focus(forward)
            }
        };
    }

    /// When the viewer closes: moves the focus to the picture it showed last, if that is in the grid, as if
    /// the user had moved there. If one picture is chosen, the choice moves along; if several are, they stay
    /// chosen.
    pub fn return_from_viewer(&self, last_shown: Option<&Path>) {
        self.refresh_if_outdated();
        self.sync_choice_and_focus();
        let is_grid_shown = self.content_stack.visible_child_name().as_deref() == Some("grid");
        let position =
            last_shown.and_then(|last_shown| self.position_in_grid(last_shown)).filter(|_| is_grid_shown);
        let (Some(last_shown), Some(position)) = (last_shown, position) else { return self.focus_grid() };
        let mut scroll_flags = gtk::ListScrollFlags::FOCUS;
        match self.chosen_count() {
            0 => self.focus_and_choice.borrow_mut().user_chose(None, Some(last_shown)),
            1 => scroll_flags |= gtk::ListScrollFlags::SELECT,
            _ => self.focus_and_choice.borrow_mut().user_focused(last_shown, true),
        }
        self.grid.grab_focus(); // (scroll_to alone moves it only once the page is up)
        self.grid.scroll_to(position, scroll_flags, None);
        self.sync_choice_and_focus();
    }

    /// Moves the focus (`focus_grid`) if it is on something that is hidden or empty now. For when the grid gave
    /// way to another page, or came back. Without a focus no key works, not even those for the tabs.
    fn keep_focus_usable(&self) {
        if !self.page.is_mapped() {
            return;
        }
        let is_usable = gtk::prelude::GtkWindowExt::focus(&self.window).is_some_and(|widget| {
            let is_in_sidebar = widget == self.sidebar_list || widget.is_ancestor(&self.sidebar_list);
            let is_place_empty = is_in_sidebar && self.sidebar_selection.n_items() == 0
                // (An empty page's scrolled window takes the focus, without a name.)
                || !self.grid.is_mapped() && widget.is_ancestor(&self.content_stack);
            // (When the grid hides, GTK may have moved it on to a toast.)
            let is_in_toast = widget.ancestor(adw::ToastOverlay::static_type()).is_some()
                && !widget.is_ancestor(&self.page);
            widget.is_mapped() && !is_place_empty && !is_in_toast
        });
        if !is_usable {
            self.focus_grid();
        }
    }

    /// Notes which side of the page the focus is on, soon, and only if the layout isn't changing. It is that
    /// side that shows if the window gets too narrow for both.
    fn note_focused_side_soon(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::idle_add_local_full(glib::Priority::LOW, move || {
            let Some(library_page) = weak.upgrade() else { return glib::ControlFlow::Break };
            let focus = gtk::prelude::GtkWindowExt::focus(&library_page.window)
                .filter(|widget| widget.is_ancestor(&library_page.page));
            let Some(focus) = focus.filter(|_| !library_page.focus_tracking.is_layout_changing.get()) else {
                return glib::ControlFlow::Break;
            };
            let side = if focus.is_ancestor(&library_page.sidebar_page) {
                PageSide::Sidebar
            } else {
                PageSide::Content
            };
            library_page.focus_tracking.focused_side.set(side);
            library_page.focus_tracking.focused_widget.set(Some(&focus));
            if !library_page.split_view.is_collapsed() {
                library_page.split_view.set_show_content(
                    side == PageSide::Content || library_page.sidebar_selection.n_items() == 0,
                );
            }
            glib::ControlFlow::Break
        });
    }

    /// Whether both the sidebar and the grid are on the screen; or, if there is room for one only, one of them.
    fn are_sides_mapped(&self) -> bool {
        let (is_sidebar_mapped, is_content_mapped) =
            (self.sidebar_list.is_mapped(), self.content_stack.is_mapped());
        if self.split_view.is_collapsed() {
            is_sidebar_mapped || is_content_mapped
        } else {
            is_sidebar_mapped && is_content_mapped
        }
    }

    /// Puts the focus back where it was, after the layout changed between side by side and one at a time.
    /// (GTK gives it to whatever comes first, such as a rotate button.)
    fn restore_focus(&self) {
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        // The focus is in a dialog, a menu, a toast or the viewer: it stays there.
        if !self.page.is_mapped()
            || focus.is_some_and(|widget| is_in_menu(&widget) || !widget.is_ancestor(&self.page))
        {
            return;
        }
        let previous_widget = self
            .focus_tracking
            .focused_widget
            .upgrade()
            .filter(|widget| widget.is_mapped() && !widget.is_ancestor(&self.grid));
        if previous_widget.is_some_and(|widget| widget.grab_focus()) {
            return;
        }
        if self.focus_tracking.focused_side.get() == PageSide::Sidebar && self.sidebar_list.is_mapped() {
            self.sidebar_list.grab_focus();
        } else {
            self.focus_grid();
        }
    }

    /// Shows the grid's side if the sidebar is empty, and then lets the user not go back to it: an empty
    /// sidebar isn't shown alone.
    pub(super) fn hide_empty_sidebar(&self) {
        let has_sidebar_entries = self.sidebar_selection.n_items() > 0;
        self.content_page.set_can_pop(has_sidebar_entries);
        if !has_sidebar_entries {
            self.split_view.set_show_content(true);
        }
    }
}
