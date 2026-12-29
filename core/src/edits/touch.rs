//! Where the items are, for choosing, moving and sizing them by pointer or keys.

use super::{Cover, Edits, Item, Outline, Pen, Point, Rect, draw};

impl Item {
    /// The straight box around it. None: not Apertiph's to edit.
    pub fn bounds(&self) -> Option<Rect> {
        match self {
            Item::Text { .. } => draw::text_bounds(self),
            Item::Freehand { points, .. } => {
                let first_point = *points.first()?;
                let (mut top_left, mut bottom_right) = (first_point, first_point);
                for point in points {
                    top_left = Point::new(top_left.x.min(point.x), top_left.y.min(point.y));
                    bottom_right = Point::new(bottom_right.x.max(point.x), bottom_right.y.max(point.y));
                }
                Some(Rect::between(top_left, bottom_right))
            }
            _ => {
                let handles = self.handles();
                Some(Rect::between(*handles.first()?, *handles.last()?))
            }
        }
    }

    /// Whether `point` is on the item, or no further than `reach` from one of its lines.
    pub fn touches(&self, point: Point, reach: f64) -> bool {
        let line_reach = reach + self.pen().map_or(0.0, |pen| pen.width / 2.0);
        let is_near_segment = |start: Point, end: Point| distance_to_segment(point, start, end) <= line_reach;
        match self {
            Item::HiddenArea { area, .. } => area.contains(point),
            Item::Text { .. } => self.bounds().is_some_and(|bounds| bounds.contains(point)),
            Item::Freehand { points, .. } => match points[..] {
                [only_point] => is_near_segment(only_point, only_point),
                _ => points.windows(2).any(|neighbours| is_near_segment(neighbours[0], neighbours[1])),
            },
            Item::Arrow { from: start, to: end, .. }
            | Item::Shape { outline: Outline::Line(start, end), .. } => is_near_segment(*start, *end),
            Item::Shape { outline: Outline::Box(rect), .. } => {
                let [top_left, top_right, bottom_left, bottom_right] = corners(*rect);
                is_near_segment(top_left, top_right)
                    || is_near_segment(top_right, bottom_right)
                    || is_near_segment(bottom_right, bottom_left)
                    || is_near_segment(bottom_left, top_left)
            }
            Item::Shape { outline: Outline::Ellipse(rect), .. } => {
                let (rx, ry) = ((rect.w / 2.0).max(0.5), (rect.h / 2.0).max(0.5));
                let relative_distance = ((point.x - rect.x - rx) / rx).hypot((point.y - rect.y - ry) / ry);
                (relative_distance - 1.0).abs() * rx.min(ry) <= line_reach
            }
            Item::ForeignSvg(_) => false,
        }
    }

    /// What its lines are drawn with.
    pub fn pen(&self) -> Option<&Pen> {
        match self {
            Item::Freehand { pen, .. } | Item::Arrow { pen, .. } | Item::Shape { pen, .. } => Some(pen),
            _ => None,
        }
    }

    pub fn pen_mut(&mut self) -> Option<&mut Pen> {
        match self {
            Item::Freehand { pen, .. } | Item::Arrow { pen, .. } | Item::Shape { pen, .. } => Some(pen),
            _ => None,
        }
    }

    /// Changes every point of the item with `change_point`.
    pub fn change_points(&mut self, change_point: impl Fn(Point) -> Point) {
        match self {
            Item::HiddenArea { area: rect, .. }
            | Item::Shape { outline: Outline::Box(rect) | Outline::Ellipse(rect), .. } => {
                let (top_left, bottom_right) = rect.opposite_corners();
                *rect = Rect::between(change_point(top_left), change_point(bottom_right));
            }
            Item::Text { baseline_start, .. } => *baseline_start = change_point(*baseline_start),
            Item::Freehand { points, .. } => {
                points.iter_mut().for_each(|point| *point = change_point(*point))
            }
            Item::Arrow { from: start, to: end, .. }
            | Item::Shape { outline: Outline::Line(start, end), .. } => {
                (*start, *end) = (change_point(*start), change_point(*end));
            }
            Item::ForeignSvg(_) => {}
        }
    }

    /// The points it is sized by: a box's corners (left to right, the upper ones first) or a line's
    /// ends. None for text and freehand lines.
    pub fn handles(&self) -> Vec<Point> {
        match self {
            Item::HiddenArea { area: rect, .. }
            | Item::Shape { outline: Outline::Box(rect) | Outline::Ellipse(rect), .. } => {
                corners(*rect).to_vec()
            }
            Item::Arrow { from: start, to: end, .. }
            | Item::Shape { outline: Outline::Line(start, end), .. } => {
                vec![*start, *end]
            }
            _ => vec![],
        }
    }

    /// Whether it goes from one point to another, not around a box.
    pub fn is_line(&self) -> bool {
        matches!(self, Item::Arrow { .. } | Item::Shape { outline: Outline::Line(..), .. })
    }

