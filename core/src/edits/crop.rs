//! The crop: which part of the picture shows. In whole pixels, free or in a fixed shape.

use super::touch::{corners, inside};
use super::{Area, Edits, Point, Rect};

/// The shape a crop keeps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CropShape {
    Free,
    /// The whole picture's.
    Original,
    /// So wide to so high, or the other way for one that is higher than wide.
    Sides(u32, u32),
}

impl CropShape {
    /// Its width by its height; None: any.
    fn ratio(self, is_upright: bool, picture: (u32, u32)) -> Option<f64> {
        let (w, h) = match self {
            CropShape::Free => return None,
            CropShape::Original => picture,
            CropShape::Sides(w, h) if is_upright => (h, w),
            CropShape::Sides(w, h) => (w, h),
        };
        Some(f64::from(w) / f64::from(h))
    }
}

impl Edits {
    /// Shows only this part, as far as it is in the picture; all of the picture is no crop.
    pub fn set_crop(&mut self, area: Area) {
        self.crop = None;
        let area = area.within(self.size);
        self.crop = (area != self.shown()).then_some(area);
    }
}

impl Rect {
    /// For one outside the picture: what is nearest to it there. (No crop at all would show what was
    /// cropped away.)
    pub(super) fn nearest_pixels(self, (w, h): (u32, u32)) -> Area {
        let nearest = |start: f64, length: f64, end: u32| {
            let first = start.clamp(0.0, f64::from(end - 1)) as u32;
            (first, ((start + length).clamp(0.0, f64::from(end)) as u32).max(first + 1) - first)
        };
        let ((x, w), (y, h)) = (nearest(self.x, self.w, w), nearest(self.y, self.h, h));
        Area { x, y, w, h }
    }
}

impl Area {
    /// What of it is in a picture of this size: at least the pixel nearest to it.
    pub fn within(self, (w, h): (u32, u32)) -> Area {
        let (x, y) = (self.x.min(w.saturating_sub(1)), self.y.min(h.saturating_sub(1)));
        Area { x, y, w: self.w.clamp(1, (w - x).max(1)), h: self.h.clamp(1, (h - y).max(1)) }
    }

    fn is_upright(self) -> bool {
        self.h > self.w
    }

    /// Its corners, left to right, the upper ones first.
    pub fn corners(self) -> [Point; 4] {
        corners(Rect::from(self))
    }

    /// The largest part of it in this shape, in its middle.
    pub fn cut_to(self, shape: CropShape, picture: (u32, u32)) -> Area {
        let Some(ratio) = shape.ratio(self.is_upright(), picture) else { return self };
        let (w, h) = (f64::from(self.w), f64::from(self.h));
        let w = whole(w.min(h * ratio), self.w);
        let h = whole(f64::from(w) / ratio, self.h);
        Area { x: self.x + (self.w - w) / 2, y: self.y + (self.h - h) / 2, w, h }
    }

    /// Half as wide and high, in its middle.
    pub fn middle(self) -> Area {
        let (w, h) = (self.w.div_ceil(2), self.h.div_ceil(2));
        Area { x: self.x + (self.w - w) / 2, y: self.y + (self.h - h) / 2, w, h }
    }

    /// Moved, but not out of the picture.
    pub fn moved_by(self, dx: f64, dy: f64, (w, h): (u32, u32)) -> Area {
        let shown = self.within((w, h));
        let start = |start: u32, by: f64, room: u32| (f64::from(start) + by).round().clamp(0.0, room.into());
        Area { x: start(shown.x, dx, w - shown.w) as u32, y: start(shown.y, dy, h - shown.h) as u32, ..shown }
    }

    /// Wider or higher by so much (or less), its upper left corner where it is.
    pub fn grown_by(self, dx: f64, dy: f64, shape: CropShape, picture: (u32, u32)) -> Area {
        let [first, .., last] = self.corners();
        let (right, bottom) = ((last.x + dx).max(first.x + 1.0), (last.y + dy).max(first.y + 1.0));
        // In a shape, one side goes along with the other.
        let to = match shape {
            CropShape::Free => Point::new(right, bottom),
            _ if dx != 0.0 => Point::new(right, first.y),
            _ => Point::new(first.x, bottom),
        };
        self.with_corner(3, to, shape, picture)
    }

