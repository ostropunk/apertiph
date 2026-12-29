//! The picture with its edits, as pixels. What is hidden is changed in the pixels themselves, first
//! and in whole pixels, so nothing of it is left under or beside the cover; librsvg draws the rest
//! on top.

use std::cell::RefCell;

use image::{Rgba, RgbaImage, imageops};
use librsvg_rebind::{Handle, Rectangle, prelude::*};

use super::{Colour, Cover, Edits, Error, Item, PixelRect, Point, Rect};

/// The drawing is made one square tile at a time. Cairo draws at most 32767 pixels a side, and a
/// large picture drawn whole would take its size in memory once more.
const TILE_SIDE_PX: u32 = 1024;

impl Edits {
    /// Draws these edits on `image` and crops it.
    pub fn draw_on(&self, mut image: RgbaImage) -> Result<RgbaImage, Error> {
        if image.dimensions() != self.picture_size {
            return Err(Error::WrongSize);
        }
        // Cropped first, so that no blur can bring in pixels from outside the crop.
        if self.crop.is_some() {
            image = crop_image(&image, self.visible_area());
        }
        self.cover_hidden_areas_in(&mut image, self.visible_area());
        if let Some(svg) = self.overlay_svg() {
            draw_svg_over(&svg, self.are_bounds_known(), &mut image)
                .map_err(|e| Error::DrawingFailed(e.to_string()))?;
        }
        // What a see-through pixel holds doesn't show, but goes out with a copy.
        image.pixels_mut().filter(|pixel| pixel[3] == 0).for_each(|pixel| *pixel = Rgba([0; 4]));
        Ok(image)
    }

    /// Covers the hidden areas in the pixels of the whole picture.
    pub fn cover_hidden_areas(&self, image: &mut RgbaImage) {
        let (w, h) = image.dimensions();
        self.cover_hidden_areas_in(image, PixelRect { x: 0, y: 0, w, h });
    }

    /// The same, when `image` is only this part of the picture.
    fn cover_hidden_areas_in(&self, image: &mut RgbaImage, part: PixelRect) {
        let (left, top) = (f64::from(part.x), f64::from(part.y));
        let covers: Vec<(PixelRect, Cover)> = self
            .items
            .iter()
            .filter_map(|item| match item {
                Item::HiddenArea { area, cover } => {
                    let area_in_part = Rect { x: area.x - left, y: area.y - top, ..*area };
                    Some((area_in_part.to_pixel_rect((part.w, part.h))?, *cover))
                }
                _ => None,
            })
            .collect();
        // The solid ones before the blurred ones too, or a blur beside one would spread what is under it.
        for &(area, cover) in &covers {
            if let Cover::Solid(colour) = cover {
                fill_area(image, area, colour);
            }
        }
        for &(area, cover) in &covers {
            match cover {
                Cover::Blur(deviation) => blur_area(image, area, deviation),
                Cover::Solid(colour) => fill_area(image, area, colour),
            }
        }
    }

    /// The items that lie on top of the picture, for the screen: without the hidden areas and the
    /// crop. None: there are no such items.
    pub fn overlay_drawing(&self) -> Result<Option<Handle>, Error> {
        let uncropped = Edits { crop: None, ..self.clone() };
        let Some(svg) = uncropped.overlay_svg() else { return Ok(None) };
        Handle::from_data(svg.as_bytes()).map(Some).map_err(|e| Error::DrawingFailed(e.to_string()))
    }

    /// Whether librsvg knows the bounds of all that is drawn on top. It does for Apertiph's own
    /// items; another program's can reach further, by a filter.
    fn are_bounds_known(&self) -> bool {
        !self.items.iter().any(|item| matches!(item, Item::ForeignSvg(_)))
    }
}

