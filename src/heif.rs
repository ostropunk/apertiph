//! HEIC and AVIF (phones' photos), through libheif. It applies the picture's own turn and mirror
//! (irot, imir), so what comes out is the right way up. No GTK here.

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

/// "HEIC" or "AVIF" if the file is one (by its contents, whatever its name).
pub fn kind(path: &Path) -> Option<&'static str> {
    let head = crate::fsx::first_bytes::<64>(path)?;
    if head.get(4..8)? != b"ftyp" {
        return None;
    }
    let size = u32::from_be_bytes(head[0..4].try_into().ok()?) as usize;
    // The major brand, then the compatible ones (skipping the minor version).
    let brands: Vec<&[u8]> =
        std::iter::once(&head[8..12]).chain(head.get(16..size.min(head.len()))?.chunks_exact(4)).collect();
    if !brands.iter().any(|b| BRANDS.iter().any(|k| k.as_slice() == *b)) {
        return None;
    }
    let avif = brands.iter().any(|b| *b == b"avif" || *b == b"avis");
    Some(if avif { "AVIF" } else { "HEIC" })
}

/// What the file says of its colours. Of those without an ICC profile only what is common: sRGB needs
/// nothing, and pictures brighter than white (HDR) would need more than other colours.
fn profile_of(picture: &ImageHandle) -> Option<ColourProfile> {
    if let Some(icc) = picture.color_profile_raw() {
        return Some(ColourProfile::Icc(icc.data));
    }
    let said = picture.color_profile_nclx()?;
    use TransferCharacteristics as Steps;
    if let Steps::ITU_R_BT_2100_0_PQ | Steps::ITU_R_BT_2100_0_HLG | Steps::Linear =
        said.transfer_characteristics()
    {
        return None;
    }
    match said.color_primaries() {
        ColorPrimaries::SMPTE_EG_432_1 => Some(ColourProfile::DisplayP3),
        ColorPrimaries::ITU_R_BT_2020_2_and_2100_0 => Some(ColourProfile::Bt2020),
        _ => None,
    }
}

/// The file's main picture, the right way up, and its colours.
pub fn decode(path: &Path, priority: Priority) -> Result<(RgbaImage, Option<ColourProfile>), String> {
    let err = |e: libheif_rs::HeifError| e.to_string();
    let name = path.to_str().ok_or_else(|| t!("decode.name_not_utf8"))?;
    let ctx = HeifContext::read_from_file(name).map_err(err)?;
    let handle = ctx.primary_image_handle().map_err(err)?;
    let _room = crate::decode::room_for(
        handle.width(),
        handle.height(),
        handle.width() as u64 * handle.height() as u64 * 4,
        priority,
    )?;
    let img = LibHeif::new().decode(&handle, ColorSpace::Rgb(RgbChroma::Rgba), None).map_err(err)?;
    let planes = img.planes();
    let p = planes.interleaved.ok_or_else(|| t!("turn.no_data"))?;
    let (w, h) = (p.width as usize, p.height as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    for row in p.data.chunks(p.stride).take(h) {
        out.extend_from_slice(&row[..w * 4]);
    }
    let picture = RgbaImage::from_raw(w as u32, h as u32, out).ok_or_else(|| t!("decode.broken"))?;
    Ok((picture, profile_of(&handle)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use libheif_rs::{
        Channel, ColorProfileRaw, CompressionFormat, EncoderQuality, Image, color_profile_types,
    };

    /// Writes `img` as HEIC (x265) or AVIF (aom); None where libheif has no such encoder.
    pub fn write(img: &RgbaImage, path: &Path, avif: bool) -> Option<()> {
        write_with_profile(img, path, avif, None)
    }

    /// The same with an ICC profile.
    pub fn write_with_profile(img: &RgbaImage, path: &Path, avif: bool, icc: Option<Vec<u8>>) -> Option<()> {
        let lib = LibHeif::new();
        let format = if avif { CompressionFormat::Av1 } else { CompressionFormat::Hevc };
        let mut enc = lib.encoder_for_format(format).ok()?;
        enc.set_quality(EncoderQuality::Lossy(95)).ok()?;
        let (w, h) = img.dimensions();
        let mut out = Image::new(w, h, ColorSpace::Rgb(RgbChroma::Rgb)).ok()?;
        out.create_plane(Channel::Interleaved, w, h, 8).ok()?;
        if let Some(icc) = icc {
            out.set_color_profile_raw(&ColorProfileRaw::new(color_profile_types::PROF, icc)).ok()?;
        }
        {
            let mut planes = out.planes_mut();
            let p = planes.interleaved.as_mut()?;
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let px = img.get_pixel(x as u32, y as u32);
                    p.data[y * p.stride + x * 3..y * p.stride + x * 3 + 3].copy_from_slice(&px.0[..3]);
                }
            }
        }
        let mut ctx = HeifContext::new().ok()?;
        ctx.encode_image(&out, &mut enc, None).ok()?;
        ctx.write_to_file(path.to_str()?).ok()
    }

    #[test]
    fn heic_and_avif_decode() {
        let d = TempDir::new("heif");
        let img = crate::decode::tests::halves();
        let img = image::imageops::resize(&img, 64, 32, image::imageops::FilterType::Nearest);
        for (avif, name, kind_want) in [(false, "a.heic", "HEIC"), (true, "a.avif", "AVIF")] {
            let p = d.path().join(name);
            if write(&img, &p, avif).is_none() {
                eprintln!("no {kind_want} encoder here: skipped");
                continue;
            }
            assert_eq!(kind(&p), Some(kind_want));
            let (out, _) = decode(&p, Priority::Background).unwrap();
            assert_eq!(out.dimensions(), (64, 32));
            let (l, r) = (out.get_pixel(4, 16), out.get_pixel(60, 16));
            assert!(l[0] > 180 && l[2] < 80 && r[2] > 180 && r[0] < 80, "{kind_want}: {l:?} {r:?}");
        }
        let png = d.path().join("not.png");
        img.save(&png).unwrap();
        assert_eq!(kind(&png), None);
    }

    /// 32 × 32 pixels of (234, 51, 35), said to be Display P3 without an ICC profile, as most AVIF files
    /// do (made with avifenc; libheif's own encoder leaves that out).
    const IN_DISPLAY_P3: &[u8] =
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
        let d = TempDir::new("heif-colours");
        let p = d.path().join("a.avif");
        let said = IN_DISPLAY_P3.windows(8).position(|w| w == b"colrnclx").unwrap() + 8;
        // (By the numbers of ITU-T H.273: colours, then steps.)
        for (colours, steps, want) in [
            (12, 13, Some(ColourProfile::DisplayP3)),
            (9, 1, Some(ColourProfile::Bt2020)),
            (9, 16, None), // brighter than white
            (1, 13, None),
        ] {
            let mut file = IN_DISPLAY_P3.to_vec();
            (file[said + 1], file[said + 3]) = (colours, steps);
            std::fs::write(&p, file).unwrap();
            let (picture, profile) = decode(&p, crate::decode::Priority::UserWaits).unwrap();
            assert_eq!(profile, want, "{colours} {steps}");
            let red = picture.get_pixel(9, 9).0;
            assert!(red.iter().zip([234, 51, 35, 255]).all(|(a, b)| a.abs_diff(b) < 5), "{red:?}");
        }
    }
}
