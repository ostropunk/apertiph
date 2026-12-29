//! The crop: which part of the picture shows. In whole pixels, free or in a fixed shape.

use super::touch::{corners, nearest_whole_point};
use super::{Edits, PixelRect, Point, Rect};

/// The shape a crop keeps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CropShape {
    Free,
    /// The whole picture's.
    Original,
    /// Width to height. A crop that is higher than wide has them the other way round.
    Ratio(u32, u32),
}

impl CropShape {
    /// Its width by its height; None: any.
    fn ratio(self, is_upright: bool, picture_size: (u32, u32)) -> Option<f64> {
        let (w, h) = match self {
            CropShape::Free => return None,
            CropShape::Original => picture_size,
            CropShape::Ratio(w, h) if is_upright => (h, w),
            CropShape::Ratio(w, h) => (w, h),
        };
        Some(f64::from(w) / f64::from(h))
    }
}

impl Edits {
    /// Shows only this part, as far as it is in the picture. An area that is the whole picture
    /// removes the crop.
    pub fn set_crop(&mut self, area: PixelRect) {
        self.crop = None;
        let area = area.clamped_to(self.picture_size);
        self.crop = (area != self.visible_area()).then_some(area);
    }
}

impl Rect {
    /// For a rectangle outside the picture: the pixels in the picture that are nearest to it. (With
    /// no crop at all, what was cropped away would show.)
    pub(super) fn nearest_pixel_rect(self, (w, h): (u32, u32)) -> PixelRect {
        let nearest_span = |start: f64, length: f64, picture_end: u32| {
            let first_pixel = start.clamp(0.0, f64::from(picture_end - 1)) as u32;
            (
                first_pixel,
                ((start + length).clamp(0.0, f64::from(picture_end)) as u32).max(first_pixel + 1)
                    - first_pixel,
            )
        };
        let ((x, w), (y, h)) = (nearest_span(self.x, self.w, w), nearest_span(self.y, self.h, h));
        PixelRect { x, y, w, h }
    }
}

impl PixelRect {
    /// The part of it that is in a picture of this size: at least the pixel nearest to it.
    pub fn clamped_to(self, (w, h): (u32, u32)) -> PixelRect {
        let (x, y) = (self.x.min(w.saturating_sub(1)), self.y.min(h.saturating_sub(1)));
        PixelRect { x, y, w: self.w.clamp(1, (w - x).max(1)), h: self.h.clamp(1, (h - y).max(1)) }
    }

    fn is_upright(self) -> bool {
        self.h > self.w
    }

    /// Its corners, left to right, the upper ones first.
    pub fn corners(self) -> [Point; 4] {
        corners(Rect::from(self))
    }

    /// The largest area of this shape in its middle.
    pub fn cut_to_shape(self, shape: CropShape, picture_size: (u32, u32)) -> PixelRect {
        let Some(ratio) = shape.ratio(self.is_upright(), picture_size) else { return self };
        let (w, h) = (f64::from(self.w), f64::from(self.h));
        let w = whole_length(w.min(h * ratio), self.w);
        let h = whole_length(f64::from(w) / ratio, self.h);
        PixelRect { x: self.x + (self.w - w) / 2, y: self.y + (self.h - h) / 2, w, h }
    }

    /// The area half as wide and half as high in its middle.
    pub fn middle_half(self) -> PixelRect {
        let (w, h) = (self.w.div_ceil(2), self.h.div_ceil(2));
        PixelRect { x: self.x + (self.w - w) / 2, y: self.y + (self.h - h) / 2, w, h }
    }

    /// Moved, but not out of the picture.
    pub fn moved_by(self, dx: f64, dy: f64, (w, h): (u32, u32)) -> PixelRect {
        let clamped = self.clamped_to((w, h));
        let moved_start = |start: u32, distance: f64, max_start: u32| {
            (f64::from(start) + distance).round().clamp(0.0, max_start.into())
        };
        PixelRect {
            x: moved_start(clamped.x, dx, w - clamped.w) as u32,
            y: moved_start(clamped.y, dy, h - clamped.h) as u32,
            ..clamped
        }
    }