/// Where librsvg draws a text. The answers for the latest texts are kept, as this is asked again each
/// time the pointer moves.
pub(super) fn text_bounds(text_item: &Item) -> Option<Rect> {
    type KnownBounds = Vec<(Item, Rect)>;
    thread_local! { static KNOWN_BOUNDS: RefCell<KnownBounds> = const { RefCell::new(vec![]) }; }
    // The text at (0, 0): the answer is then the same wherever the text is moved.
    let mut text_at_origin = text_item.clone();
    let Item::Text { baseline_start, .. } = &mut text_at_origin else { return None };
    let original_start = std::mem::replace(baseline_start, Point::new(0.0, 0.0));
    let known_bounds = KNOWN_BOUNDS.with_borrow(|cache| {
        cache.iter().find(|(known_text, _)| *known_text == text_at_origin).map(|(_, bounds)| *bounds)
    });
    let bounds = match known_bounds {
        Some(bounds) => bounds,
        None => {
            // Any size does: nothing is drawn.
            let any_size = (100, 100);
            let text_only = Edits { items: vec![text_at_origin.clone()], ..Edits::new(any_size) };
            let bounds = drawn_bounds(&text_only.overlay_drawing().ok()??, any_size).ok()?;
            KNOWN_BOUNDS.with_borrow_mut(|cache| {
                cache.truncate(63);
                cache.insert(0, (text_at_origin, bounds));
            });
            bounds
        }
    };
    Some(Rect { x: bounds.x + original_start.x, y: bounds.y + original_start.y, ..bounds })
}

/// Where something is drawn, in a picture of this size.
fn drawn_bounds(drawing: &Handle, (w, h): (u32, u32)) -> Result<Rect, glib::Error> {
    let viewport = Rectangle::new(0.0, 0.0, f64::from(w), f64::from(h));
    let (bounds, _) = drawing.geometry_for_layer(None, &viewport)?;
    Ok(Rect { x: bounds.x(), y: bounds.y(), w: bounds.width(), h: bounds.height() })
}

/// This part of the image. It is copied row by row: pixel by pixel takes many times as long.
fn crop_image(image: &RgbaImage, PixelRect { x, y, w, h }: PixelRect) -> RgbaImage {
    let row_length = image.width() as usize * 4;
    let (part_start, part_row_length) = (x as usize * 4, w as usize * 4);
    let mut pixels = Vec::with_capacity(part_row_length * h as usize);
    for row in image.chunks_exact(row_length).skip(y as usize).take(h as usize) {
        pixels.extend_from_slice(&row[part_start..part_start + part_row_length]);
    }
    RgbaImage::from_raw(w, h, pixels).expect("as many pixels as it has")
}

fn fill_area(image: &mut RgbaImage, area: PixelRect, Colour([r, g, b]): Colour) {
    for y in area.y..area.y + area.h {
        for x in area.x..area.x + area.w {
            image.put_pixel(x, y, Rgba([r, g, b, 255]));
        }
    }
}

fn blur_area(image: &mut RgbaImage, area: PixelRect, deviation: f64) {
    // The blur also needs the pixels around the area, as far as it reaches.
    let reach = deviation.max(0.0) * 3.0;
    let rect = Rect::from(area);
    let surroundings =
        Rect { x: rect.x - reach, y: rect.y - reach, w: rect.w + 2.0 * reach, h: rect.h + 2.0 * reach };
    let Some(surroundings) = surroundings.to_pixel_rect(image.dimensions()) else { return };
    let mut surrounding_image =
        imageops::crop_imm(image, surroundings.x, surroundings.y, surroundings.w, surroundings.h).to_image();
    // Blurred by how much each pixel shows: a see-through one's colour doesn't count.
    for pixel in surrounding_image.pixels_mut().filter(|pixel| pixel[3] != 255) {
        let alpha = u32::from(pixel[3]);
        (0..3).for_each(|i| pixel[i] = ((u32::from(pixel[i]) * alpha + 127) / 255) as u8);
    }
    // A strong blur has no fine detail. Made on a smaller image, it looks the same and takes a
    // fraction of the time.
    let shrink_factor = (deviation / 4.0).floor().max(1.0);
    if shrink_factor > 1.0 {
        let shrunk_length = |length: u32| (f64::from(length) / shrink_factor).ceil() as u32;
        surrounding_image = imageops::thumbnail(
            &surrounding_image,
            shrunk_length(surroundings.w),
            shrunk_length(surroundings.h),
        );
    }
    let blurred_image = imageops::fast_blur(&surrounding_image, (deviation / shrink_factor) as f32);
    // Where the middle of a pixel is in the blurred, smaller image.
    let position_in_blurred = |position: u32, start: u32, length: u32, blurred_length: u32| {
        let blurred_position =
            (f64::from(position - start) + 0.5) * f64::from(blurred_length) / f64::from(length) - 0.5;
        blurred_position.clamp(0.0, f64::from(blurred_length - 1)) as f32
    };
    for y in area.y..area.y + area.h {
        let blurred_y = position_in_blurred(y, surroundings.y, surroundings.h, blurred_image.height());
        for x in area.x..area.x + area.w {
            let blurred_x = position_in_blurred(x, surroundings.x, surroundings.w, blurred_image.width());
            let mut pixel =
                imageops::interpolate_bilinear(&blurred_image, blurred_x, blurred_y).expect("within it");
            if pixel[3] != 255 {
                let alpha = u32::from(pixel[3]);
                (0..3).for_each(|i| {
                    pixel[i] = (u32::from(pixel[i]) * 255).checked_div(alpha).unwrap_or(0).min(255) as u8;
                });
            }
            image.put_pixel(x, y, pixel);
        }
    }
}

