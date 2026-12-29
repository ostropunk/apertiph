//! The edit page's pointer and keys: dragging makes what the tool makes, moves the chosen item, or
//! sizes it by a handle; the arrows do the last two as well.

use super::*;
use apertiph_core::edits::{constrained_end, nearest_whole_point};

/// A pointer this near a handle, in screen pixels, takes hold of it.
const HANDLE_REACH_PX: f64 = 12.0;
/// The same for a finger. It is more, as a finger covers what it points at.
const FINGER_HANDLE_REACH_PX: f64 = 28.0;
/// A pointer this near a line, in screen pixels, is on it.
const LINE_REACH_PX: f64 = 6.0;
/// A drag shorter than this, in screen pixels, is a click.
const MAX_CLICK_DISTANCE_PX: f64 = 4.0;
/// A freehand line gets a new point each time the pointer has moved this far, in screen pixels.
const FREEHAND_STEP_PX: f64 = 1.5;

/// What a drag does.
#[derive(Clone)]
pub(super) enum DragAction {
    /// Something new from here.
    NewItem(Point),
    /// A freehand line: its points so far.
    Freehand(Vec<Point>),
    /// The chosen item moves.
    MoveItem(Item),
    /// It is sized by this handle.
    ResizeItem(Item, usize),
    Crop(cropping::CropDragAction),
}

/// How far a drag has come.
pub(super) struct DragMotion {
    pub position: Point,
    /// How far it is from where the drag began, in the picture's pixels.
    pub offset: (f64, f64),
    pub scale: f64,
    /// Shift: a square, a circle, a straight line.
    pub is_constrained: bool,
}

impl DragMotion {
    /// `point` (a handle or a corner) moved as far as the drag has. So it doesn't jump to a finger that
    /// took hold of it from beside it.
    pub fn move_point(&self, point: Point) -> Point {
        Point::new(point.x + self.offset.0, point.y + self.offset.1)
    }

    /// Too short for a drag.
    fn is_click(&self) -> bool {
        self.offset.0.hypot(self.offset.1) * self.scale < MAX_CLICK_DISTANCE_PX
    }
}

impl Editor {
    /// The point of the picture at this position on the canvas, and the scale. The point can lie outside
    /// the picture.
    fn point_and_scale_at(&self, x: f64, y: f64) -> Option<(Point, f64)> {
        let (left, top, scale) = self.widgets.canvas.placement()?;
        Some((Point::new((x - left) / scale, (y - top) / scale), scale))
    }

    /// The index of the item's handle at `point`, or no further than `reach` from it, in the picture's
    /// pixels.
    fn handle_index_at(&self, item: &Item, point: Point, reach: f64) -> Option<usize> {
        let is_near = |handle: &Point| (handle.x - point.x).abs().max((handle.y - point.y).abs()) <= reach;
        // The last handle (lower right) first. All handles of a tiny item are this near, and it should
        // then grow to the right and down.
        item.handles().iter().rposition(is_near)
    }

    /// Whether a drag from `point` moves the chosen item. With the Select tool, a drag from inside its
    /// frame does too.
    fn can_move_item_from(&self, item: &Item, point: Point, scale: f64) -> bool {
        match self.tool_options.get().tool {
            Tool::Draw => false,
            Tool::Select if item.bounds().is_some_and(|bounds| bounds.contains(point)) => true,
            _ => item.touches(point, LINE_REACH_PX / scale),
        }
    }

    fn item_index_at(&self, point: Point, scale: f64) -> Option<usize> {
        self.open_picture.borrow().as_ref()?.history.current().item_index_at(point, LINE_REACH_PX / scale)
    }