    /// Wider by `dx` and higher by `dy` (smaller if they are below 0). Its upper left corner stays.
    pub fn grown_by(self, dx: f64, dy: f64, shape: CropShape, picture_size: (u32, u32)) -> PixelRect {
        let [top_left, .., bottom_right] = self.corners();
        let (right, bottom) =
            ((bottom_right.x + dx).max(top_left.x + 1.0), (bottom_right.y + dy).max(top_left.y + 1.0));
        // In a fixed shape, the other side follows the one that changed.
        let corner_target = match shape {
            CropShape::Free => Point::new(right, bottom),
            _ if dx != 0.0 => Point::new(right, top_left.y),
            _ => Point::new(top_left.x, bottom),
        };
        self.with_corner_at(3, corner_target, shape, picture_size)
    }

    /// The area with one corner dragged to `to`; the opposite corner stays.
    pub fn with_corner_at(
        self,
        corner_index: usize,
        to: Point,
        shape: CropShape,
        picture_size: (u32, u32),
    ) -> PixelRect {
        let fixed_corner = self.corners()[3 - corner_index];
        area_from_corner(fixed_corner, to, shape.ratio(self.is_upright(), picture_size), picture_size)
    }

    /// The area dragged out from one point to another. The direction of the drag decides whether a
    /// shape is wide or upright.
    pub fn dragged_out(from: Point, to: Point, shape: CropShape, picture_size: (u32, u32)) -> PixelRect {
        let from = nearest_whole_point(from, picture_size);
        let is_upright = (to.y - from.y).abs() > (to.x - from.x).abs();
        area_from_corner(from, to, shape.ratio(is_upright, picture_size), picture_size)
    }
}

/// In whole pixels: at least one, at most `max_length`.
fn whole_length(length: f64, max_length: u32) -> u32 {
    (length.round() as u32).clamp(1, max_length)
}

