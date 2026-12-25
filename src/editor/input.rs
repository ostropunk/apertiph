//! The edit page's pointer and keys: dragging makes what the tool makes, moves the chosen item, or
//! sizes it by a handle; the arrows do the last two as well.

use super::*;
use crate::edits::{even, inside};

/// How near a handle counts as on it, on screen.
const NEAR: f64 = 12.0;
/// How near a line counts as on it, on screen.
const REACH: f64 = 6.0;
/// Shorter than this (on screen), a drag was a click.
const CLICK: f64 = 4.0;
/// A freehand line gets a new point this often, on screen.
const STROKE: f64 = 1.5;

/// What a drag does.
#[derive(Clone)]
enum Drag {
    /// Something new from here.
    New(Point),
    /// A freehand line, so far.
    Stroke(Vec<Point>),
    /// The chosen item moves.
    Move(Item),
    /// It is sized by this handle.
    Size(Item, usize),
}

/// Where a drag is now.
struct Way {
    to: Point,
    /// How far from its start, in the picture.
    by: (f64, f64),
    scale: f64,
    /// Shift: a square, a circle, a straight line.
    even: bool,
}

impl Editor {
    /// The point of the picture at a place on the canvas (outside the picture too), and the scale.
    fn point(&self, x: f64, y: f64) -> Option<(Point, f64)> {
        let (left, top, scale) = self.widgets.canvas.placement()?;
        Some((Point::new((x - left) / scale, (y - top) / scale), scale))
    }

    /// The chosen item's handle at `p`.
    fn handle_at(&self, item: &Item, p: Point, scale: f64) -> Option<usize> {
        let near = |h: &Point| (h.x - p.x).abs().max((h.y - p.y).abs()) * scale <= NEAR;
        // The last first: a tiny one grows the way it is read.
        item.handles().iter().rposition(near)
    }

    /// Whether a drag from `p` moves the chosen item. With the Select tool also from inside its frame.
    fn moves(&self, item: &Item, p: Point, scale: f64) -> bool {
        match self.style.get().tool {
            Tool::Draw => false,
            Tool::Select if item.bounds().is_some_and(|b| b.contains(p)) => true,
            _ => item.touches(p, REACH / scale),
        }
    }

    fn item_at(&self, p: Point, scale: f64) -> Option<usize> {
        self.open.borrow().as_ref()?.history.now().item_at(p, REACH / scale)
    }

    fn drag_from(&self, x: f64, y: f64) -> Option<Drag> {
        let (p, scale) = self.point(x, y)?;
        // The chosen one first: it may lie under another.
        if let Some((_, item)) = self.chosen_item() {
            if let Some(nr) = self.handle_at(&item, p, scale) {
                return Some(Drag::Size(item, nr));
            }
            if self.moves(&item, p, scale) {
                return Some(Drag::Move(item));
            }
        }
        match self.style.get().tool {
            Tool::Draw => Some(Drag::Stroke(vec![p])),
            Tool::Select => {
                self.choose(self.item_at(p, scale));
                self.chosen_item().map(|(_, item)| Drag::Move(item))
            }
            _ => Some(Drag::New(p)),
        }
    }

    /// The item as the drag has it now. None: nothing to see.
    fn dragged(&self, drag: &mut Drag, way: &Way) -> Option<Item> {
        let (size, style) = (self.size()?, self.style.get());
        let item = match drag {
            Drag::New(from) => {
                let from = inside(*from, size);
                let new = style.item(from, from, size)?;
                let to =
                    if way.even { even(from, way.to, new.is_line(), size) } else { inside(way.to, size) };
                new.between(from, to)
            }
            Drag::Stroke(points) => {
                let last = points.last()?;
                if (way.to.x - last.x).hypot(way.to.y - last.y) * way.scale >= STROKE {
                    points.push(way.to);
                }
                Item::Draw { points: points.clone(), pen: style.pen(size) }
            }
            Drag::Move(item) => item.moved(way.by.0, way.by.1, size),
            Drag::Size(item, nr) => item.with_handle(*nr, way.to, way.even, size),
        };
        // What is hidden is whole pixels, at least one.
        let seen = !matches!(&item, Item::Hide { area, .. } if area.w < 1.0 || area.h < 1.0);
        seen.then_some(item)
    }

    /// A click that dragged nothing, at a place on the canvas.
    fn clicked(self: &Rc<Self>, drag: &Drag, x: f64, y: f64) {
        let Some((p, scale)) = self.point(x, y) else { return };
        let tool = self.style.get().tool;
        if let Drag::New(_) = drag {
            let at = self.item_at(p, scale);
            if at.is_some() || self.chosen.get().is_some() {
                self.choose(at);
            }
        }
        if tool == Tool::Text && !self.write_chosen() && self.chosen.get().is_none() {
            if let Some(size) = self.size() {
                self.write(None, self.style.get().text(inside(p, size), size));
            }
        }
    }

