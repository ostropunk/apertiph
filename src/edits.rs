//! Quick edits: what is written, hidden or drawn on a picture, and its crop. They lie over the
//! picture and never change its file; the library keeps them, one SVG drawing a picture.
//!
//! - here: the items, turning them with their picture, and the steps back and forward
//! - [`svg`]: reading and writing the drawing
//! - [`draw`]: the picture with its edits, as pixels
//!
//! Positions are pixels of the picture the way Snaps shows it (its camera's turn applied), from
//! its top left corner. No GTK widgets here.

mod draw;
mod save;
mod svg;
#[cfg(test)]
mod tests;

pub use save::save;

use gtk::cairo;

use crate::library::SavedEdits;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", t!("edits.unreadable", error = .0))]
    Unreadable(String),
    /// Something that hides a part of the picture isn't as Snaps writes it. Showing the picture
    /// without it could show what was hidden, so nothing is shown.
    #[error("{}", t!("edits.hidden_changed"))]
    HiddenChanged,
    /// The picture isn't the size it was when edited: what was hidden may be somewhere else now.
    #[error("{}", t!("edits.other_size"))]
    OtherSize,
    #[error("{}", t!("edits.not_drawn", error = .0))]
    NotDrawn(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn new(x: f64, y: f64) -> Point {
        Point { x, y }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    /// The rectangle with these two opposite corners, whichever they are.
    pub fn between(a: Point, b: Point) -> Rect {
        Rect { x: a.x.min(b.x), y: a.y.min(b.y), w: (a.x - b.x).abs(), h: (a.y - b.y).abs() }
    }

    pub fn contains(self, p: Point) -> bool {
        (self.x..=self.x + self.w).contains(&p.x) && (self.y..=self.y + self.h).contains(&p.y)
    }

    fn corners(self) -> (Point, Point) {
        (Point::new(self.x, self.y), Point::new(self.x + self.w, self.y + self.h))
    }

    /// The whole pixels it touches, within a picture of this size; None if there are none.
    pub fn pixels(self, (w, h): (u32, u32)) -> Option<Area> {
        let (a, b) = self.corners();
        let (left, top) = (a.x.floor().max(0.0) as u32, a.y.floor().max(0.0) as u32);
        let (right, bottom) = ((b.x.ceil().max(0.0) as u32).min(w), (b.y.ceil().max(0.0) as u32).min(h));
        (left < right && top < bottom).then(|| Area { x: left, y: top, w: right - left, h: bottom - top })
    }
}

/// A part of a picture, in whole pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl From<Area> for Rect {
    fn from(a: Area) -> Rect {
        Rect { x: a.x.into(), y: a.y.into(), w: a.w.into(), h: a.h.into() }
    }
}

/// Red, green, blue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colour(pub [u8; 3]);

impl Colour {
    /// The colours to choose from, told apart by how bright they are, not only by hue.
    #[allow(dead_code, reason = "for the tools to come: text, arrows, shapes")]
    pub const AMBER: Colour = Colour([0xff, 0xb0, 0x00]);
    #[allow(dead_code, reason = "as above")]
    pub const BLUE: Colour = Colour([0x1f, 0x5f, 0xd0]);
    pub const WHITE: Colour = Colour([0xff; 3]);
    pub const BLACK: Colour = Colour([0; 3]);