/// The area from `fixed_corner` to `to`, within the picture.
fn area_from_corner(
    fixed_corner: Point,
    to: Point,
    ratio: Option<f64>,
    picture_size: (u32, u32),
) -> PixelRect {
    let to = nearest_whole_point(to, picture_size);
    // Along one side: whether it goes back (left or up), how far it goes, and how far it can go. From
    // the picture's right or bottom edge it can only go back.
    let measure_along = |start: f64, target: f64, picture_end: u32| {
        let is_back = target < start || start >= f64::from(picture_end);
        (is_back, (target - start).abs(), if is_back { start } else { f64::from(picture_end) - start })
    };
    let (is_left, w, room_w) = measure_along(fixed_corner.x, to.x, picture_size.0);
    let (is_up, h, room_h) = measure_along(fixed_corner.y, to.y, picture_size.1);
    let (w, h) = match ratio {
        None => (whole_length(w, room_w as u32), whole_length(h, room_h as u32)),
        Some(ratio) => {
            let w = whole_length(w.max(h * ratio).min(room_w).min(room_h * ratio), room_w as u32);
            (w, whole_length(f64::from(w) / ratio, room_h as u32))
        }
    };
    let (x, y) = (fixed_corner.x as u32, fixed_corner.y as u32);
    PixelRect { x: if is_left { x - w } else { x }, y: if is_up { y - h } else { y }, w, h }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PICTURE_SIZE: (u32, u32) = (1200, 800);
    const WHOLE_PICTURE: PixelRect = PixelRect { x: 0, y: 0, w: 1200, h: 800 };
    const SHAPES: [CropShape; 4] =
        [CropShape::Free, CropShape::Original, CropShape::Ratio(1, 1), CropShape::Ratio(16, 9)];

    fn area(x: u32, y: u32, w: u32, h: u32) -> PixelRect {
        PixelRect { x, y, w, h }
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
        let drawn_image = edits.draw_on(image::RgbaImage::new(100, 80)).unwrap();
        assert_eq!(drawn_image.dimensions(), (1, 70));
        assert_eq!(area(300, 10, 290, 163).moved_by(-9.0, 5.0, (100, 80)), area(90, 10, 1, 70));
    }

    #[test]
    fn cut_to_a_shape_in_the_middle() {
        let cut = |area: PixelRect, shape| area.cut_to_shape(shape, PICTURE_SIZE);
        assert_eq!(cut(WHOLE_PICTURE, CropShape::Ratio(1, 1)), area(200, 0, 800, 800));
        assert_eq!(cut(WHOLE_PICTURE, CropShape::Ratio(16, 9)), area(0, 62, 1200, 675));
        assert_eq!(cut(WHOLE_PICTURE, CropShape::Original), WHOLE_PICTURE);
        // One that stands keeps standing, but not as the original, which lies.
        assert_eq!(cut(area(10, 10, 300, 400), CropShape::Ratio(3, 2)), area(26, 10, 267, 400));
        assert_eq!(cut(area(10, 10, 300, 400), CropShape::Original), area(10, 110, 300, 200));
        assert_eq!(cut(area(5, 5, 7, 9), CropShape::Free), area(5, 5, 7, 9));
    }

    #[test]
    fn a_corner_is_dragged_and_the_one_across_stays() {
        let start_area = area(100, 100, 400, 300);
        let dragged_to = |corner_index, x, y, shape| {
            start_area.with_corner_at(corner_index, Point::new(x, y), shape, PICTURE_SIZE)
        };
        assert_eq!(dragged_to(3, 600.4, 700.0, CropShape::Free), area(100, 100, 500, 600));
        assert_eq!(dragged_to(0, 50.0, 60.0, CropShape::Free), area(50, 60, 450, 340));
        // Past the one across, and out of the picture.
        assert_eq!(dragged_to(0, 700.0, 500.0, CropShape::Free), area(500, 400, 200, 100));
        assert_eq!(dragged_to(1, 9000.0, -50.0, CropShape::Free), area(100, 0, 1100, 400));
        // In a shape, by the side that goes farthest; no farther than the picture.
        assert_eq!(dragged_to(3, 500.0, 700.0, CropShape::Ratio(4, 3)), area(100, 100, 800, 600));
        assert_eq!(dragged_to(3, 1200.0, 800.0, CropShape::Ratio(1, 1)), area(100, 100, 700, 700));
    }

    #[test]
    fn grown_by_the_keys() {
        let start_area = area(100, 100, 400, 300);
        let grown = |dx, dy, shape| start_area.grown_by(dx, dy, shape, PICTURE_SIZE);
        assert_eq!(grown(12.0, 0.0, CropShape::Free), area(100, 100, 412, 300));
        assert_eq!(grown(0.0, -900.0, CropShape::Free), area(100, 100, 400, 1));
        assert_eq!(grown(-40.0, 0.0, CropShape::Ratio(4, 3)), area(100, 100, 360, 270));
        assert_eq!(grown(0.0, 30.0, CropShape::Ratio(4, 3)), area(100, 100, 440, 330));
        assert_eq!(grown(0.0, 900.0, CropShape::Ratio(4, 3)), area(100, 100, 933, 700));
    }

    #[test]
    fn dragged_out_lying_or_standing() {
        let dragged_out_to = |x, y| {
            PixelRect::dragged_out(
                Point::new(600.0, 400.0),
                Point::new(x, y),
                CropShape::Ratio(3, 2),
                PICTURE_SIZE,
            )
        };
        assert_eq!(dragged_out_to(900.0, 450.0), area(600, 400, 300, 200));
        assert_eq!(dragged_out_to(550.0, 100.0), area(400, 100, 200, 300));
    }

    /// Whatever is dragged where: never empty, never out of the picture, and in its shape.
    #[test]
    fn always_a_part_of_the_picture() {
        let small_size = (7, 5);
        let points = || (-3..11).flat_map(|x| (-3..9).map(move |y| Point::new(x.into(), y.into())));
        let mut case_number = 0;
        for shape in SHAPES {
            for (from, to) in points().flat_map(|start| points().map(move |end| (start, end))) {
                let dragged_area = PixelRect::dragged_out(from, to, shape, small_size);
                for changed_area in [
                    dragged_area,
                    dragged_area.with_corner_at(case_number % 4, from, shape, small_size),
                    dragged_area.moved_by(to.x, from.y, small_size),
                ] {
                    assert!(
                        changed_area.w > 0
                            && changed_area.h > 0
                            && changed_area.x + changed_area.w <= 7
                            && changed_area.y + changed_area.h <= 5,
                        "{shape:?} {changed_area:?}"
                    );
                    assert!(
                        shape != CropShape::Ratio(1, 1) || changed_area.w == changed_area.h,
                        "{changed_area:?}"
                    );
                }
                case_number += 1;
            }
        }
    }

    #[test]
    fn all_of_the_picture_is_no_crop() {
        let mut edits = Edits::new(PICTURE_SIZE);
        edits.set_crop(area(1, 0, 1199, 800));
        assert_eq!(edits.crop, Some(area(1, 0, 1199, 800)));
        edits.set_crop(WHOLE_PICTURE);
        assert_eq!(edits.crop, None);
    }
}