    pub(super) fn connect_input(self: &Rc<Self>) {
        let canvas = &self.widgets.canvas;
        let drag = gtk::GestureDrag::new();
        let current: Rc<RefCell<Option<Drag>>> = Rc::default();
        let (weak, c) = (Rc::downgrade(self), current.clone());
        drag.connect_drag_begin(move |_, x, y| {
            let Some(e) = weak.upgrade() else { return };
            e.widgets.canvas.grab_focus();
            let drag = e.drag_from(x, y);
            e.dragging.set(drag.is_some());
            *c.borrow_mut() = drag;
        });
        let way = |e: &Editor, g: &gtk::GestureDrag, dx: f64, dy: f64| {
            let (x, y) = g.start_point()?;
            let (to, scale) = e.point(x + dx, y + dy)?;
            let even = g.current_event_state().contains(gdk::ModifierType::SHIFT_MASK);
            Some(Way { to, by: (dx / scale, dy / scale), scale, even })
        };
        let (weak, c) = (Rc::downgrade(self), current.clone());
        drag.connect_drag_update(move |g, dx, dy| {
            let (Some(e), Some(drag)) = (weak.upgrade(), &mut *c.borrow_mut()) else { return };
            let Some(way) = way(&e, g, dx, dy) else { return };
            // A freehand line counts from its start, however short it stays.
            if dx.hypot(dy) >= CLICK || matches!(drag, Drag::Stroke(_)) {
                if let Some(item) = e.dragged(drag, &way) {
                    let new = matches!(drag, Drag::New(_) | Drag::Stroke(_));
                    e.preview(e.chosen.get().filter(|_| !new), &item);
                    if let Drag::Stroke(_) = drag {
                        e.frame(None);
                    }
                }
            }
        });
        let (weak, c) = (Rc::downgrade(self), current.clone());
        drag.connect_drag_end(move |g, dx, dy| {
            let (Some(e), Some(mut drag)) = (weak.upgrade(), c.take()) else { return };
            e.dragging.set(false);
            let Some(way) = way(&e, g, dx, dy) else { return };
            let click = dx.hypot(dy) < CLICK;
            let item = e.dragged(&mut drag, &way);
            match (&drag, item) {
                // Not chosen: the next one starts anywhere, also on this one.
                (Drag::Stroke(_), Some(item)) => e.push(item),
                (Drag::New(_) | Drag::Move(_) | Drag::Size(..), _) if click => {
                    if let Some((x, y)) = g.start_point() {
                        e.clicked(&drag, x, y);
                    }
                }
                (Drag::New(_), Some(item)) => e.add(item),
                (_, Some(item)) => e.replace(item, false),
                _ => {}
            }
            if e.writing.borrow().is_none() {
                e.end_preview();
            }
        });
        // The system took the pointer: nothing was dragged.
        let weak = Rc::downgrade(self);
        drag.connect_cancel(move |_, _| {
            if let Some(e) = weak.upgrade().filter(|_| current.take().is_some()) {
                e.dragging.set(false);
                e.end_preview();
            }
        });
        canvas.add_controller(drag);

        // A double click on a text writes in it, whatever the tool.
        let clicks = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        clicks.connect_released(move |_, n, _, _| {
            let Some(e) = weak.upgrade().filter(|e| n == 2 && e.style.get().tool == Tool::Select) else {
                return;
            };
            e.write_chosen();
        });
        canvas.add_controller(clicks);

        // The pointer says what a drag would do.
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            let Some(e) = weak.upgrade() else { return };
            let Some((p, scale)) = e.point(x, y) else { return };
            let tool = e.style.get().tool;
            let chosen = e.chosen_item().map(|(_, item)| item);
            let handle = chosen.as_ref().and_then(|i| e.handle_at(i, p, scale));
            let cursor = match (&chosen, handle) {
                (Some(i), Some(_)) if i.is_line() => "pointer",
                (Some(_), Some(0 | 3)) => "nwse-resize",
                (Some(_), Some(_)) => "nesw-resize",
                (Some(i), None) if e.moves(i, p, scale) => "move",
                _ if tool == Tool::Select => {
                    if e.item_at(p, scale).is_some() {
                        "move"
                    } else {
                        "default"
                    }
                }
                _ if tool == Tool::Text => "text",
                _ => "crosshair",
            };
            e.widgets.canvas.set_cursor_from_name(Some(cursor));
        });
        canvas.add_controller(motion);

        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(e) = weak.upgrade() else { return glib::Propagation::Proceed };
            if e.arrow(key, state) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        canvas.add_controller(keys);

        // Escape: first no cover chosen, then out. (After an open menu, which closes on it.)
        let escape = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        escape.connect_key_pressed(move |_, key, _, _| {
            let Some(e) = weak.upgrade().filter(|_| key == gdk::Key::Escape) else {
                return glib::Propagation::Proceed;
            };
            if e.dragging.get() || keys::is_repeating() {
                // A drag ends with the button. And a key held down closes one thing, not all.
            } else if e.writing.borrow().is_some() {
                e.finish_writing();
            } else if e.chosen.get().is_some() {
                e.choose(None);
            } else {
                e.finish_first(|_| {});
            }
            glib::Propagation::Stop
        });
        self.page.add_controller(escape);
    }

    /// An arrow key on the chosen item: moves it, with Shift sizes it (its lower right corner, or
    /// where a line ends), with Ctrl by one pixel.
    fn arrow(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) -> bool {
        let Some((dx, dy)) = keys::arrow(key) else { return false };
        if self.writing.borrow().is_some() || self.dragging.get() {
            return false;
        }
        let (Some((_, item)), Some(size)) = (self.chosen_item(), self.size()) else { return false };
        let one = state.contains(gdk::ModifierType::CONTROL_MASK);
        let by = if one { 1.0 } else { (f64::from(size.0.max(size.1)) / 100.0).round().max(1.0) };
        if state.contains(gdk::ModifierType::SHIFT_MASK) {
            let handles = item.handles();
            let (Some(first), Some(last)) = (handles.first(), handles.last()) else { return true };
            let mut to = Point::new(last.x + dx * by, last.y + dy * by);
            if !item.is_line() {
                // Never past the corner across.
                to = Point::new(to.x.max(first.x + 1.0), to.y.max(first.y + 1.0));
            }
            self.replace(item.with_handle(handles.len() - 1, to, false, size), true);
        } else {
            self.replace(item.moved(dx * by, dy * by, size), true);
        }
        self.show_soon();
        self.nudged.set(true);
        true
    }
}
