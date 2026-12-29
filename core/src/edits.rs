//! Quick edits: what is written, hidden or drawn on a picture, and its crop. They lie over the
//! picture and never change its file; the library keeps them, one SVG drawing a picture.
//!
//! - here: the items, turning them with their picture, and the steps back and forward
//! - [`crop`]: which part shows
//! - [`svg`]: reading and writing the drawing
//! - [`draw`]: the picture with its edits, as pixels
//! - [`finished`] and [`save`]: a copy with the edits, and nothing of what they take away
//! - [`sidecar`]: the drawing in a file next to the picture
//! - [`touch`]: where the items are, for choosing, moving and sizing them
//!
//! Positions are in pixels from the top left corner of the picture as Apertiph shows it: after the
//! turn that the camera asked for. No GTK widgets here.

mod crop;
mod draw;
mod finished;
mod save;
mod sidecar;
mod svg;
#[cfg(test)]
mod tests;
mod touch;

pub use crop::CropShape;
pub use finished::{copy_extension, finished_image};
pub use save::{can_save_as, save_copy, save_new_copy, save_new_smaller_copy};
pub use sidecar::{is_from_apertiph, relink_sidecar, sidecar_path, update_sidecar};
pub use touch::{constrained_end, nearest_whole_point};

use crate::library::SavedEdits;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", t!("edits.unreadable", error = .0))]
    Unreadable(String),
    /// Something that hides a part of the picture isn't as Apertiph writes it. Showing the picture
    /// without it could show what was hidden, so nothing is shown.
    #[error("{}", t!("edits.hidden_changed"))]
    HiddenAreaChanged,
    /// The picture isn't the size it was when edited: what was hidden may be somewhere else now.
    #[error("{}", t!("edits.other_size"))]
    WrongSize,
    #[error("{}", t!("edits.not_drawn", error = .0))]
    DrawingFailed(String),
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
    pub fn between(corner: Point, opposite_corner: Point) -> Rect {
        Rect {
            x: corner.x.min(opposite_corner.x),
            y: corner.y.min(opposite_corner.y),
            w: (corner.x - opposite_corner.x).abs(),
            h: (corner.y - opposite_corner.y).abs(),
        }
    }

    pub fn contains(self, point: Point) -> bool {
        (self.x..=self.x + self.w).contains(&point.x) && (self.y..=self.y + self.h).contains(&point.y)
    }

    fn opposite_corners(self) -> (Point, Point) {
        (Point::new(self.x, self.y), Point::new(self.x + self.w, self.y + self.h))
    }

    /// The whole pixels that it touches in a picture of this size. None: it touches none.
    pub fn to_pixel_rect(self, (w, h): (u32, u32)) -> Option<PixelRect> {
        let (top_left, bottom_right) = self.opposite_corners();
        let (left, top) = (top_left.x.floor().max(0.0) as u32, top_left.y.floor().max(0.0) as u32);
        let (right, bottom) =
            ((bottom_right.x.ceil().max(0.0) as u32).min(w), (bottom_right.y.ceil().max(0.0) as u32).min(h));
        (left < right && top < bottom).then(|| PixelRect {
            x: left,
            y: top,
            w: right - left,
            h: bottom - top,
        })
    }
}

/// A part of a picture, in whole pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl From<PixelRect> for Rect {
    fn from(pixel_rect: PixelRect) -> Rect {
        Rect {
            x: pixel_rect.x.into(),
            y: pixel_rect.y.into(),
            w: pixel_rect.w.into(),
            h: pixel_rect.h.into(),
        }
    }
}

/// Red, green, blue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colour(pub [u8; 3]);

impl Colour {
    /// The colours that the user can choose from. They differ in brightness, not only in hue.
    pub const AMBER: Colour = Colour([0xff, 0xb0, 0x00]);
    pub const BLUE: Colour = Colour([0x1f, 0x5f, 0xd0]);
    pub const WHITE: Colour = Colour([0xff; 3]);
    pub const BLACK: Colour = Colour([0; 3]);

