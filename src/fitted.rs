//! Makes a picture only as large as the screens show it when it is fitted to the window. It then takes a
//! fraction of the memory, and shows at once.

use gtk::prelude::*;
use gtk::{gdk, glib};
use image::{ImageBuffer, Rgba, RgbaImage};

use apertiph_core::zoom;

/// A smaller picture is made only if that saves enough: if its width is at most this part of the original's.
const MAX_FITTED_SCALE: f64 = 0.75;

/// A picture's pixels. The texture and the making of a smaller picture share them without copying.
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

    /// See [`make_fitted`].
    pub fn make_fitted(&self, screen_size: (u32, u32)) -> Option<Pixels> {
        make_fitted(self.size, &self.bytes, screen_size).map(Pixels::from)
    }
}

/// Makes a picture as large as a screen of `screen_size` pixels shows it when it is fitted, turned either
/// way. `size` and `rgba` are the original's size and pixels. None if that saves too little, or if the
/// picture has transparent pixels (averaging would mix their colours into the others).
pub fn make_fitted(size: (u32, u32), rgba: &[u8], screen_size: (u32, u32)) -> Option<RgbaImage> {
    let (w, h) = size;
    let fit_scale =
        |w: u32, h: u32| zoom::fit_scale(w as f64, h as f64, screen_size.0 as f64, screen_size.1 as f64);
    let scale = fit_scale(w, h).max(fit_scale(h, w));
    if scale > MAX_FITTED_SCALE || rgba.iter().skip(3).step_by(4).any(|&alpha| alpha != 255) {
        return None;
    }
    let scaled_side = |length: u32| ((length as f64 * scale).ceil() as u32).max(1);
    let image = ImageBuffer::<Rgba<u8>, &[u8]>::from_raw(w, h, rgba)?;
    Some(image::imageops::thumbnail(&image, scaled_side(w), scaled_side(h)))
}

/// The largest width and the largest height among the screens, in their own pixels.
pub fn screen_size() -> (u32, u32) {
    let monitors = gdk::Display::default().map(|display| display.monitors());
    let sizes =
        monitors.iter().flat_map(|monitors| monitors.iter::<gdk::Monitor>()).flatten().map(|monitor| {
            let (area, scale) = (monitor.geometry(), monitor.scale());
            ((area.width() as f64 * scale).ceil() as u32, (area.height() as f64 * scale).ceil() as u32)
        });
    let largest_size =
        sizes.fold((0, 0), |(w, h), (monitor_w, monitor_h)| (w.max(monitor_w), h.max(monitor_h)));
    if largest_size.0 == 0 || largest_size.1 == 0 { (3840, 2160) } else { largest_size }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkered_picture(w: u32, h: u32, alpha: u8) -> Pixels {
        // Squares of black and white, two pixels wide.
        RgbaImage::from_fn(w, h, |x, y| {
            let value = if (x / 2 + y / 2) % 2 == 0 { 0 } else { 255 };
            Rgba([value, value, value, alpha])
        })
        .into()
    }

    #[test]
    fn fitted_covers_the_screen_either_way_turned() {
        let fitted_pixels = checkered_picture(6000, 4000, 255).make_fitted((2000, 1000)).unwrap();
        // The picture fits as 1500 × 1000 lying down, and as 667 × 1000 when turned.
        assert_eq!(fitted_pixels.size, (1500, 1000));
        // The average of the squares, not one pixel of each.
        assert!(
            fitted_pixels
                .bytes
                .iter()
                .enumerate()
                .all(|(i, &value)| i % 4 == 3 || (120..136).contains(&value))
        );
    }

    #[test]
    fn fitted_only_when_it_saves_and_is_not_seen_through() {
        assert!(checkered_picture(1000, 800, 255).make_fitted((1000, 800)).is_none());
        assert!(checkered_picture(1000, 800, 255).make_fitted((900, 700)).is_none());
        assert!(checkered_picture(6000, 4000, 254).make_fitted((2000, 1000)).is_none());
    }
}
