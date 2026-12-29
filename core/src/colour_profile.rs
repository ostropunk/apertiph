//! Colour profiles: which colours a picture's numbers stand for. A camera or phone that records more
//! colours than sRGB says so in a profile in the file. A copy of only the pixels has no profile, and
//! programs then take its numbers to be sRGB, so they are converted to sRGB. No GTK here.

use image::RgbaImage;
use moxcms::{CmsError, ColorProfile, DataColorSpace, Layout, TransformOptions};

/// What a picture file says of its colours.
#[derive(Clone, Debug, PartialEq)]
pub enum ColourProfile {
    /// An ICC profile, as it is in the file.
    Icc(Vec<u8>),
    /// The colours of a modern screen (phones use it), with sRGB's tone curve from dark to light.
    DisplayP3,
    /// The colours of new televisions, with sRGB's tone curve.
    Bt2020,
}

/// A profile that changes no colour by more than this (of 255) counts as sRGB itself. There are many
/// versions of the sRGB profile, with small differences.
const MAX_UNSEEN_DIFFERENCE: u8 = 2;

impl ColourProfile {
    /// Converts `picture`, which has this profile, to sRGB. A profile that can't be used (damaged, or for
    /// another kind of colours than the picture's) changes nothing, as on the screen.
    pub fn convert_to_srgb(&self, image: &mut RgbaImage) {
        let conversion_result = self.parse().and_then(|profile| match profile.color_space {
            DataColorSpace::Rgb => convert_colours(&profile, image),
            DataColorSpace::Gray => convert_greys(&profile, image),
            // The profile of a CMYK photo, whose pixels were made RGB when it was read.
            _ => Ok(()),
        });
        if let Err(e) = conversion_result {
            glib::g_warning!("apertiph", "a picture's colour profile can't be used: {e}");
        }
    }

    fn parse(&self) -> Result<ColorProfile, CmsError> {
        let with_srgb_tone_curve = |mut profile: ColorProfile| {
            let srgb = ColorProfile::new_srgb();
            (profile.red_trc, profile.green_trc, profile.blue_trc) =
                (srgb.red_trc, srgb.green_trc, srgb.blue_trc);
            profile.cicp = None;
            profile
        };
        match self {
            Self::Icc(bytes) => ColorProfile::new_from_slice(bytes),
            Self::DisplayP3 => Ok(with_srgb_tone_curve(ColorProfile::new_display_p3())),
            Self::Bt2020 => Ok(with_srgb_tone_curve(ColorProfile::new_bt2020())),
        }
    }
}

fn convert_colours(profile: &ColorProfile, image: &mut RgbaImage) -> Result<(), CmsError> {
    let options = TransformOptions::default();
    let srgb = ColorProfile::new_srgb();
    let transform = profile.create_transform_8bit(Layout::Rgba, &srgb, Layout::Rgba, options)?;
    // Samples of all colours, to see whether the profile changes any.
    let channel_values = || (0..=255u8).step_by(17);
    let samples: Vec<u8> = channel_values()
        .flat_map(|r| channel_values().flat_map(move |g| channel_values().flat_map(move |b| [r, g, b, 255])))
        .collect();
    let mut converted_samples = vec![0; samples.len()];
    transform.transform(&samples, &mut converted_samples)?;
    if are_nearly_same(&samples, &converted_samples) || image.is_empty() {
        return Ok(());
    }
    let row_bytes = image.width() as usize * 4;
    let mut row_before = vec![0; row_bytes];
    for row in image.chunks_exact_mut(row_bytes) {
        row_before.copy_from_slice(row);
        transform.transform(&row_before, row)?;
    }
    Ok(())
}

