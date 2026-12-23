//! The edit page's pointer and keys: dragging makes a cover, moves one, or sizes it by a corner;
//! the arrows do the same for the chosen one.

use super::*;

/// How near a corner counts as on it, on screen.
const NEAR: f64 = 12.0;
/// Shorter than this (on screen), a drag was a click.
const CLICK: f64 = 4.0;

/// What a drag does.
#[derive(Clone, Copy)]
enum Drag {
    /// A new cover from here.
    New(Point),
    /// The chosen one moves.
    Move(Rect),
    /// The chosen one is sized; this corner stays.
    Size(Point),
}

impl Editor {
    /// The point of the picture at a place on the canvas (outside the picture too), and the scale.
    fn point(&self, x: f64, y: f64) -> Option<(Point, f64)> {
        let (left, top, scale) = self.widgets.canvas.placement()?;
        Some((Point::new((x - left) / scale, (y - top) / scale), scale))
    }

    fn size(&self) -> Option<(f64, f64)> {
        self.open.borrow().as_ref().map(|o| {
            let (w, h) = o.history.now().size;
            (f64::from(w), f64::from(h))
        })
    }

    /// The corner across from the chosen cover's one at `p`.
    fn corner_across(&self, p: Point, scale: f64) -> Option<Point> {
        let (_, r, _) = self.chosen_cover()?;
        let near = |a: f64, b: f64| (a - b).abs() * scale <= NEAR;
        let (left, right, top, bottom) = (r.x, r.x + r.w, r.y, r.y + r.h);
        [(left, top), (right, top), (left, bottom), (right, bottom)]
            .into_iter()
            .find(|(x, y)| near(p.x, *x) && near(p.y, *y))
            .map(|(x, y)| Point::new(left + right - x, top + bottom - y))
    }

    fn drag_from(&self, x: f64, y: f64) -> Option<Drag> {
        let (p, scale) = self.point(x, y)?;
        if let Some(across) = self.corner_across(p, scale) {
            return Some(Drag::Size(across));
        }
        // The chosen one first: it may lie under another.
        if let Some((_, r, _)) = self.chosen_cover().filter(|(_, r, _)| r.contains(p)) {
            return Some(Drag::Move(r));
        }
        let at = self.open.borrow().as_ref()?.history.now().cover_at(p);
        if at.is_some() {
            self.choose(at);
            return self.chosen_cover().map(|(_, r, _)| Drag::Move(r));
        }
        Some(Drag::New(p))
    }

    /// Where the drag, now (dx, dy) on screen from its start, puts the cover.
    fn dragged(&self, drag: Drag, start: (f64, f64), (dx, dy): (f64, f64)) -> Option<Rect> {
        let size = self.size()?;
        let (to, scale) = self.point(start.0 + dx, start.1 + dy)?;
        Some(match drag {
            Drag::New(from) | Drag::Size(from) => between(from, to, size),
            Drag::Move(r) => moved(r, dx / scale, dy / scale, size),
        })
    }

    pub(super) fn connect_input(self: &Rc<Self>) {
        let canvas = &self.widgets.canvas;
        let drag = gtk::GestureDrag::new();
        let current: Rc<Cell<Option<Drag>>> = Rc::default();
        let (weak, c) = (Rc::downgrade(self), current.clone());
        drag.connect_drag_begin(move |_, x, y| {
            let Some(e) = weak.upgrade() else { return };
            e.widgets.canvas.grab_focus();
            c.set(e.drag_from(x, y));
        });
        let (weak, c) = (Rc::downgrade(self), current.clone());
        drag.connect_drag_update(move |g, dx, dy| {
            let (Some(e), Some(drag), Some(start)) = (weak.upgrade(), c.get(), g.start_point()) else {
                return;
            };
            if dx.hypot(dy) >= CLICK {
                e.frame(e.dragged(drag, start, (dx, dy)));
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |g, dx, dy| {
            let (Some(e), Some(drag), Some(start)) = (weak.upgrade(), current.take(), g.start_point()) else {
                return;
            };
            if dx.hypot(dy) < CLICK {
                // A click beside the covers: none chosen.
                if matches!(drag, Drag::New(_)) && e.chosen.get().is_some() {
                    e.choose(None);
                }
                return e.update();
            }
            let whole = |r: &Rect| r.w >= 1.0 && r.h >= 1.0;
            if let Some(r) = e.dragged(drag, start, (dx, dy)).filter(whole) {
                match drag {
                    Drag::New(_) => e.hide(r),
                    Drag::Move(_) | Drag::Size(_) => e.place(r, false),
                }
            }
            e.update();
        });
        canvas.add_controller(drag);

        // The pointer says what a drag would do.
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            let Some(e) = weak.upgrade() else { return };
            let Some((p, scale)) = e.point(x, y) else { return };
            let over = |p| e.open.borrow().as_ref().is_some_and(|o| o.history.now().cover_at(p).is_some());
            let cursor = match e.corner_across(p, scale) {
                Some(across) if (across.x > p.x) == (across.y > p.y) => "nwse-resize",
                Some(_) => "nesw-resize",
                None if over(p) => "move",
                None => "crosshair",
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
            if e.chosen.get().is_some() {
                e.choose(None)
            } else {
                e.finish_first(|_| {})
            }
            glib::Propagation::Stop
        });
        self.page.add_controller(escape);
    }

    /// An arrow key on the chosen cover: moves it, with Shift sizes it, with Ctrl by one pixel.
    fn arrow(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) -> bool {
        let Some((dx, dy)) = keys::arrow(key) else { return false };
        let (Some((_, r, _)), Some(size)) = (self.chosen_cover(), self.size()) else { return false };
        let by = if state.contains(gdk::ModifierType::CONTROL_MASK) {
            1.0
        } else {
            (size.0.max(size.1) / 100.0).round().max(1.0)
        };
        let to = if state.contains(gdk::ModifierType::SHIFT_MASK) {
            Rect {
                w: (r.w + dx * by).clamp(1.0, (size.0 - r.x).max(1.0)),
                h: (r.h + dy * by).clamp(1.0, (size.1 - r.y).max(1.0)),
                ..r
            }
        } else {
            moved(r, dx * by, dy * by, size)
        };
        self.place(to, true);
        self.organiser.announce(&self.spoken());
        true
    }
}

/// The rectangle between two points, in whole pixels, as much of it as is in the picture.
fn between(a: Point, b: Point, (w, h): (f64, f64)) -> Rect {
    let inside = |p: Point| Point::new(p.x.round().clamp(0.0, w), p.y.round().clamp(0.0, h));
    Rect::between(inside(a), inside(b))
}

/// `r` moved, by whole pixels, no further than the picture's edges.
fn moved(r: Rect, dx: f64, dy: f64, (w, h): (f64, f64)) -> Rect {
    Rect {
        x: (r.x + dx).round().clamp(0.0, (w - r.w).max(0.0)),
        y: (r.y + dy).round().clamp(0.0, (h - r.h).max(0.0)),
        ..r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_stay_in_the_picture() {
        let size = (100.0, 50.0);
        let r = between(Point::new(-9.0, 10.4), Point::new(30.6, 90.0), size);
        assert_eq!(r, Rect { x: 0.0, y: 10.0, w: 31.0, h: 40.0 });
        assert_eq!(moved(r, 500.0, -500.0, size), Rect { x: 69.0, y: 0.0, w: 31.0, h: 40.0 });
        assert_eq!(moved(r, 1.4, 0.0, size).x, 1.0);
    }
}