    /// Black or white, whichever stands out against it: the outline around text.
    fn outline(self) -> Colour {
        let [r, g, b] = self.0.map(u32::from);
        if 299 * r + 587 * g + 114 * b > 127_500 { Colour::BLACK } else { Colour::WHITE }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cover {
    /// Blurred, by this many pixels (the standard deviation).
    Blur(f64),
    Solid(Colour),
}

impl Cover {
    /// A blur strong enough that text filling `area` can't be read.
    pub fn blur_for(area: Rect) -> Cover {
        Cover::Blur((area.w.min(area.h) / 4.0).max(8.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outline {
    Box(Rect),
    Ellipse(Rect),
    Line(Point, Point),
}

/// How a line is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pen {
    pub colour: Colour,
    pub width: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Hide {
        area: Rect,
        cover: Cover,
    },
    Text {
        /// Where its first line starts, on the line the letters stand on.
        at: Point,
        text: String,
        size: f64,
        colour: Colour,
        /// Quarter turns clockwise around `at` (the picture was turned after it was written).
        turns: u32,
    },
    Draw {
        points: Vec<Point>,
        pen: Pen,
    },
    Arrow {
        from: Point,
        to: Point,
        pen: Pen,
    },
    Shape {
        outline: Outline,
        pen: Pen,
    },
    /// SVG from another program: shown and kept as it is.
    Other(String),
}

/// All edits of one picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Edits {
    /// The size of the picture they are for.
    pub size: (u32, u32),
    /// The part to show; None: all of it.
    pub crop: Option<Area>,
    /// From the lowest to the topmost. What is hidden lies under all the others, wherever it is
    /// in the list.
    pub items: Vec<Item>,
    /// The drawing's own attributes that aren't Snaps' (another program's namespaces, which its
    /// items need).
    extra: Vec<(String, String)>,
}

impl Edits {
    pub fn new(size: (u32, u32)) -> Edits {
        Edits { size, crop: None, items: vec![], extra: vec![] }
    }

    /// Whether they change nothing in the picture.
    pub fn is_empty(&self) -> bool {
        self.crop.is_none() && self.items.is_empty()
    }

    /// Kept edits, for a picture of this size.
    pub fn read(saved: &SavedEdits, size: (u32, u32)) -> Result<Edits, Error> {
        let edits = Edits::from_svg(&saved.svg)?;
        if edits.size == size { Ok(edits) } else { Err(Error::OtherSize) }
    }

    /// The topmost cover at `p`: its place in `items`.
    pub fn cover_at(&self, p: Point) -> Option<usize> {
        self.items.iter().rposition(|i| matches!(i, Item::Hide { area, .. } if area.contains(p)))
    }

    /// The part of the picture that shows.
    pub fn shown(&self) -> Area {
        self.crop.unwrap_or(Area { x: 0, y: 0, w: self.size.0, h: self.size.1 })
    }

    /// The picture was turned by `quarters` quarter turns clockwise: the edits turn with it.
    /// `lost`: the strip gone at its left and top (`turn::How::Trimmed`), else (0, 0).
    pub fn turn(&mut self, quarters: u32, lost: (u32, u32)) {
        let (w, h) = self.size;
        let (new_w, new_h) = if quarters % 2 == 1 { (h, w) } else { (w, h) };
        let map = Turn::new(quarters, self.size, lost);
        self.size = (new_w.saturating_sub(lost.0), new_h.saturating_sub(lost.1));
        for item in &mut self.items {
            match item {
                Item::Hide { area, .. } => *area = map.rect(*area),
                Item::Text { at, turns, .. } => {
                    *at = map.point(*at);
                    *turns = (*turns + quarters) % 4;
                }
                Item::Draw { points, .. } => points.iter_mut().for_each(|p| *p = map.point(*p)),
                Item::Arrow { from, to, .. } => (*from, *to) = (map.point(*from), map.point(*to)),
                Item::Shape { outline, .. } => match outline {
                    Outline::Box(r) | Outline::Ellipse(r) => *r = map.rect(*r),
                    Outline::Line(a, b) => (*a, *b) = (map.point(*a), map.point(*b)),
                },
                Item::Other(raw) => *raw = map.wrap(raw),
            }
        }
        self.crop = self.crop.and_then(|c| map.rect(c.into()).pixels(self.size));
    }
}

/// Where a turn of the picture puts its points.
struct Turn(cairo::Matrix);

impl Turn {
    fn new(quarters: u32, (w, h): (u32, u32), (left, top): (u32, u32)) -> Turn {
        let (w, h) = (f64::from(w), f64::from(h));
        let [a, b, c, d, e, f] = match quarters % 4 {
            1 => [0.0, 1.0, -1.0, 0.0, h, 0.0],
            2 => [-1.0, 0.0, 0.0, -1.0, w, h],
            3 => [0.0, -1.0, 1.0, 0.0, 0.0, w],
            _ => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        };
        Turn(cairo::Matrix::new(a, b, c, d, e - f64::from(left), f - f64::from(top)))
    }

    fn point(&self, p: Point) -> Point {
        let (x, y) = self.0.transform_point(p.x, p.y);
        Point { x, y }
    }

    fn rect(&self, r: Rect) -> Rect {
        let (a, b) = r.corners();
        Rect::between(self.point(a), self.point(b))
    }

    /// Another program's SVG, turned.
    fn wrap(&self, raw: &str) -> String {
        let m = &self.0;
        let (a, b, c, d, e, f) = (m.xx(), m.yx(), m.xy(), m.yy(), m.x0(), m.y0());
        format!(r#"<g transform="matrix({a} {b} {c} {d} {e} {f})">{raw}</g>"#)
    }
}

/// The edits while they are being made, with the steps back and forward.
pub struct History {
    past: Vec<Edits>,
    now: Edits,
    future: Vec<Edits>,
}

impl History {
    pub fn new(now: Edits) -> History {
        History { past: vec![], now, future: vec![] }
    }

    pub fn now(&self) -> &Edits {
        &self.now
    }

    /// One step: `new` instead of what is there. The same again is no step.
    pub fn change(&mut self, new: Edits) {
        if new != self.now {
            self.past.push(std::mem::replace(&mut self.now, new));
            self.future.clear();
        }
    }

    /// Part of the step before (a key held down): `new` instead, without a step of its own.
    pub fn amend(&mut self, new: Edits) {
        self.now = new;
        self.future.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    /// Whether there was a step to take back.
    pub fn undo(&mut self) -> bool {
        Self::step(&mut self.past, &mut self.now, &mut self.future)
    }

    pub fn redo(&mut self) -> bool {
        Self::step(&mut self.future, &mut self.now, &mut self.past)
    }

    fn step(from: &mut Vec<Edits>, now: &mut Edits, to: &mut Vec<Edits>) -> bool {
        let Some(edits) = from.pop() else { return false };
        to.push(std::mem::replace(now, edits));
        true
    }
}
