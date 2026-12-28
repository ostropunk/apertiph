//! The picture with its edits, as pixels. What is hidden is changed in the pixels themselves, first
//! and in whole pixels, so nothing of it is left under or beside the cover; librsvg draws the rest
//! on top.

use std::cell::RefCell;

use gtk::{cairo, glib};
use image::{Rgba, RgbaImage, imageops};
use librsvg_rebind::{Handle, Rectangle, prelude::*};

use super::{Area, Colour, Cover, Edits, Error, Item, Point, Rect};

/// Drawn a piece at a time: cairo draws at most 32767 pixels a side, and a large picture would
/// need its size in memory once more.
const TILE: u32 = 1024;

impl Edits {
    /// The picture with these edits, cropped.
    pub fn draw(&self, mut picture: RgbaImage) -> Result<RgbaImage, Error> {
        if picture.dimensions() != self.size {
            return Err(Error::OtherSize);
        }
        // First: nothing of what is outside gets in, not even by the blur of what is hidden.
        if self.crop.is_some() {
            picture = part_of(&picture, self.shown());
        }
        self.cover_part(&mut picture, self.shown());
        if let Some(svg) = self.overlay() {
            lay_over(&svg, self.bounds_known(), &mut picture).map_err(|e| Error::NotDrawn(e.to_string()))?;
        }
        // What a see-through pixel holds doesn't show, but goes out with a copy.
        picture.pixels_mut().filter(|p| p[3] == 0).for_each(|p| *p = Rgba([0; 4]));
        Ok(picture)
    }

    /// Puts the covers on what is hidden, in the whole picture's own pixels.
    pub fn cover(&self, picture: &mut RgbaImage) {
        let (w, h) = picture.dimensions();
        self.cover_part(picture, Area { x: 0, y: 0, w, h });
    }

    /// The same in the pixels of this part of it.
    fn cover_part(&self, picture: &mut RgbaImage, part: Area) {
        let (left, top) = (f64::from(part.x), f64::from(part.y));
        let covers: Vec<(Area, Cover)> = self
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Hide { area, cover } => {
                    let here = Rect { x: area.x - left, y: area.y - top, ..*area };
                    Some((here.pixels((part.w, part.h))?, *cover))
                }
                _ => None,
            })
            .collect();
        // The solid ones before the blurred ones too, or a blur beside one would spread what is under it.
        for &(area, cover) in &covers {
            if let Cover::Solid(c) = cover {
                fill(picture, area, c);
            }
        }
        for &(area, cover) in &covers {
            match cover {
                Cover::Blur(by) => blur(picture, area, by),
                Cover::Solid(c) => fill(picture, area, c),
            }
        }
    }

    /// What lies on top of the picture, for the screen: not what is hidden, nor the crop. None if
    /// that is nothing.
    pub fn drawing(&self) -> Result<Option<Handle>, Error> {
        let whole = Edits { crop: None, ..self.clone() };
        let Some(svg) = whole.overlay() else { return Ok(None) };
        Handle::from_data(svg.as_bytes()).map(Some).map_err(|e| Error::NotDrawn(e.to_string()))
    }

    /// Whether only Apertiph's own items are drawn on top, whose bounds librsvg knows (another
    /// program's may reach beyond them, by a filter).
    fn bounds_known(&self) -> bool {
        !self.items.iter().any(|i| matches!(i, Item::Other(_)))
    }
}

/// Where librsvg draws a text. Remembered for those asked about last: it is asked again at every
/// motion of the pointer.
pub(super) fn ink(text: &Item) -> Option<Rect> {
    type Known = Vec<(Item, Rect)>;
    thread_local! { static KNOWN: RefCell<Known> = const { RefCell::new(vec![]) }; }
    // From where it starts, so moving it asks nothing new.
    let mut text = text.clone();
    let Item::Text { at, .. } = &mut text else { return None };
    let at = std::mem::replace(at, Point::new(0.0, 0.0));
    let known = KNOWN.with_borrow(|k| k.iter().find(|(t, _)| *t == text).map(|(_, r)| *r));
    let r = match known {
        Some(r) => r,
        None => {
            // Any size does: nothing is drawn.
            let size = (100, 100);
            let only = Edits { items: vec![text.clone()], ..Edits::new(size) };
            let r = ink_of(&only.drawing().ok()??, size).ok()?;
            KNOWN.with_borrow_mut(|k| {
                k.truncate(63);
                k.insert(0, (text, r));
            });
            r
        }
    };
    Some(Rect { x: r.x + at.x, y: r.y + at.y, ..r })
}

/// Where something is drawn, in a picture of this size.
fn ink_of(drawing: &Handle, (w, h): (u32, u32)) -> Result<Rect, glib::Error> {
    let whole = Rectangle::new(0.0, 0.0, f64::from(w), f64::from(h));
    let (ink, _) = drawing.geometry_for_layer(None, &whole)?;
    Ok(Rect { x: ink.x(), y: ink.y(), w: ink.width(), h: ink.height() })
}

/// Copied row by row: pixel by pixel takes many times as long.
fn part_of(picture: &RgbaImage, Area { x, y, w, h }: Area) -> RgbaImage {
    let row = picture.width() as usize * 4;
    let (start, length) = (x as usize * 4, w as usize * 4);
    let mut pixels = Vec::with_capacity(length * h as usize);
    for line in picture.chunks_exact(row).skip(y as usize).take(h as usize) {
        pixels.extend_from_slice(&line[start..start + length]);
    }
    RgbaImage::from_raw(w, h, pixels).expect("as many pixels as it has")
}

