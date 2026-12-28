//! The colours a picture's numbers stand for. A camera or phone with more colours than sRGB says so
//! in a profile in the file; a copy of only the pixels has no profile, so its numbers are made
//! sRGB's, which is what everything takes a picture without a profile to be. No GTK here.

use gtk::glib;
use image::RgbaImage;
use moxcms::{CmsError, ColorProfile, DataColorSpace, Layout, TransformOptions};

/// What a picture file says of its colours.
#[derive(Clone, Debug, PartialEq)]
pub enum ColourProfile {
    /// An ICC profile, as it is in the file.
    Icc(Vec<u8>),
    /// As many colours as a modern screen has (phones), with sRGB's steps from dark to light.
    DisplayP3,
    /// Those of new televisions, with sRGB's steps.
    Bt2020,
}

/// A profile that changes no colour more than this (of 255) is sRGB's own, of which there are many
/// spellings.
const SAME_COLOUR: u8 = 2;

impl ColourProfile {
    /// The numbers of `picture`, which has this profile, made sRGB's. A profile that can't be used
    /// (damaged, or for other colours than the picture's) changes nothing, as on the screen.
    pub fn convert_to_srgb(&self, picture: &mut RgbaImage) {
        let converted = self.read().and_then(|profile| match profile.color_space {
            DataColorSpace::Rgb => convert_colours(&profile, picture),
            DataColorSpace::Gray => convert_greys(&profile, picture),
            // A CMYK photo's: its pixels were made RGB when it was read.
            _ => Ok(()),
        });
        if let Err(e) = converted {
            glib::g_warning!("apertiph", "a picture's colour profile can't be used: {e}");
        }
    }

    fn read(&self) -> Result<ColorProfile, CmsError> {
        let with_srgb_steps = |mut profile: ColorProfile| {
            let srgb = ColorProfile::new_srgb();
            (profile.red_trc, profile.green_trc, profile.blue_trc) =
                (srgb.red_trc, srgb.green_trc, srgb.blue_trc);
            profile.cicp = None;
            profile
        };
        match self {
            Self::Icc(bytes) => ColorProfile::new_from_slice(bytes),
            Self::DisplayP3 => Ok(with_srgb_steps(ColorProfile::new_display_p3())),
            Self::Bt2020 => Ok(with_srgb_steps(ColorProfile::new_bt2020())),
        }
    }
}

fn convert_colours(profile: &ColorProfile, picture: &mut RgbaImage) -> Result<(), CmsError> {
    let options = TransformOptions::default();
    let srgb = ColorProfile::new_srgb();
    let transform = profile.create_transform_8bit(Layout::Rgba, &srgb, Layout::Rgba, options)?;
    // Some of all colours, dark to light.
    let steps = || (0..=255u8).step_by(17);
    let some: Vec<u8> =
        steps().flat_map(|r| steps().flat_map(move |g| steps().flat_map(move |b| [r, g, b, 255]))).collect();
    let mut after = vec![0; some.len()];
    transform.transform(&some, &mut after)?;
    if are_same(&some, &after) || picture.is_empty() {
        return Ok(());
    }
    let width = picture.width() as usize * 4;
    let mut before = vec![0; width];
    for row in picture.chunks_exact_mut(width) {
        before.copy_from_slice(row);
        transform.transform(&before, row)?;
    }
    Ok(())
}

fn convert_greys(profile: &ColorProfile, picture: &mut RgbaImage) -> Result<(), CmsError> {
    // Wrongly made: the profile isn't this picture's.
    if picture.pixels().any(|p| p[0] != p[1] || p[1] != p[2]) {
        return Ok(());
    }
    let options = TransformOptions::default();
    let srgb = ColorProfile::new_srgb();
    let transform = profile.create_transform_8bit(Layout::Gray, &srgb, Layout::Rgb, options)?;
    let greys: Vec<u8> = (0..=255).collect();
    let mut after = vec![0; 256 * 3];
    transform.transform(&greys, &mut after)?;
    let after: Vec<u8> = after.chunks_exact(3).map(|p| p[0]).collect();
    if !are_same(&greys, &after) {
        for pixel in picture.pixels_mut() {
            for grey in &mut pixel.0[..3] {
                *grey = after[*grey as usize];
            }
        }
    }
    Ok(())
}

