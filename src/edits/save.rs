//! Writing the finished picture to a file of its own. Only its pixels: no metadata and no small
//! preview of the original, which could show what is hidden.

use std::io::Cursor;
use std::path::Path;

use image::codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder};
use image::{Rgb, RgbImage, RgbaImage};

/// Writes `picture` to `to`, in the format its name's ending says (JPEG, PNG or WebP), over a
/// file that is there (the file dialog has asked).
pub fn save(picture: &RgbaImage, to: &Path) -> Result<(), String> {
    let ending = to.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    let mut out = Cursor::new(vec![]);
    let done = match ending.as_str() {
        "jpg" | "jpeg" => on_white(picture).write_with_encoder(JpegEncoder::new_with_quality(&mut out, 92)),
        "png" => picture.write_with_encoder(PngEncoder::new(&mut out)),
        "webp" => picture.write_with_encoder(WebPEncoder::new_lossless(&mut out)),
        _ => return Err(t!("edit.which_format")),
    };
    done.map_err(|e| e.to_string())?;
    crate::fsx::write_atomic(to, out.get_ref(), None).map_err(|e| e.to_string())
}

/// JPEG has no see-through pixels: white shows through them.
fn on_white(picture: &RgbaImage) -> RgbImage {
    RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [r, g, b, a] = picture.get_pixel(x, y).0.map(u32::from);
        Rgb([r, g, b].map(|c| ((c * a + 255 * (255 - a) + 127) / 255) as u8))
    })
}