fn convert_greys(profile: &ColorProfile, image: &mut RgbaImage) -> Result<(), CmsError> {
    // A picture with colours can't have a grey profile: the file is wrong, so it isn't used.
    if image.pixels().any(|pixel| pixel[0] != pixel[1] || pixel[1] != pixel[2]) {
        return Ok(());
    }
    let options = TransformOptions::default();
    let srgb = ColorProfile::new_srgb();
    let transform = profile.create_transform_8bit(Layout::Gray, &srgb, Layout::Rgb, options)?;
    let greys: Vec<u8> = (0..=255).collect();
    let mut srgb_pixels = vec![0; 256 * 3];
    transform.transform(&greys, &mut srgb_pixels)?;
    let srgb_greys: Vec<u8> = srgb_pixels.chunks_exact(3).map(|pixel| pixel[0]).collect();
    if !are_nearly_same(&greys, &srgb_greys) {
        for pixel in image.pixels_mut() {
            for grey in &mut pixel.0[..3] {
                *grey = srgb_greys[*grey as usize];
            }
        }
    }
    Ok(())
}

fn are_nearly_same(before: &[u8], after: &[u8]) -> bool {
    before.iter().zip(after).all(|(old, new)| old.abs_diff(*new) <= MAX_UNSEEN_DIFFERENCE)
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;
    use crate::testutil::{SRGB_RED_IN_P3, are_colours_near, display_p3_profile};

    fn converted(profile: ColourProfile, pixel: [u8; 4]) -> [u8; 4] {
        let mut image = RgbaImage::from_pixel(3, 2, Rgba(pixel));
        profile.convert_to_srgb(&mut image);
        assert!(image.pixels().all(|pixel| *pixel == *image.get_pixel(0, 0)));
        image.get_pixel(0, 0).0
    }

    #[test]
    fn wide_colours_become_srgb() {
        for profile in [ColourProfile::Icc(display_p3_profile()), ColourProfile::DisplayP3] {
            let red = converted(profile.clone(), SRGB_RED_IN_P3);
            assert!(are_colours_near(red, [255, 0, 0, 255], 4), "{profile:?}: {red:?}");
            // Greys stay as they are, and so does the alpha.
            assert!(are_colours_near(converted(profile, [128, 128, 128, 77]), [128, 128, 128, 77], 1));
        }
        // sRGB's red in BT.2020 with sRGB's tone curve: (0.627, 0.069, 0.016) in linear light.
        let red = converted(ColourProfile::Bt2020, [207, 74, 34, 255]);
        assert!(are_colours_near(red, [255, 0, 0, 255], 8), "{red:?}");
    }

    #[test]
    fn grey_with_another_tone_curve_becomes_srgb() {
        let grey_profile = ColorProfile::new_gray_with_gamma(1.0).encode().unwrap();
        // A fifth of the light is 124 in sRGB.
        let converted_grey = converted(ColourProfile::Icc(grey_profile), [51, 51, 51, 200]);
        assert!(are_colours_near(converted_grey, [124, 124, 124, 200], 2), "{converted_grey:?}");
        // On a picture with colours, none of it is changed.
        let grey_profile = ColorProfile::new_gray_with_gamma(1.0).encode().unwrap();
        let mut colourful_image = RgbaImage::from_pixel(3, 2, Rgba([51, 51, 51, 255]));
        colourful_image.put_pixel(2, 1, Rgba([200, 30, 90, 255]));
        let before = colourful_image.clone();
        ColourProfile::Icc(grey_profile).convert_to_srgb(&mut colourful_image);
        assert_eq!(colourful_image, before);
    }

    #[test]
    fn what_needs_nothing_or_cant_be_used_changes_nothing() {
        let srgb = ColorProfile::new_srgb().encode().unwrap();
        let mut damaged = display_p3_profile();
        damaged.truncate(200);
        for profile_data in [srgb, damaged, vec![], b"no profile".to_vec()] {
            for pixel in [[1, 2, 3, 4], [200, 30, 90, 255], [255, 0, 0, 0]] {
                assert_eq!(converted(ColourProfile::Icc(profile_data.clone()), pixel), pixel);
            }
        }
        ColourProfile::DisplayP3.convert_to_srgb(&mut RgbaImage::new(0, 0));
    }
}
