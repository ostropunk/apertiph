//! HEIC and AVIF (phones' photos), through libheif. It turns and mirrors the picture as the file says
//! (irot, imir), so the pixels it gives are the right way up. No GTK here.

use std::path::Path;

use image::RgbaImage;
use libheif_rs::{
    ColorPrimaries, ColorSpace, HeifContext, ImageHandle, LibHeif, RgbChroma, TransferCharacteristics,
};

use crate::colour_profile::ColourProfile;
use crate::decode::Priority;

/// The brands of HEIF files with still pictures in them (ISO/IEC 23008-12, AV1 Image File Format).
const BRANDS: &[&[u8; 4]] =
    &[b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"mif1", b"msf1", b"avif", b"avis"];

/// "HEIC" or "AVIF" if the file is one of these. Its contents decide, not its name.
pub fn format_name(path: &Path) -> Option<&'static str> {
    let first_bytes = crate::fsx::first_bytes::<64>(path)?;
    if first_bytes.get(4..8)? != b"ftyp" {
        return None;
    }
    let box_len = u32::from_be_bytes(first_bytes[0..4].try_into().ok()?) as usize;
    // The major brand, then the compatible ones (skipping the minor version).
    let brands: Vec<&[u8]> = std::iter::once(&first_bytes[8..12])
        .chain(first_bytes.get(16..box_len.min(first_bytes.len()))?.chunks_exact(4))
        .collect();
    if !brands.iter().any(|brand| BRANDS.iter().any(|known| known.as_slice() == *brand)) {
        return None;
    }
    let is_avif = brands.iter().any(|brand| *brand == b"avif" || *brand == b"avis");
    Some(if is_avif { "AVIF" } else { "HEIC" })
}

/// What the file says of its colours. Without an ICC profile, only the common ones are read: sRGB needs
/// no profile, and for pictures brighter than white (HDR) a colour profile wouldn't be enough.
fn profile_of(handle: &ImageHandle) -> Option<ColourProfile> {
    if let Some(icc) = handle.color_profile_raw() {
        return Some(ColourProfile::Icc(icc.data));
    }
    let nclx_profile = handle.color_profile_nclx()?;
    use TransferCharacteristics as ToneCurve;
    if let ToneCurve::ITU_R_BT_2100_0_PQ | ToneCurve::ITU_R_BT_2100_0_HLG | ToneCurve::Linear =
        nclx_profile.transfer_characteristics()
    {
        return None;
    }
    match nclx_profile.color_primaries() {
        ColorPrimaries::SMPTE_EG_432_1 => Some(ColourProfile::DisplayP3),
        ColorPrimaries::ITU_R_BT_2020_2_and_2100_0 => Some(ColourProfile::Bt2020),
        _ => None,
    }
}