    /// What a drag from this position on the canvas does. With the Select tool, it also chooses the item
    /// there.
    pub(super) fn start_drag(&self, x: f64, y: f64, is_touch: bool) -> Option<DragAction> {
        let (point, scale) = self.point_and_scale_at(x, y)?;
        let reach = if is_touch { FINGER_HANDLE_REACH_PX } else { HANDLE_REACH_PX } / scale;
        // The chosen one first: it may lie under another.
        if let Some((_, item)) = self.chosen_item() {
            if let Some(handle_index) = self.handle_index_at(&item, point, reach) {
                return Some(DragAction::ResizeItem(item, handle_index));
            }
            if self.can_move_item_from(&item, point, scale) {
                return Some(DragAction::MoveItem(item));
            }
        }
        match self.tool_options.get().tool {
            Tool::Crop => self.crop_drag_action_from(point, reach).map(DragAction::Crop),
            Tool::Draw => Some(DragAction::Freehand(vec![point])),
            Tool::Select => {
                self.choose_item(self.item_index_at(point, scale));
                self.chosen_item().map(|(_, item)| DragAction::MoveItem(item))
            }
            _ => Some(DragAction::NewItem(point)),
        }
    }

    /// The item as the drag has made it so far. None: there is nothing to see.
    fn dragged_item(&self, drag: &mut DragAction, motion: &DragMotion) -> Option<Item> {
        let (picture_size, options) = (self.picture_size()?, self.tool_options.get());
        let item = match drag {
            DragAction::NewItem(from) => {
                let from = nearest_whole_point(*from, picture_size);
                let new_item = options.new_item(from, from, picture_size)?;
                let to = if motion.is_constrained {
                    constrained_end(from, motion.position, new_item.is_line(), picture_size)
                } else {
                    nearest_whole_point(motion.position, picture_size)
                };
                new_item.stretched_between(from, to)
            }
            DragAction::Freehand(points) => {
                let last_point = points.last()?;
                if (motion.position.x - last_point.x).hypot(motion.position.y - last_point.y) * motion.scale
                    >= FREEHAND_STEP_PX
                {
                    points.push(motion.position);
                }
                Item::Freehand { points: points.clone(), pen: options.new_pen(picture_size) }
            }
            DragAction::MoveItem(item) => item.moved_by(motion.offset.0, motion.offset.1, picture_size),
            DragAction::Crop(_) => return None,
            DragAction::ResizeItem(item, handle_index) => {
                let handle = *item.handles().get(*handle_index)?;
                item.with_handle_at(
                    *handle_index,
                    motion.move_point(handle),
                    motion.is_constrained,
                    picture_size,
                )
            }
        };
        // A hidden area is at least one whole pixel.
        let is_visible = !matches!(&item, Item::HiddenArea { area, .. } if area.w < 1.0 || area.h < 1.0);
        is_visible.then_some(item)
    }

    /// Shows what the drag has made so far.
    pub(super) fn preview_drag(&self, drag: &mut DragAction, motion: &DragMotion) {
        // A freehand line shows from its start, however short it is.
        if motion.is_click() && !matches!(drag, DragAction::Freehand(_)) {
            return;
        }
        if let DragAction::Crop(crop) = drag {
            return self.preview_crop(crop, motion);
        }
        if let Some(item) = self.dragged_item(drag, motion) {
            let is_new_item = matches!(drag, DragAction::NewItem(_) | DragAction::Freehand(_));
            self.preview_item(self.chosen_index.get().filter(|_| !is_new_item), &item);
            if let DragAction::Freehand(_) = drag {
                self.show_resize_outline(None);
            }
        }
    }

    pub(super) fn end_drag(self: &Rc<Self>, mut drag: DragAction, motion: &DragMotion) {
        let item = self.dragged_item(&mut drag, motion);
        match (&drag, item) {
            // A freehand line isn't chosen when it is done, so that the next one can start on top of it.
            (DragAction::Freehand(_), Some(item)) => self.add_item(item),
            _ if motion.is_click() => {
                let start =
                    Point::new(motion.position.x - motion.offset.0, motion.position.y - motion.offset.1);
                self.handle_click(&drag, start, motion.scale);
            }
            (DragAction::Crop(crop), _) => self.end_crop_drag(crop, motion),
            (DragAction::NewItem(_), Some(item)) => self.add_and_choose_item(item),
            (_, Some(item)) => self.replace_chosen_item(item, false),
            _ => {}
        }
        if self.text_being_written.borrow().is_none() {
            self.end_preview();
        }
    }