    /// With corner `nr` dragged to `to`; the one across from it stays.
    pub fn with_corner(self, nr: usize, to: Point, shape: CropShape, picture: (u32, u32)) -> Area {
        let fixed = self.corners()[3 - nr];
        between(fixed, to, shape.ratio(self.is_upright(), picture), picture)
    }

    /// Dragged out from one point to another; the way it goes says whether it lies or stands.
    pub fn dragged_out(from: Point, to: Point, shape: CropShape, picture: (u32, u32)) -> Area {
        let from = inside(from, picture);
        let is_upright = (to.y - from.y).abs() > (to.x - from.x).abs();
        between(from, to, shape.ratio(is_upright, picture), picture)
    }
}

/// At least one, at most `most`.
fn whole(length: f64, most: u32) -> u32 {
    (length.round() as u32).clamp(1, most)
}

/// From the corner `fixed` as far as `to`, within the picture.
fn between(fixed: Point, to: Point, ratio: Option<f64>, picture: (u32, u32)) -> Area {
    let to = inside(to, picture);
    // Which way it goes, how far, and how far it can. From the picture's far edge only back.
    let along = |fixed: f64, to: f64, end: u32| {
        let is_back = to < fixed || fixed >= f64::from(end);
        (is_back, (to - fixed).abs(), if is_back { fixed } else { f64::from(end) - fixed })
    };
    let (is_left, w, room_w) = along(fixed.x, to.x, picture.0);
    let (is_up, h, room_h) = along(fixed.y, to.y, picture.1);
    let (w, h) = match ratio {
        None => (whole(w, room_w as u32), whole(h, room_h as u32)),
        Some(ratio) => {
            let w = whole(w.max(h * ratio).min(room_w).min(room_h * ratio), room_w as u32);
            (w, whole(f64::from(w) / ratio, room_h as u32))
        }
    };
    let (x, y) = (fixed.x as u32, fixed.y as u32);
    Area { x: if is_left { x - w } else { x }, y: if is_up { y - h } else { y }, w, h }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PICTURE: (u32, u32) = (1200, 800);
    const WHOLE: Area = Area { x: 0, y: 0, w: 1200, h: 800 };
    const SHAPES: [CropShape; 4] =
        [CropShape::Free, CropShape::Original, CropShape::Sides(1, 1), CropShape::Sides(16, 9)];

    fn area(x: u32, y: u32, w: u32, h: u32) -> Area {
        Area { x, y, w, h }
    }

    /// Whatever a crop is set to, there is a part of the picture that shows, and nothing outside it.
    #[test]
    fn always_within_the_picture() {
        let mut edits = Edits::new((100, 80));
        edits.set_crop(area(300, 213, 290, 163));
        assert_eq!(edits.crop, Some(area(99, 79, 1, 1)));
        edits.set_crop(area(60, 10, 290, 20));
        assert_eq!(edits.crop, Some(area(60, 10, 40, 20)));
        // Also one that was put there by hand: drawn, and moved, without a fault.
        edits.crop = Some(area(300, 10, 290, 163));
        let drawn = edits.draw(image::RgbaImage::new(100, 80)).unwrap();
        assert_eq!(drawn.dimensions(), (1, 70));
        assert_eq!(area(300, 10, 290, 163).moved_by(-9.0, 5.0, (100, 80)), area(90, 10, 1, 70));
    }

    #[test]
    fn cut_to_a_shape_in_the_middle() {
        let cut = |a: Area, shape| a.cut_to(shape, PICTURE);
        assert_eq!(cut(WHOLE, CropShape::Sides(1, 1)), area(200, 0, 800, 800));
        assert_eq!(cut(WHOLE, CropShape::Sides(16, 9)), area(0, 62, 1200, 675));
        assert_eq!(cut(WHOLE, CropShape::Original), WHOLE);
        // One that stands keeps standing, but not as the original, which lies.
        assert_eq!(cut(area(10, 10, 300, 400), CropShape::Sides(3, 2)), area(26, 10, 267, 400));
        assert_eq!(cut(area(10, 10, 300, 400), CropShape::Original), area(10, 110, 300, 200));
        assert_eq!(cut(area(5, 5, 7, 9), CropShape::Free), area(5, 5, 7, 9));
    }

    #[test]
    fn a_corner_is_dragged_and_the_one_across_stays() {
        let a = area(100, 100, 400, 300);
        let to = |nr, x, y, shape| a.with_corner(nr, Point::new(x, y), shape, PICTURE);
        assert_eq!(to(3, 600.4, 700.0, CropShape::Free), area(100, 100, 500, 600));
        assert_eq!(to(0, 50.0, 60.0, CropShape::Free), area(50, 60, 450, 340));
        // Past the one across, and out of the picture.
        assert_eq!(to(0, 700.0, 500.0, CropShape::Free), area(500, 400, 200, 100));
        assert_eq!(to(1, 9000.0, -50.0, CropShape::Free), area(100, 0, 1100, 400));
        // In a shape, by the side that goes farthest; no farther than the picture.
        assert_eq!(to(3, 500.0, 700.0, CropShape::Sides(4, 3)), area(100, 100, 800, 600));
        assert_eq!(to(3, 1200.0, 800.0, CropShape::Sides(1, 1)), area(100, 100, 700, 700));
    }

    #[test]
    fn grown_by_the_keys() {
        let a = area(100, 100, 400, 300);
        let grown = |dx, dy, shape| a.grown_by(dx, dy, shape, PICTURE);
        assert_eq!(grown(12.0, 0.0, CropShape::Free), area(100, 100, 412, 300));
        assert_eq!(grown(0.0, -900.0, CropShape::Free), area(100, 100, 400, 1));
        assert_eq!(grown(-40.0, 0.0, CropShape::Sides(4, 3)), area(100, 100, 360, 270));
        assert_eq!(grown(0.0, 30.0, CropShape::Sides(4, 3)), area(100, 100, 440, 330));
        assert_eq!(grown(0.0, 900.0, CropShape::Sides(4, 3)), area(100, 100, 933, 700));
    }

    #[test]
    fn dragged_out_lying_or_standing() {
        let out = |x, y| {
            Area::dragged_out(Point::new(600.0, 400.0), Point::new(x, y), CropShape::Sides(3, 2), PICTURE)
        };
        assert_eq!(out(900.0, 450.0), area(600, 400, 300, 200));
        assert_eq!(out(550.0, 100.0), area(400, 100, 200, 300));
    }

    /// Whatever is dragged where: never empty, never out of the picture, and in its shape.
    #[test]
    fn always_a_part_of_the_picture() {
        let small = (7, 5);
        let points = || (-3..11).flat_map(|x| (-3..9).map(move |y| Point::new(x.into(), y.into())));
        let mut count = 0;
        for shape in SHAPES {
            for (from, to) in points().flat_map(|a| points().map(move |b| (a, b))) {
                let out = Area::dragged_out(from, to, shape, small);
                for a in
                    [out, out.with_corner(count % 4, from, shape, small), out.moved_by(to.x, from.y, small)]
                {
                    assert!(a.w > 0 && a.h > 0 && a.x + a.w <= 7 && a.y + a.h <= 5, "{shape:?} {a:?}");
                    assert!(shape != CropShape::Sides(1, 1) || a.w == a.h, "{a:?}");
                }
                count += 1;
            }
        }
    }

    #[test]
    fn all_of_the_picture_is_no_crop() {
        let mut edits = Edits::new(PICTURE);
        edits.set_crop(area(1, 0, 1199, 800));
        assert_eq!(edits.crop, Some(area(1, 0, 1199, 800)));
        edits.set_crop(WHOLE);
        assert_eq!(edits.crop, None);
    }
}
