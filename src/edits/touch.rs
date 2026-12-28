//! Where the items are, for choosing, moving and sizing them by pointer or keys.

use super::{Cover, Edits, Item, Outline, Pen, Point, Rect, draw};

impl Item {
    /// The straight box around it. None: not Apertiph's to edit.
    pub fn bounds(&self) -> Option<Rect> {
        match self {
            Item::Text { .. } => draw::ink(self),
            Item::Draw { points, .. } => {
                let first = *points.first()?;
                let (mut a, mut b) = (first, first);
                for p in points {
                    a = Point::new(a.x.min(p.x), a.y.min(p.y));
                    b = Point::new(b.x.max(p.x), b.y.max(p.y));
                }
                Some(Rect::between(a, b))
            }
            _ => {
                let handles = self.handles();
                Some(Rect::between(*handles.first()?, *handles.last()?))
            }
        }
    }

    /// Whether `p` is on it, or as near its lines as `reach`.
    pub fn touches(&self, p: Point, reach: f64) -> bool {
        let reach = reach + self.pen().map_or(0.0, |pen| pen.width / 2.0);
        let near = |a: Point, b: Point| to_line(p, a, b) <= reach;
        match self {
            Item::Hide { area, .. } => area.contains(p),
            Item::Text { .. } => self.bounds().is_some_and(|b| b.contains(p)),
            Item::Draw { points, .. } => match points[..] {
                [only] => near(only, only),
                _ => points.windows(2).any(|w| near(w[0], w[1])),
            },
            Item::Arrow { from: a, to: b, .. } | Item::Shape { outline: Outline::Line(a, b), .. } => {
                near(*a, *b)
            }
            Item::Shape { outline: Outline::Box(r), .. } => {
                let [a, b, c, d] = corners(*r);
                near(a, b) || near(b, d) || near(d, c) || near(c, a)
            }
            Item::Shape { outline: Outline::Ellipse(r), .. } => {
                let (rx, ry) = ((r.w / 2.0).max(0.5), (r.h / 2.0).max(0.5));
                let out = ((p.x - r.x - rx) / rx).hypot((p.y - r.y - ry) / ry);
                (out - 1.0).abs() * rx.min(ry) <= reach
            }
            Item::Other(_) => false,
        }
    }

    /// What its lines are drawn with.
    pub fn pen(&self) -> Option<&Pen> {
        match self {
            Item::Draw { pen, .. } | Item::Arrow { pen, .. } | Item::Shape { pen, .. } => Some(pen),
            _ => None,
        }
    }

    pub fn pen_mut(&mut self) -> Option<&mut Pen> {
        match self {
            Item::Draw { pen, .. } | Item::Arrow { pen, .. } | Item::Shape { pen, .. } => Some(pen),
            _ => None,
        }
    }

    /// Every point of it, put through `f`.
    pub fn map(&mut self, f: impl Fn(Point) -> Point) {
        match self {
            Item::Hide { area: r, .. }
            | Item::Shape { outline: Outline::Box(r) | Outline::Ellipse(r), .. } => {
                let (a, b) = r.corners();
                *r = Rect::between(f(a), f(b));
            }
            Item::Text { at, .. } => *at = f(*at),
            Item::Draw { points, .. } => points.iter_mut().for_each(|p| *p = f(*p)),
            Item::Arrow { from: a, to: b, .. } | Item::Shape { outline: Outline::Line(a, b), .. } => {
                (*a, *b) = (f(*a), f(*b));
            }
            Item::Other(_) => {}
        }
    }

    /// The points it is sized by: a box's corners (left to right, the upper ones first) or a line's
    /// ends. None for text and freehand lines.
    pub fn handles(&self) -> Vec<Point> {
        match self {
            Item::Hide { area: r, .. }
            | Item::Shape { outline: Outline::Box(r) | Outline::Ellipse(r), .. } => corners(*r).to_vec(),
            Item::Arrow { from: a, to: b, .. } | Item::Shape { outline: Outline::Line(a, b), .. } => {
                vec![*a, *b]
            }
            _ => vec![],
        }
    }

    /// Whether it goes from one point to another, not around a box.
    pub fn is_line(&self) -> bool {
        matches!(self, Item::Arrow { .. } | Item::Shape { outline: Outline::Line(..), .. })
    }