fn are_same(before: &[u8], after: &[u8]) -> bool {
    before.iter().zip(after).all(|(a, b)| a.abs_diff(*b) <= SAME_COLOUR)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::{Path, PathBuf};

    use image::codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder};
    use image::{DynamicImage, ImageEncoder, Rgba};

    use super::*;

    pub fn display_p3() -> Vec<u8> {
        ColorProfile::new_display_p3().encode().unwrap()
    }

    /// (1, 0, 0) of Display P3 lies outside sRGB; this is sRGB's own red, written in it.
    pub const SRGB_RED_IN_P3: [u8; 4] = [234, 51, 35, 255];

    fn converted(profile: ColourProfile, pixel: [u8; 4]) -> [u8; 4] {
        let mut picture = RgbaImage::from_pixel(3, 2, Rgba(pixel));
        profile.convert_to_srgb(&mut picture);
        assert!(picture.pixels().all(|p| *p == *picture.get_pixel(0, 0)));
        picture.get_pixel(0, 0).0
    }

    pub fn is_near(a: [u8; 4], b: [u8; 4], by: u8) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= by)
    }

    /// Pictures of sRGB's red, written in Display P3 with a profile that says so: one of each kind of
    /// file that can be made here.
    pub fn wide_pictures(folder: &Path) -> Vec<PathBuf> {
        let red = RgbaImage::from_pixel(32, 24, Rgba(SRGB_RED_IN_P3));
        let opaque = DynamicImage::ImageRgba8(red.clone()).into_rgb8();
        let files: Vec<PathBuf> =
            ["a.jpg", "a.png", "a.webp", "a.heic"].iter().map(|name| folder.join(name)).collect();
        let file = |i: usize| std::fs::File::create(&files[i]).unwrap();
        let mut jpeg = JpegEncoder::new_with_quality(file(0), 95);
        jpeg.set_icc_profile(display_p3()).unwrap();
        opaque.write_with_encoder(jpeg).unwrap();
        let mut png = PngEncoder::new(file(1));
        png.set_icc_profile(display_p3()).unwrap();
        red.write_with_encoder(png).unwrap();
        let mut webp = WebPEncoder::new_lossless(file(2));
        webp.set_icc_profile(display_p3()).unwrap();
        red.write_with_encoder(webp).unwrap();
        let written = crate::heif::tests::write_with_profile(&red, &files[3], false, Some(display_p3()));
        if written.is_none() {
            eprintln!("no HEIC encoder here: skipped");
            return files[..3].to_vec();
        }
        files
    }

    #[test]
    fn wide_colours_become_srgb() {
        for profile in [ColourProfile::Icc(display_p3()), ColourProfile::DisplayP3] {
            let red = converted(profile.clone(), SRGB_RED_IN_P3);
            assert!(is_near(red, [255, 0, 0, 255], 4), "{profile:?}: {red:?}");
            // Greys stay, and so does how see-through a pixel is.
            assert!(is_near(converted(profile, [128, 128, 128, 77]), [128, 128, 128, 77], 1));
        }
        // sRGB's red in BT.2020 with sRGB's steps: (0.627, 0.069, 0.016) of the light.
        let red = converted(ColourProfile::Bt2020, [207, 74, 34, 255]);
        assert!(is_near(red, [255, 0, 0, 255], 8), "{red:?}");
    }

    #[test]
    fn grey_with_other_steps_becomes_srgb() {
        let grey = ColorProfile::new_gray_with_gamma(1.0).encode().unwrap();
        // A fifth of the light is 124 in sRGB.
        let light = converted(ColourProfile::Icc(grey), [51, 51, 51, 200]);
        assert!(is_near(light, [124, 124, 124, 200], 2), "{light:?}");
        // On a picture with colours, none of it is changed.
        let grey = ColorProfile::new_gray_with_gamma(1.0).encode().unwrap();
        let mut colourful = RgbaImage::from_pixel(3, 2, Rgba([51, 51, 51, 255]));
        colourful.put_pixel(2, 1, Rgba([200, 30, 90, 255]));
        let before = colourful.clone();
        ColourProfile::Icc(grey).convert_to_srgb(&mut colourful);
        assert_eq!(colourful, before);
    }

    #[test]
    fn what_needs_nothing_or_cant_be_used_changes_nothing() {
        let srgb = ColorProfile::new_srgb().encode().unwrap();
        let mut damaged = display_p3();
        damaged.truncate(200);
        for profile in [srgb, damaged, vec![], b"no profile".to_vec()] {
            for pixel in [[1, 2, 3, 4], [200, 30, 90, 255], [255, 0, 0, 0]] {
                assert_eq!(converted(ColourProfile::Icc(profile.clone()), pixel), pixel);
            }
        }
        ColourProfile::DisplayP3.convert_to_srgb(&mut RgbaImage::new(0, 0));
    }
}