/// Decodes the file's main picture, the right way up, and reads its colours.
pub fn decode(path: &Path, priority: Priority) -> Result<(RgbaImage, Option<ColourProfile>), String> {
    let error_text = |e: libheif_rs::HeifError| e.to_string();
    let path_text = path.to_str().ok_or_else(|| t!("decode.name_not_utf8"))?;
    let context = HeifContext::read_from_file(path_text).map_err(error_text)?;
    let handle = context.primary_image_handle().map_err(error_text)?;
    let _reserved_memory = crate::decode::reserve_memory(
        handle.width(),
        handle.height(),
        handle.width() as u64 * handle.height() as u64 * 4,
        priority,
    )?;
    let image = LibHeif::new().decode(&handle, ColorSpace::Rgb(RgbChroma::Rgba), None).map_err(error_text)?;
    let planes = image.planes();
    let plane = planes.interleaved.ok_or_else(|| t!("turn.no_data"))?;
    let (w, h) = (plane.width as usize, plane.height as usize);
    let mut pixels = Vec::with_capacity(w * h * 4);
    for row in plane.data.chunks(plane.stride).take(h) {
        pixels.extend_from_slice(&row[..w * 4]);
    }
    let decoded_image = RgbaImage::from_raw(w as u32, h as u32, pixels).ok_or_else(|| t!("decode.broken"))?;
    Ok((decoded_image, profile_of(&handle)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{TempDir, write_heif};

    /// Writes a picture as HEIC (x265) or AVIF (aom); None where libheif has no such encoder.
    fn write_picture(image: &RgbaImage, path: &Path, is_avif: bool) -> Option<()> {
        write_heif(image, path, is_avif, None)
    }

    #[test]
    fn heic_and_avif_decode() {
        let temp_dir = TempDir::new("heif");
        let halves = crate::decode::tests::red_and_blue_halves();
        let image = image::imageops::resize(&halves, 64, 32, image::imageops::FilterType::Nearest);
        for (is_avif, name, expected_format) in [(false, "a.heic", "HEIC"), (true, "a.avif", "AVIF")] {
            let path = temp_dir.path().join(name);
            if write_picture(&image, &path, is_avif).is_none() {
                eprintln!("no {expected_format} encoder here: skipped");
                continue;
            }
            assert_eq!(format_name(&path), Some(expected_format));
            let (decoded, _) = decode(&path, Priority::Background).unwrap();
            assert_eq!(decoded.dimensions(), (64, 32));
            let (left, right) = (decoded.get_pixel(4, 16), decoded.get_pixel(60, 16));
            assert!(
                left[0] > 180 && left[2] < 80 && right[2] > 180 && right[0] < 80,
                "{expected_format}: {left:?} {right:?}"
            );
        }
        let png_path = temp_dir.path().join("not.png");
        image.save(&png_path).unwrap();
        assert_eq!(format_name(&png_path), None);
    }

    /// 32 × 32 pixels of (234, 51, 35), marked as Display P3 without an ICC profile, as in most AVIF
    /// files (made with avifenc; libheif's own encoder leaves the mark out).
    const AVIF_IN_DISPLAY_P3: &[u8] =
        b"\x00\x00\x00 ftypavif\x00\x00\x00\x00avifmif1miafMA1A\x00\x00\x00\xebmeta\x00\x00\
          \x00\x00\x00\x00\x00!hdlr\x00\x00\x00\x00\x00\x00\x00\x00pict\x00\x00\x00\x00\x00\
          \x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x0epitm\x00\x00\x00\x00\x00\x01\x00\x00\
          \x00\x1eiloc\x00\x00\x00\x00D\x00\x00\x01\x00\x01\x00\x00\x00\x01\x00\x00\x01\x13\
          \x00\x00\x00&\x00\x00\x00(iinf\x00\x00\x00\x00\x00\x01\x00\x00\x00\x1ainfe\x02\x00\
          \x00\x00\x00\x01\x00\x00av01Color\x00\x00\x00\x00jiprp\x00\x00\x00Kipco\x00\x00\x00\
          \x14ispe\x00\x00\x00\x00\x00\x00\x00 \x00\x00\x00 \x00\x00\x00\x10pixi\x00\x00\x00\
          \x00\x03\x08\x08\x08\x00\x00\x00\x0cav1C\x81 \x00\x00\x00\x00\x00\x13colrnclx\x00\
          \x0c\x00\x0d\x00\x01\x80\x00\x00\x00\x17ipma\x00\x00\x00\x00\x00\x00\x00\x01\x00\x01\
          \x04\x01\x02\x83\x04\x00\x00\x00.mdat\x12\x00\x0a\x088\x11?\xf6\x90\xc0\xd0\x192\x18\
          \x11\x02#R\x80\x00\xf2\x00\x00\x8b1\xf1\x0c\x18\x09\xc9\x11q\xc7\xe4Xj-\x80";

    #[test]
    fn wide_colours_without_an_icc_profile_are_known() {
        let temp_dir = TempDir::new("heif-colours");
        let path = temp_dir.path().join("a.avif");
        let nclx_start = AVIF_IN_DISPLAY_P3.windows(8).position(|window| window == b"colrnclx").unwrap() + 8;
        // (The numbers are those of ITU-T H.273: colour primaries, then tone curve.)
        for (colours, tone_curve, expected) in [
            (12, 13, Some(ColourProfile::DisplayP3)),
            (9, 1, Some(ColourProfile::Bt2020)),
            (9, 16, None), // brighter than white
            (1, 13, None),
        ] {
            let mut file_bytes = AVIF_IN_DISPLAY_P3.to_vec();
            (file_bytes[nclx_start + 1], file_bytes[nclx_start + 3]) = (colours, tone_curve);
            std::fs::write(&path, file_bytes).unwrap();
            let (image, profile) = decode(&path, crate::decode::Priority::UserWaits).unwrap();
            assert_eq!(profile, expected, "{colours} {tone_curve}");
            let red = image.get_pixel(9, 9).0;
            assert!(
                red.iter()
                    .zip([234, 51, 35, 255])
                    .all(|(channel, expected_channel)| channel.abs_diff(expected_channel) < 5),
                "{red:?}"
            );
        }
    }
}