    /// Black or white, whichever stands out against this colour. Text gets an outline in it.
    pub fn contrasting(self) -> Colour {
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

/// A weaker blur (its standard deviation, in pixels) doesn't hide anything.
const MIN_BLUR_PX: f64 = 8.0;

impl Cover {
    /// A blur strong enough that text filling `area` can't be read.
    pub fn blur_for(area: Rect) -> Cover {
        Cover::Blur((area.w.min(area.h) / 4.0).max(MIN_BLUR_PX))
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
    HiddenArea {
        area: Rect,
        cover: Cover,
    },
    Text {
        /// Where its first line starts, on the baseline (the line that the letters stand on).
        baseline_start: Point,
        text: String,
        font_size: f64,
        colour: Colour,
        /// Quarter turns clockwise around `baseline_start`: the picture was turned after the text was
        /// written.
        quarter_turns: u32,
    },
    Freehand {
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
    ForeignSvg(String),
}

/// All edits of one picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Edits {
    /// The size of the picture that they were made on.
    pub picture_size: (u32, u32),
    /// The part to show; None: all of it.
    pub crop: Option<PixelRect>,
    /// From the lowest to the topmost. Hidden areas lie under all other items, wherever they are in
    /// the list.
    pub items: Vec<Item>,
    /// Attributes of the drawing's `<svg>` element that Apertiph doesn't write: another program's
    /// namespaces, which its items need.
    foreign_attributes: Vec<(String, String)>,
}

impl Edits {
    pub fn new(picture_size: (u32, u32)) -> Edits {
        Edits { picture_size, crop: None, items: vec![], foreign_attributes: vec![] }
    }

    /// Whether they change nothing in the picture.
    pub fn is_empty(&self) -> bool {
        self.crop.is_none() && self.items.is_empty()
    }

    /// Reads the edits that the library has, for a picture of this size.
    pub fn from_saved(saved_edits: &SavedEdits, picture_size: (u32, u32)) -> Result<Edits, Error> {
        let edits = Edits::from_svg(&saved_edits.svg)?;
        if edits.picture_size == picture_size { Ok(edits) } else { Err(Error::WrongSize) }
    }

    /// The part of the picture that shows.
    pub fn visible_area(&self) -> PixelRect {
        let (w, h) = self.picture_size;
        self.crop.map_or(PixelRect { x: 0, y: 0, w, h }, |crop| crop.clamped_to(self.picture_size))
    }

    /// Turns the edits as their picture was turned: clockwise. `trimmed`: how many pixels the
    /// turned picture lost at its left and top edge (`turn::TurnMethod::Trimmed`), else (0, 0).
    pub fn turn(&mut self, quarter_turns: u32, trimmed: (u32, u32)) {
        let (w, h) = self.picture_size;
        let (new_w, new_h) = if quarter_turns % 2 == 1 { (h, w) } else { (w, h) };
        let turn_matrix = TurnMatrix::new(quarter_turns, self.picture_size, trimmed);
        self.picture_size = (new_w.saturating_sub(trimmed.0), new_h.saturating_sub(trimmed.1));
        for item in &mut self.items {
            match item {
                Item::ForeignSvg(foreign_svg) => *foreign_svg = turn_matrix.turn_svg(foreign_svg),
                Item::Text { quarter_turns: text_quarter_turns, .. } => {
                    *text_quarter_turns = (*text_quarter_turns + quarter_turns) % 4
                }
                _ => {}
            }
            item.change_points(|point| turn_matrix.turn_point(point));
        }
        if let Some(crop) = self.crop {
            let turned_crop = turn_matrix.turn_rect(crop.into());
            self.set_crop(
                turned_crop
                    .to_pixel_rect(self.picture_size)
                    .unwrap_or_else(|| turned_crop.nearest_pixel_rect(self.picture_size)),
            );
        }
    }
}

/// Gives each point of the picture its place after a turn.
struct TurnMatrix(cairo::Matrix);

impl TurnMatrix {
    fn new(quarter_turns: u32, (w, h): (u32, u32), (trimmed_left, trimmed_top): (u32, u32)) -> TurnMatrix {
        let (w, h) = (f64::from(w), f64::from(h));
        let [a, b, c, d, e, f] = match quarter_turns % 4 {
            1 => [0.0, 1.0, -1.0, 0.0, h, 0.0],
            2 => [-1.0, 0.0, 0.0, -1.0, w, h],
            3 => [0.0, -1.0, 1.0, 0.0, 0.0, w],
            _ => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        };
        TurnMatrix(cairo::Matrix::new(a, b, c, d, e - f64::from(trimmed_left), f - f64::from(trimmed_top)))
    }

    fn turn_point(&self, point: Point) -> Point {
        let (x, y) = self.0.transform_point(point.x, point.y);
        Point { x, y }
    }

    fn turn_rect(&self, rect: Rect) -> Rect {
        let (top_left, bottom_right) = rect.opposite_corners();
        Rect::between(self.turn_point(top_left), self.turn_point(bottom_right))
    }

    /// Another program's SVG, turned.
    fn turn_svg(&self, svg: &str) -> String {
        let matrix = &self.0;
        let (a, b, c, d, e, f) =
            (matrix.xx(), matrix.yx(), matrix.xy(), matrix.yy(), matrix.x0(), matrix.y0());
        format!(r#"<g transform="matrix({a} {b} {c} {d} {e} {f})">{svg}</g>"#)
    }
}

/// The edits while they are being made, with the steps back and forward.
pub struct History {
    past: Vec<Edits>,
    current: Edits,
    future: Vec<Edits>,
}

impl History {
    pub fn new(current: Edits) -> History {
        History { past: vec![], current, future: vec![] }
    }

    pub fn current(&self) -> &Edits {
        &self.current
    }

    /// Adds a step: `edits` are the current ones from now on. The same edits again make no step.
    pub fn add_step(&mut self, edits: Edits) {
        if edits != self.current {
            self.past.push(std::mem::replace(&mut self.current, edits));
            self.future.clear();
        }
    }

    /// Replaces the current edits without a new step. (A key that is held down makes one step.)
    pub fn replace_current(&mut self, edits: Edits) {
        self.current = edits;
        self.future.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    /// Goes one step back. False: there was none.
    pub fn undo(&mut self) -> bool {
        Self::move_step(&mut self.past, &mut self.current, &mut self.future)
    }

    pub fn redo(&mut self) -> bool {
        Self::move_step(&mut self.future, &mut self.current, &mut self.past)
    }

    fn move_step(from_steps: &mut Vec<Edits>, current: &mut Edits, to_steps: &mut Vec<Edits>) -> bool {
        let Some(edits) = from_steps.pop() else { return false };
        to_steps.push(std::mem::replace(current, edits));
        true
    }
}
