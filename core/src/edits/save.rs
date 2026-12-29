//! Writing the finished picture to a file of its own. Only its pixels: no metadata and no small
//! preview of the original, which could show what is hidden.

use std::io::Cursor;
use std::path::Path;

use image::codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder};
use image::imageops::FilterType;
use image::{DynamicImage, Rgb, RgbImage, RgbaImage};

/// JPEG quality (of 100): of a copy as large as the picture, and of a smaller one for sharing.
const FULL_SIZE_JPEG_QUALITY: u8 = 92;
const SMALLER_JPEG_QUALITY: u8 = 90;

/// Writes `image` to `target`, in the format that the name's ending says (JPEG, PNG or WebP). It
/// replaces a file that is there: the file dialog has asked the user.
pub fn save_copy(image: &RgbaImage, target: &Path) -> Result<(), String> {
    crate::fsx::write_atomic(target, &encode_for(image, target)?).map_err(|e| e.to_string())
}

/// The same, but never over a file that is there.
pub fn save_new_copy(image: &RgbaImage, target: &Path) -> Result<(), String> {
    crate::fsx::write_new(target, &encode_for(image, target)?).map_err(|e| e.to_string())
}

/// Writes `image` as a new JPEG, at most `max_side` pixels on its longest side. Never over a file
/// that is there.
pub fn save_new_smaller_copy(image: &RgbaImage, max_side: u32, target: &Path) -> Result<(), String> {
    // White first: made smaller, a pixel takes some of the colour of see-through ones beside it.
    let mut smaller_image = DynamicImage::ImageRgb8(on_white(image));
    if smaller_image.width().max(smaller_image.height()) > max_side {
        smaller_image = smaller_image.resize(max_side, max_side, FilterType::Lanczos3);
    }
    let mut jpeg_bytes = Cursor::new(vec![]);
    let encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, SMALLER_JPEG_QUALITY);
    smaller_image.write_with_encoder(encoder).map_err(|e| e.to_string())?;
    crate::fsx::write_new(target, &jpeg_bytes.into_inner()).map_err(|e| e.to_string())
}

/// Whether a picture can be written with this ending.
pub fn can_save_as(extension: &str) -> bool {
    ["jpg", "jpeg", "png", "webp"]
        .iter()
        .any(|known_extension| extension.eq_ignore_ascii_case(known_extension))
}

fn encode_for(image: &RgbaImage, target: &Path) -> Result<Vec<u8>, String> {
    let ending =
        target.extension().and_then(|extension| extension.to_str()).unwrap_or_default().to_ascii_lowercase();
    let mut file_bytes = Cursor::new(vec![]);
    let encoding_result = match ending.as_str() {
        "jpg" | "jpeg" => on_white(image)
            .write_with_encoder(JpegEncoder::new_with_quality(&mut file_bytes, FULL_SIZE_JPEG_QUALITY)),
        "png" => image.write_with_encoder(PngEncoder::new(&mut file_bytes)),
        "webp" => image.write_with_encoder(WebPEncoder::new_lossless(&mut file_bytes)),
        _ => return Err(t!("edit.which_format")),
    };
    encoding_result.map_err(|e| e.to_string())?;
    Ok(file_bytes.into_inner())
}

/// JPEG has no see-through pixels: white shows through them.
fn on_white(image: &RgbaImage) -> RgbImage {
    RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0.map(u32::from);
        Rgb([r, g, b].map(|channel| ((channel * a + 255 * (255 - a) + 127) / 255) as u8))
    })
}