fn fill(picture: &mut RgbaImage, a: Area, Colour([r, g, b]): Colour) {
    for y in a.y..a.y + a.h {
        for x in a.x..a.x + a.w {
            picture.put_pixel(x, y, Rgba([r, g, b, 255]));
        }
    }
}

fn blur(picture: &mut RgbaImage, area: Area, by: f64) {
    // With what is around it, as far as the blur reaches.
    let reach = by.max(0.0) * 3.0;
    let r = Rect::from(area);
    let around = Rect { x: r.x - reach, y: r.y - reach, w: r.w + 2.0 * reach, h: r.h + 2.0 * reach };
    let Some(around) = around.pixels(picture.dimensions()) else { return };
    let mut part = imageops::crop_imm(picture, around.x, around.y, around.w, around.h).to_image();
    // Blurred by how much each pixel shows: a see-through one's colour doesn't count.
    for p in part.pixels_mut().filter(|p| p[3] != 255) {
        let a = u32::from(p[3]);
        (0..3).for_each(|i| p[i] = ((u32::from(p[i]) * a + 127) / 255) as u8);
    }
    // A strong blur has no fine detail: made on a smaller picture, it looks the same and takes a
    // fraction of the time.
    let smaller = (by / 4.0).floor().max(1.0);
    if smaller > 1.0 {
        let less = |v: u32| (f64::from(v) / smaller).ceil() as u32;
        part = imageops::thumbnail(&part, less(around.w), less(around.h));
    }
    let part = imageops::fast_blur(&part, (by / smaller) as f32);
    // Where the middle of a pixel is in the smaller picture.
    let at = |v: u32, start: u32, len: u32, small: u32| {
        let v = (f64::from(v - start) + 0.5) * f64::from(small) / f64::from(len) - 0.5;
        v.clamp(0.0, f64::from(small - 1)) as f32
    };
    for y in area.y..area.y + area.h {
        let part_y = at(y, around.y, around.h, part.height());
        for x in area.x..area.x + area.w {
            let part_x = at(x, around.x, around.w, part.width());
            let mut p = imageops::interpolate_bilinear(&part, part_x, part_y).expect("within it");
            if p[3] != 255 {
                let a = u32::from(p[3]);
                (0..3).for_each(|i| {
                    p[i] = (u32::from(p[i]) * 255).checked_div(a).unwrap_or(0).min(255) as u8;
                });
            }
            picture.put_pixel(x, y, p);
        }
    }
}

/// Draws `svg`, the size of the picture, on top of it. `bounds_known`: only where librsvg says
/// there is something.
fn lay_over(
    svg: &str,
    bounds_known: bool,
    picture: &mut RgbaImage,
) -> Result<(), Box<dyn std::error::Error>> {
    let handle = Handle::from_data(svg.as_bytes())?;
    let (w, h) = picture.dimensions();
    let mut drawn = Area { x: 0, y: 0, w, h };
    if bounds_known {
        let ink = ink_of(&handle, (w, h))?;
        // A pixel more on each side, for soft edges.
        let ink = Rect { x: ink.x - 1.0, y: ink.y - 1.0, w: ink.w + 2.0, h: ink.h + 2.0 };
        let Some(ink) = ink.pixels((w, h)) else { return Ok(()) };
        drawn = ink;
    }
    let (right, bottom) = (drawn.x + drawn.w, drawn.y + drawn.h);
    for top in (drawn.y..bottom).step_by(TILE as usize) {
        for left in (drawn.x..right).step_by(TILE as usize) {
            let (tile_w, tile_h) = (TILE.min(right - left), TILE.min(bottom - top));
            let mut surface =
                cairo::ImageSurface::create(cairo::Format::ARgb32, tile_w as i32, tile_h as i32)?;
            {
                let ctx = cairo::Context::new(&surface)?;
                let whole = Rectangle::new(-f64::from(left), -f64::from(top), f64::from(w), f64::from(h));
                handle.render_document(&ctx, &whole)?;
            }
            let stride = surface.stride() as usize;
            let data = surface.data()?;
            for y in 0..tile_h {
                let row = &data[y as usize * stride..][..tile_w as usize * 4];
                for (x, over) in (0..tile_w).zip(row.chunks_exact(4)) {
                    let over = u32::from_ne_bytes([over[0], over[1], over[2], over[3]]);
                    if over != 0 {
                        put_over(picture.get_pixel_mut(left + x, top + y), over);
                    }
                }
            }
        }
    }
    Ok(())
}

/// One of cairo's pixels (ARGB, the colour times its alpha) on top of `under`.
fn put_over(under: &mut Rgba<u8>, over: u32) {
    let [a, r, g, b] = over.to_be_bytes().map(u32::from);
    if a == 255 {
        *under = Rgba([r as u8, g as u8, b as u8, 255]);
        return;
    }
    let left = u32::from(under[3]) * (255 - a); // how much of `under` still shows, times 255
    let alpha = a * 255 + left;
    for (i, c) in [r, g, b].into_iter().enumerate() {
        under[i] = ((c * 255 * 255 + u32::from(under[i]) * left + alpha / 2) / alpha).min(255) as u8;
    }
    under[3] = ((alpha + 127) / 255) as u8;
}
