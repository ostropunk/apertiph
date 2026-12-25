//! HEIC and AVIF (phones' photos), through libheif. It applies the picture's own turn and mirror
//! (irot, imir), so what comes out is the right way up. No GTK here.

use std::path::Path;

use image::RgbaImage;
use libheif_rs::{ColorSpace, HeifContext, LibHeif, RgbChroma};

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

/// The file's main picture, the right way up.
pub fn decode(path: &Path, priority: Priority) -> Result<RgbaImage, String> {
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
    RgbaImage::from_raw(w as u32, h as u32, out).ok_or_else(|| t!("decode.broken"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use libheif_rs::{Channel, CompressionFormat, EncoderQuality, Image};

    /// Writes `img` as HEIC (x265) or AVIF (aom); None where libheif has no such encoder.
    pub fn write(img: &RgbaImage, path: &Path, avif: bool) -> Option<()> {
        let lib = LibHeif::new();
        let format = if avif { CompressionFormat::Av1 } else { CompressionFormat::Hevc };
        let mut enc = lib.encoder_for_format(format).ok()?;
        enc.set_quality(EncoderQuality::Lossy(95)).ok()?;
        let (w, h) = img.dimensions();
        let mut out = Image::new(w, h, ColorSpace::Rgb(RgbChroma::Rgb)).ok()?;
        out.create_plane(Channel::Interleaved, w, h, 8).ok()?;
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
            let out = decode(&p, Priority::Background).unwrap();
            assert_eq!(out.dimensions(), (64, 32));
            let (l, r) = (out.get_pixel(4, 16), out.get_pixel(60, 16));
            assert!(l[0] > 180 && l[2] < 80 && r[2] > 180 && r[0] < 80, "{kind_want}: {l:?} {r:?}");
        }
        let png = d.path().join("not.png");
        img.save(&png).unwrap();
        assert_eq!(kind(&png), None);
    }
}