    /// The item, but between these two points: the ends of a line, or opposite corners of a box.
    pub fn stretched_between(&self, start: Point, end: Point) -> Item {
        let mut item = self.clone();
        match &mut item {
            Item::HiddenArea { area, cover } => {
                *area = Rect::between(start, end);
                if let Cover::Blur(_) = cover {
                    *cover = Cover::blur_for(*area);
                }
            }
            Item::Arrow { from, to, .. } => (*from, *to) = (start, end),
            Item::Shape { outline, .. } => match outline {
                Outline::Box(rect) | Outline::Ellipse(rect) => *rect = Rect::between(start, end),
                Outline::Line(from, to) => (*from, *to) = (start, end),
            },
            Item::Text { .. } | Item::Freehand { .. } | Item::ForeignSvg(_) => {}
        }
        item
    }

    /// The item with one handle moved to `to`; the opposite handle stays. `is_constrained`: see
    /// `constrained_end`.
    pub fn with_handle_at(
        &self,
        handle_index: usize,
        to: Point,
        is_constrained: bool,
        picture_size: (u32, u32),
    ) -> Item {
        let handles = self.handles();
        let Some(&fixed_handle) = handles.len().checked_sub(handle_index + 1).and_then(|i| handles.get(i))
        else {
            return self.clone();
        };
        let to = if is_constrained {
            self::constrained_end(fixed_handle, to, self.is_line(), picture_size)
        } else {
            nearest_whole_point(to, picture_size)
        };
        // A line keeps its direction.
        if handle_index == 0 {
            self.stretched_between(to, fixed_handle)
        } else {
            self.stretched_between(fixed_handle, to)
        }
    }

    /// The item moved, but not out of the picture. A hidden area moves by whole pixels, and all of
    /// it stays in the picture. Of any other item, only the middle has to stay.
    pub fn moved_by(&self, dx: f64, dy: f64, (w, h): (u32, u32)) -> Item {
        let Some(bounds) = self.bounds() else { return self.clone() };
        let (w, h) = (f64::from(w), f64::from(h));
        let allowed_move = |start: f64, length: f64, distance: f64, picture_length: f64| {
            if let Item::HiddenArea { .. } = self {
                (start + distance).round().clamp(0.0, (picture_length - length).max(0.0)) - start
            } else {
                let middle = start + length / 2.0;
                (middle + distance).clamp(0.0_f64.min(middle), picture_length.max(middle)) - middle
            }
        };
        let (dx, dy) = (allowed_move(bounds.x, bounds.w, dx, w), allowed_move(bounds.y, bounds.h, dy, h));
        let mut item = self.clone();
        item.change_points(|point| Point::new(point.x + dx, point.y + dy));
        item
    }
}

impl Edits {
    /// The index in `items` of the topmost item at `point`. Hidden areas lie under all others.
    pub fn item_index_at(&self, point: Point, reach: f64) -> Option<usize> {
        let topmost = |is_hidden_area: bool| {
            self.items.iter().rposition(|item| {
                matches!(item, Item::HiddenArea { .. }) == is_hidden_area && item.touches(point, reach)
            })
        };
        topmost(false).or_else(|| topmost(true))
    }
}

pub(super) fn corners(rect: Rect) -> [Point; 4] {
    let (top_left, bottom_right) = rect.opposite_corners();
    [top_left, Point::new(bottom_right.x, top_left.y), Point::new(top_left.x, bottom_right.y), bottom_right]
}

/// How far `point` is from the line between `start` and `end`.
fn distance_to_segment(point: Point, start: Point, end: Point) -> f64 {
    let (dx, dy) = (end.x - start.x, end.y - start.y);
    let length_squared = dx * dx + dy * dy;
    let fraction = if length_squared > 0.0 {
        ((point.x - start.x) * dx + (point.y - start.y) * dy) / length_squared
    } else {
        0.0
    };
    let fraction = fraction.clamp(0.0, 1.0);
    (point.x - start.x - fraction * dx).hypot(point.y - start.y - fraction * dy)
}

/// The nearest point in the picture that lies between whole pixels: where four of them meet.
pub fn nearest_whole_point(point: Point, (w, h): (u32, u32)) -> Point {
    Point::new(point.x.round().clamp(0.0, w.into()), point.y.round().clamp(0.0, h.into()))
}

/// `to`, moved so that a box from `from` becomes a square, an ellipse a circle, and a line level,
/// upright or diagonal.
pub fn constrained_end(from: Point, to: Point, is_line: bool, picture_size: (u32, u32)) -> Point {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    if is_line {
        let angle_step = std::f64::consts::FRAC_PI_4;
        let (sin, cos) = ((dy.atan2(dx) / angle_step).round() * angle_step).sin_cos();
        let length = dx * cos + dy * sin;
        return Point::new((from.x + length * cos).round(), (from.y + length * sin).round());
    }
    let room = |start: f64, distance: f64, picture_length: u32| {
        if distance < 0.0 { start } else { f64::from(picture_length) - start }
    };
    let side = dx.abs().max(dy.abs()).round().min(room(from.x, dx, picture_size.0)).min(room(
        from.y,
        dy,
        picture_size.1,
    ));
    Point::new(from.x + side.copysign(dx), from.y + side.copysign(dy))
}