/// Draws `svg`, which is as large as `image`, on top of it. `are_bounds_known`: librsvg is asked
/// where the drawing is, and only that part is drawn.
fn draw_svg_over(
    svg: &str,
    are_bounds_known: bool,
    image: &mut RgbaImage,
) -> Result<(), Box<dyn std::error::Error>> {
    let drawing = Handle::from_data(svg.as_bytes())?;
    let (w, h) = image.dimensions();
    let mut drawn_area = PixelRect { x: 0, y: 0, w, h };
    if are_bounds_known {
        let bounds = drawn_bounds(&drawing, (w, h))?;
        // A pixel more on each side, for soft edges.
        let bounds = Rect { x: bounds.x - 1.0, y: bounds.y - 1.0, w: bounds.w + 2.0, h: bounds.h + 2.0 };
        let Some(area_with_drawing) = bounds.to_pixel_rect((w, h)) else { return Ok(()) };
        drawn_area = area_with_drawing;
    }
    let (right, bottom) = (drawn_area.x + drawn_area.w, drawn_area.y + drawn_area.h);
    for top in (drawn_area.y..bottom).step_by(TILE_SIDE_PX as usize) {
        for left in (drawn_area.x..right).step_by(TILE_SIDE_PX as usize) {
            let (tile_w, tile_h) = (TILE_SIDE_PX.min(right - left), TILE_SIDE_PX.min(bottom - top));
            let mut surface =
                cairo::ImageSurface::create(cairo::Format::ARgb32, tile_w as i32, tile_h as i32)?;
            {
                let context = cairo::Context::new(&surface)?;
                let viewport = Rectangle::new(-f64::from(left), -f64::from(top), f64::from(w), f64::from(h));
                drawing.render_document(&context, &viewport)?;
            }
            let stride = surface.stride() as usize;
            let surface_bytes = surface.data()?;
            for y in 0..tile_h {
                let row = &surface_bytes[y as usize * stride..][..tile_w as usize * 4];
                for (x, pixel_bytes) in (0..tile_w).zip(row.chunks_exact(4)) {
                    let overlay_pixel =
                        u32::from_ne_bytes([pixel_bytes[0], pixel_bytes[1], pixel_bytes[2], pixel_bytes[3]]);
                    if overlay_pixel != 0 {
                        blend_over(image.get_pixel_mut(left + x, top + y), overlay_pixel);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Puts one of cairo's pixels (ARGB, the colour multiplied by its alpha) on top of `pixel`.
fn blend_over(pixel: &mut Rgba<u8>, overlay_pixel: u32) {
    let [a, r, g, b] = overlay_pixel.to_be_bytes().map(u32::from);
    if a == 255 {
        *pixel = Rgba([r as u8, g as u8, b as u8, 255]);
        return;
    }
    let pixel_weight = u32::from(pixel[3]) * (255 - a); // how much of `pixel` still shows, times 255
    let total_weight = a * 255 + pixel_weight;
    for (i, channel) in [r, g, b].into_iter().enumerate() {
        pixel[i] = ((channel * 255 * 255 + u32::from(pixel[i]) * pixel_weight + total_weight / 2)
            / total_weight)
            .min(255) as u8;
    }
    pixel[3] = ((total_weight + 127) / 255) as u8;
}