    /// Between these two points instead: `from` and `to` of a line, opposite corners of a box.
    pub fn between(&self, a: Point, b: Point) -> Item {
        let mut item = self.clone();
        match &mut item {
            Item::Hide { area, cover } => {
                *area = Rect::between(a, b);
                if let Cover::Blur(_) = cover {
                    *cover = Cover::blur_for(*area);
                }
            }
            Item::Arrow { from, to, .. } => (*from, *to) = (a, b),
            Item::Shape { outline, .. } => match outline {
                Outline::Box(r) | Outline::Ellipse(r) => *r = Rect::between(a, b),
                Outline::Line(from, to) => (*from, *to) = (a, b),
            },
            Item::Text { .. } | Item::Draw { .. } | Item::Other(_) => {}
        }
        item
    }

    /// With handle `nr` at `to`; the one across from it stays. `even`: see `even`.
    pub fn with_handle(&self, nr: usize, to: Point, even: bool, size: (u32, u32)) -> Item {
        let handles = self.handles();
        let Some(&fixed) = handles.len().checked_sub(nr + 1).and_then(|i| handles.get(i)) else {
            return self.clone();
        };
        let to = if even { self::even(fixed, to, self.is_line(), size) } else { inside(to, size) };
        // A line keeps its direction.
        if nr == 0 { self.between(to, fixed) } else { self.between(fixed, to) }
    }

    /// Moved, but not out of the picture: a cover stays whole in it, by whole pixels, the middle
    /// of anything else does.
    pub fn moved(&self, dx: f64, dy: f64, (w, h): (u32, u32)) -> Item {
        let Some(b) = self.bounds() else { return self.clone() };
        let (w, h) = (f64::from(w), f64::from(h));
        let within = |start: f64, len: f64, by: f64, whole: f64| {
            if let Item::Hide { .. } = self {
                (start + by).round().clamp(0.0, (whole - len).max(0.0)) - start
            } else {
                let middle = start + len / 2.0;
                (middle + by).clamp(0.0_f64.min(middle), whole.max(middle)) - middle
            }
        };
        let (dx, dy) = (within(b.x, b.w, dx, w), within(b.y, b.h, dy, h));
        let mut item = self.clone();
        item.map(|p| Point::new(p.x + dx, p.y + dy));
        item
    }
}

impl Edits {
    /// The topmost item at `p`: its place in `items`. What is hidden lies under all others.
    pub fn item_at(&self, p: Point, reach: f64) -> Option<usize> {
        let find = |hides: bool| {
            self.items.iter().rposition(|i| matches!(i, Item::Hide { .. }) == hides && i.touches(p, reach))
        };
        find(false).or_else(|| find(true))
    }
}

pub(super) fn corners(r: Rect) -> [Point; 4] {
    let (a, d) = r.corners();
    [a, Point::new(d.x, a.y), Point::new(a.x, d.y), d]
}

/// How far `p` is from the line between `a` and `b`.
fn to_line(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length = dx * dx + dy * dy;
    let along = if length > 0.0 { ((p.x - a.x) * dx + (p.y - a.y) * dy) / length } else { 0.0 };
    let along = along.clamp(0.0, 1.0);
    (p.x - a.x - along * dx).hypot(p.y - a.y - along * dy)
}

/// The nearest whole pixel's corner in the picture.
pub fn inside(p: Point, (w, h): (u32, u32)) -> Point {
    Point::new(p.x.round().clamp(0.0, w.into()), p.y.round().clamp(0.0, h.into()))
}

/// `to`, moved so that a box from `from` is a square (an ellipse a circle), or a line is straight:
/// level, upright or halfway between.
pub fn even(from: Point, to: Point, line: bool, size: (u32, u32)) -> Point {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    if line {
        let step = std::f64::consts::FRAC_PI_4;
        let (sin, cos) = ((dy.atan2(dx) / step).round() * step).sin_cos();
        let length = dx * cos + dy * sin;
        return Point::new((from.x + length * cos).round(), (from.y + length * sin).round());
    }
    let room = |start: f64, by: f64, whole: u32| if by < 0.0 { start } else { f64::from(whole) - start };
    let side = dx.abs().max(dy.abs()).round().min(room(from.x, dx, size.0)).min(room(from.y, dy, size.1));
    Point::new(from.x + side.copysign(dx), from.y + side.copysign(dy))
}
