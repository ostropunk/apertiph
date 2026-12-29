//! A picture made as large as the screens show it when it is fitted to the window: it takes a fraction
//! of the memory, and shows at once.

use gtk::prelude::*;
use gtk::{gdk, glib};
use image::{ImageBuffer, Rgba, RgbaImage};

use apertiph_core::zoom;

/// A picture is kept smaller only if that saves enough: to under this part of its width.
const WORTH_FITTING: f64 = 0.75;

/// A picture's pixels, shared by its texture and what a smaller one is made of.
#[derive(Clone)]
pub struct Pixels {
    bytes: glib::Bytes,
    size: (u32, u32),
}

impl From<RgbaImage> for Pixels {
    fn from(image: RgbaImage) -> Pixels {
        Pixels { size: image.dimensions(), bytes: glib::Bytes::from_owned(image.into_raw()) }
    }
}

impl Pixels {
    pub fn texture(&self) -> gdk::Texture {
        let (w, h) = self.size;
        let format = gdk::MemoryFormat::R8g8b8a8;
        gdk::MemoryTexture::new(w as i32, h as i32, format, &self.bytes, w as usize * 4).upcast()
    }

    /// See [`fitted`].
    pub fn fitted(&self, screen: (u32, u32)) -> Option<Pixels> {
        fitted(self.size, &self.bytes, screen).map(Pixels::from)
    }
}

/// A picture of `size`, its pixels `rgba`, as large as a screen of `screen` pixels shows it when it is
/// fitted, turned either way. None if that saves too little, or for a picture that can be seen through
/// (whose colours the average of pixels would mix with those of clear ones).
pub fn fitted(size: (u32, u32), rgba: &[u8], screen: (u32, u32)) -> Option<RgbaImage> {
    let (w, h) = size;
    let fit = |w: u32, h: u32| zoom::fit_scale(w as f64, h as f64, screen.0 as f64, screen.1 as f64);
    let scale = fit(w, h).max(fit(h, w));
    if scale > WORTH_FITTING || rgba.iter().skip(3).step_by(4).any(|&alpha| alpha != 255) {
        return None;
    }
    let side = |len: u32| ((len as f64 * scale).ceil() as u32).max(1);
    let image = ImageBuffer::<Rgba<u8>, &[u8]>::from_raw(w, h, rgba)?;
    Some(image::imageops::thumbnail(&image, side(w), side(h)))
}

/// The largest of the screens' widths and heights, in their own pixels.
pub fn screen_size() -> (u32, u32) {
    let monitors = gdk::Display::default().map(|d| d.monitors());
    let sizes = monitors.iter().flat_map(|m| m.iter::<gdk::Monitor>()).flatten().map(|m| {
        let (area, scale) = (m.geometry(), m.scale());
        ((area.width() as f64 * scale).ceil() as u32, (area.height() as f64 * scale).ceil() as u32)
    });
    let largest = sizes.fold((0, 0), |(w, h), (mw, mh)| (w.max(mw), h.max(mh)));
    if largest.0 == 0 || largest.1 == 0 { (3840, 2160) } else { largest }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32, alpha: u8) -> Pixels {
        // Squares of black and white, two pixels wide.
        RgbaImage::from_fn(w, h, |x, y| {
            let v = if (x / 2 + y / 2) % 2 == 0 { 0 } else { 255 };
            Rgba([v, v, v, alpha])
        })
        .into()
    }

    #[test]
    fn fitted_covers_the_screen_either_way_turned() {
        let small = picture(6000, 4000, 255).fitted((2000, 1000)).unwrap();
        // Lying down it is 1500 × 1000 there, standing 667 × 1000.
        assert_eq!(small.size, (1500, 1000));
        // The average of the squares, not one pixel of each.
        assert!(small.bytes.iter().enumerate().all(|(i, &v)| i % 4 == 3 || (120..136).contains(&v)));
    }

    #[test]
    fn fitted_only_when_it_saves_and_is_not_seen_through() {
        assert!(picture(1000, 800, 255).fitted((1000, 800)).is_none());
        assert!(picture(1000, 800, 255).fitted((900, 700)).is_none());
        assert!(picture(6000, 4000, 254).fitted((2000, 1000)).is_none());
    }
}