    /// A click that dragged nothing, at `point`.
    fn handle_click(self: &Rc<Self>, drag: &DragAction, point: Point, scale: f64) {
        let tool = self.tool_options.get().tool;
        if let DragAction::NewItem(_) = drag {
            let index = self.item_index_at(point, scale);
            if index.is_some() || self.chosen_index.get().is_some() {
                self.choose_item(index);
            }
        }
        if tool == Tool::Text && !self.write_in_chosen_text() && self.chosen_index.get().is_none() {
            if let Some(picture_size) = self.picture_size() {
                self.open_text_field(
                    None,
                    self.tool_options.get().new_text(nearest_whole_point(point, picture_size), picture_size),
                );
            }
        }
    }

    pub(super) fn connect_input(self: &Rc<Self>) {
        let canvas = &self.widgets.canvas;
        let drag_gesture = gtk::GestureDrag::new();
        let weak = Rc::downgrade(self);
        drag_gesture.connect_drag_begin(move |gesture, x, y| {
            let Some(editor) = weak.upgrade() else { return };
            editor.widgets.canvas.grab_focus();
            let event_type = gesture.current_event().map(|event| event.event_type());
            let is_touch =
                matches!(event_type, Some(gdk::EventType::TouchBegin | gdk::EventType::TouchUpdate));
            let drag = editor.start_drag(x, y, is_touch);
            editor.is_dragging.set(drag.is_some());
            *editor.drag_action.borrow_mut() = drag;
        });
        let current_motion = |editor: &Editor, gesture: &gtk::GestureDrag, dx: f64, dy: f64| {
            let (x, y) = gesture.start_point()?;
            let (position, scale) = editor.point_and_scale_at(x + dx, y + dy)?;
            let is_constrained = gesture.current_event_state().contains(gdk::ModifierType::SHIFT_MASK);
            Some(DragMotion { position, offset: (dx / scale, dy / scale), scale, is_constrained })
        };
        let weak = Rc::downgrade(self);
        drag_gesture.connect_drag_update(move |gesture, dx, dy| {
            let Some(editor) = weak.upgrade() else { return };
            let Some(drag) = &mut *editor.drag_action.borrow_mut() else { return };
            let Some(motion) = current_motion(&editor, gesture, dx, dy) else { return };
            if !motion.is_click() {
                // Otherwise a finger that moves right would swipe the page away.
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
            editor.preview_drag(drag, &motion);
        });
        let weak = Rc::downgrade(self);
        drag_gesture.connect_drag_end(move |gesture, dx, dy| {
            let Some(editor) = weak.upgrade() else { return };
            let Some(drag) = editor.drag_action.take() else { return };
            editor.is_dragging.set(false);
            let Some(motion) = current_motion(&editor, gesture, dx, dy) else { return };
            editor.end_drag(drag, &motion);
        });
        // The system took the pointer: nothing was dragged.
        let weak = Rc::downgrade(self);
        drag_gesture.connect_cancel(move |_, _| {
            if let Some(editor) = weak.upgrade().filter(|editor| editor.drag_action.take().is_some()) {
                editor.is_dragging.set(false);
                editor.end_preview();
            }
        });
        canvas.add_controller(drag_gesture);

        // With the Select tool, a double click on a text opens it for writing. (With the Text tool, one
        // click does.)
        let click_gesture = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        click_gesture.connect_released(move |_, press_count, _, _| {
            let Some(editor) = weak
                .upgrade()
                .filter(|editor| press_count == 2 && editor.tool_options.get().tool == Tool::Select)
            else {
                return;
            };
            editor.write_in_chosen_text();
        });
        canvas.add_controller(click_gesture);

        // The pointer's shape shows what a drag from there would do.
        let motion_controller = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion_controller.connect_motion(move |_, x, y| {
            let Some(editor) = weak.upgrade() else { return };
            let Some((point, scale)) = editor.point_and_scale_at(x, y) else { return };
            let tool = editor.tool_options.get().tool;
            let chosen_item = editor.chosen_item().map(|(_, item)| item);
            let reach = HANDLE_REACH_PX / scale;
            let handle_index = match &chosen_item {
                Some(item) => editor.handle_index_at(item, point, reach),
                None => editor.crop_corner_index_at(point, reach),
            };
            let cursor = match (&chosen_item, handle_index) {
                (Some(item), Some(_)) if item.is_line() => "pointer",
                (_, Some(0 | 3)) => "nwse-resize",
                (_, Some(_)) => "nesw-resize",
                (Some(item), None) if editor.can_move_item_from(item, point, scale) => "move",
                _ if editor.can_move_crop_from(point) => "move",
                _ if tool == Tool::Select => {
                    if editor.item_index_at(point, scale).is_some() {
                        "move"
                    } else {
                        "default"
                    }
                }
                _ if tool == Tool::Text => "text",
                _ => "crosshair",
            };
            editor.widgets.canvas.set_cursor_from_name(Some(cursor));
        });
        canvas.add_controller(motion_controller);

        let key_controller = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        key_controller.connect_key_pressed(move |_, key, _, modifiers| {
            let Some(editor) = weak.upgrade() else { return glib::Propagation::Proceed };
            if editor.handle_arrow_key(key, modifiers) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        canvas.add_controller(key_controller);

        // Escape ends the writing of a text, else unchooses the item, else leaves the page. (An open menu
        // gets the key first and closes.)
        let escape_controller = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        escape_controller.connect_key_pressed(move |_, key, _, _| {
            let Some(editor) = weak.upgrade().filter(|_| key == gdk::Key::Escape) else {
                return glib::Propagation::Proceed;
            };
            if editor.is_dragging.get() || keys::is_from_key_repeat() {
                // Only letting go of the button ends a drag. And a key held down closes one thing, not
                // everything.
            } else if editor.text_being_written.borrow().is_some() {
                editor.finish_text();
            } else if editor.chosen_index.get().is_some() {
                editor.choose_item(None);
            } else {
                editor.ask_and_leave(|_| {});
            }
            glib::Propagation::Stop
        });
        self.page.add_controller(escape_controller);
    }

    /// An arrow key moves the chosen item, or the crop. With Shift it sizes it, by the lower right corner
    /// or the end of a line. With Ctrl it goes by one pixel. False: the key wasn't an arrow, or there is
    /// nothing to move.
    fn handle_arrow_key(self: &Rc<Self>, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
        let Some((dx, dy)) = keys::arrow_direction(key) else { return false };
        if self.text_being_written.borrow().is_some() || self.is_dragging.get() {
            return false;
        }
        let Some(picture_size) = self.picture_size() else { return false };
        let is_one_pixel = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
        let step = if is_one_pixel {
            1.0
        } else {
            (f64::from(picture_size.0.max(picture_size.1)) / 100.0).round().max(1.0)
        };
        let is_sizing = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
        if self.active_crop().is_some() {
            self.nudge_crop(dx * step, dy * step, is_sizing);
        } else if let Some((_, item)) = self.chosen_item() {
            self.nudge_item(&item, (dx * step, dy * step), is_sizing, picture_size);
        } else {
            return false;
        }
        // It is shown in full, and told to a screen reader, once no key has been pressed for a moment.
        self.show_edits_after_last_nudge();
        self.has_unannounced_nudge.set(true);
        true
    }

    fn nudge_item(
        self: &Rc<Self>,
        item: &Item,
        (dx, dy): (f64, f64),
        is_sizing: bool,
        picture_size: (u32, u32),
    ) {
        if is_sizing {
            let handles = item.handles();
            let (Some(first_handle), Some(last_handle)) = (handles.first(), handles.last()) else { return };
            let mut target = Point::new(last_handle.x + dx, last_handle.y + dy);
            if !item.is_line() {
                // Never past the opposite corner.
                target = Point::new(target.x.max(first_handle.x + 1.0), target.y.max(first_handle.y + 1.0));
            }
            self.replace_chosen_item(
                item.with_handle_at(handles.len() - 1, target, false, picture_size),
                true,
            );
        } else {
            self.replace_chosen_item(item.moved_by(dx, dy, picture_size), true);
        }
    }
}
