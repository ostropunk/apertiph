//! Writing the finished picture to a file of its own. Only its pixels: no metadata and no small
//! preview of the original, which could show what is hidden.

use std::io::Cursor;
use std::path::Path;

use image::codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder};
use image::imageops::FilterType;
use image::{DynamicImage, Rgb, RgbImage, RgbaImage};

/// JPEG quality (of 100): of a copy as large as the picture, and of a smaller one for sharing.
const FULL_QUALITY: u8 = 92;
const SMALLER_QUALITY: u8 = 90;

/// Writes `picture` to `to`, in the format its name's ending says (JPEG, PNG or WebP), over a
/// file that is there (the file dialog has asked).
pub fn save(picture: &RgbaImage, to: &Path) -> Result<(), String> {
    crate::fsx::write_atomic(to, &encoded(picture, to)?, None).map_err(|e| e.to_string())
}

/// The same, but never over a file that is there.
pub fn save_new(picture: &RgbaImage, to: &Path) -> Result<(), String> {
    crate::fsx::write_new(to, &encoded(picture, to)?).map_err(|e| e.to_string())
}

/// A new JPEG of `picture`, at most `longest` pixels on its longest side; never over a file that is
/// there.
pub fn save_new_smaller(picture: &RgbaImage, longest: u32, to: &Path) -> Result<(), String> {
    // White first: made smaller, a pixel takes some of the colour of see-through ones beside it.
    let mut smaller = DynamicImage::ImageRgb8(on_white(picture));
    if smaller.width().max(smaller.height()) > longest {
        smaller = smaller.resize(longest, longest, FilterType::Lanczos3);
    }
    let mut out = Cursor::new(vec![]);
    let encoder = JpegEncoder::new_with_quality(&mut out, SMALLER_QUALITY);
    smaller.write_with_encoder(encoder).map_err(|e| e.to_string())?;
    crate::fsx::write_new(to, &out.into_inner()).map_err(|e| e.to_string())
}

/// Whether a picture can be written with this ending.
pub fn can_save(ending: &str) -> bool {
    ["jpg", "jpeg", "png", "webp"].iter().any(|e| ending.eq_ignore_ascii_case(e))
}

fn encoded(picture: &RgbaImage, to: &Path) -> Result<Vec<u8>, String> {
    let ending = to.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    let mut out = Cursor::new(vec![]);
    let done = match ending.as_str() {
        "jpg" | "jpeg" => {
            on_white(picture).write_with_encoder(JpegEncoder::new_with_quality(&mut out, FULL_QUALITY))
        }
        "png" => picture.write_with_encoder(PngEncoder::new(&mut out)),
        "webp" => picture.write_with_encoder(WebPEncoder::new_lossless(&mut out)),
        _ => return Err(t!("edit.which_format")),
    };
    done.map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// JPEG has no see-through pixels: white shows through them.
fn on_white(picture: &RgbaImage) -> RgbImage {
    RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [r, g, b, a] = picture.get_pixel(x, y).0.map(u32::from);
        Rgb([r, g, b].map(|c| ((c * a + 255 * (255 - a) + 127) / 255) as u8))
    })
}
