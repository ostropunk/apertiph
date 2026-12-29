//! A picture file with its quick edits, for a copy to give away.

use std::path::Path;

use image::RgbaImage;

use super::Edits;
use crate::decode::DecodedPicture;
use crate::library::{self, SavedEdits};
use crate::{decode, raw};

/// The picture in the file `path` with the edits that the library has. An error if the edits might not
/// hide what they were made to hide (the file has changed since, or they can't be read): then no copy
/// may be given away.
pub fn finished_image(path: &Path, saved_edits: &SavedEdits) -> Result<RgbaImage, String> {
    finished_image_decoded_by(path, saved_edits, decode::decode)
}

fn finished_image_decoded_by(
    path: &Path,
    saved_edits: &SavedEdits,
    decode_file: impl FnOnce(&Path) -> Result<DecodedPicture, String>,
) -> Result<RgbaImage, String> {
    let check_unchanged = || match saved_edits.were_made_on(&library::whole_file_fingerprint(path)) {
        true => Ok(()),
        false => Err(t!("edits.changed_since", name = crate::fsx::name_of(path))),
    };
    check_unchanged()?;
    let mut decoded = decode_file(path)?;
    if decoded.frames.len() != 1 {
        return Err(t!("edit.animated"));
    }
    let mut image = decoded.frames.remove(0).image;
    if let Some(colour_profile) = decoded.colour_profile {
        colour_profile.convert_to_srgb(&mut image);
    }
    let edits = Edits::from_saved(saved_edits, image.dimensions()).map_err(|e| e.to_string())?;
    let drawn_image = edits.draw_on(image).map_err(|e| e.to_string())?;
    // The file may have been replaced while it was read.
    check_unchanged()?;
    Ok(drawn_image)
}

/// The ending for a copy's name: a photo stays small as JPEG, a screenshot sharp as PNG.
pub fn copy_extension(path: &Path) -> &'static str {
    let is_photo =
        matches!(decode::format_name_of_file(path), Some("JPEG" | "HEIC" | "AVIF")) || raw::is_raw(path);
    if is_photo { "jpg" } else { "png" }
}

#[cfg(test)]
mod tests {
    use exif::{Field, In, Tag, Value};
    use image::{Rgba, imageops};

    use super::*;
    use crate::edits::{Colour, Cover, Edits, Item, PixelRect, Rect, save_new_copy};
    use crate::testutil::TempDir;

    fn exif_field(tag: Tag, value: Value) -> Field {
        Field { tag, ifd_num: In::PRIMARY, value }
    }

    fn saved_edits(edits: &Edits, path: &Path) -> SavedEdits {
        SavedEdits { svg: edits.to_svg(None), fingerprint: library::whole_file_fingerprint(path) }
    }

    /// A photo that its camera turned, with what its metadata could give away: the copy is cropped
    /// where it was seen to be, and has nothing but its pixels.
    #[test]
    fn a_copy_has_only_the_pixels_that_show() {
        let temp_dir = TempDir::new("finished");
        let (original_path, copy_path) =
            (temp_dir.path().join("photo.jpg"), temp_dir.path().join("copy.jpg"));
        // Stored on its side, to be shown turned right. The dark half, at the left here, is then at
        // the top.
        let stored_image = RgbaImage::from_fn(64, 48, |x, _| Rgba([if x < 32 { 20 } else { 230 }; 4]));
        let exif_fields = [
            exif_field(Tag::Orientation, Value::Short(vec![6])),
            exif_field(Tag::ImageDescription, Value::Ascii(vec![b"secret words".to_vec()])),
        ];
        decode::tests::write_jpeg_with_exif(&original_path, &stored_image, &exif_fields);
        let original_bytes = std::fs::read(&original_path).unwrap();
        assert!(original_bytes.windows(6).any(|window| window == b"secret"));

        let mut edits = Edits::new((48, 64));
        edits.crop = Some(PixelRect { x: 8, y: 40, w: 32, h: 16 });
        let cover = Cover::Solid(Colour::BLACK);
        edits.items = vec![Item::HiddenArea { area: Rect { x: 8.0, y: 40.0, w: 8.0, h: 16.0 }, cover }];
        save_new_copy(
            &finished_image(&original_path, &saved_edits(&edits, &original_path)).unwrap(),
            &copy_path,
        )
        .unwrap();
        assert!(std::fs::read(&original_path).unwrap() == original_bytes, "the original is as it was");
        assert!(save_new_copy(&stored_image, &copy_path).is_err(), "never over a file");

        let copy_bytes = std::fs::read(&copy_path).unwrap();
        for word in ["secret", "Exif", "http"] {
            assert!(!copy_bytes.windows(word.len()).any(|window| window == word.as_bytes()), "{word}");
        }
        assert_eq!(
            copy_bytes.windows(2).filter(|window| *window == [0xff, 0xd8]).count(),
            1,
            "one picture in it"
        );
        let copy_image = image::open(&copy_path).unwrap().into_rgb8();
        assert_eq!(copy_image.dimensions(), (32, 16));
        let do_all_match = |x: u32, matches: fn(u8) -> bool| {
            let part = imageops::crop_imm(&copy_image, x, 0, 6, 16).to_image();
            part.pixels().all(|pixel| matches(pixel[0]))
        };
        assert!(do_all_match(0, |value| value < 30), "covered");
        assert!(do_all_match(12, |value| value > 200), "from the light half");
    }

    #[test]
    fn edits_that_may_not_hide_any_more_give_nothing() {
        let temp_dir = TempDir::new("finished-not");
        let path = temp_dir.path().join("a.png");
        let write_picture = |brightness: u8, w: u32| {
            RgbaImage::from_pixel(w, 20, Rgba([brightness, brightness, brightness, 255])).save(&path).unwrap()
        };
        write_picture(1, 30);
        let mut edits = Edits::new((30, 20));
        edits.crop = Some(PixelRect { x: 0, y: 0, w: 10, h: 10 });
        let saved = saved_edits(&edits, &path);
        assert_eq!(finished_image(&path, &saved).unwrap().dimensions(), (10, 10));
        // The file was replaced by another picture as large.
        write_picture(200, 30);
        let error = finished_image(&path, &saved).unwrap_err();
        assert_eq!(error, t!("edits.changed_since", name = "a.png"));
        // By a larger one, though the edits were made anew by something that didn't look.
        write_picture(200, 40);
        assert!(finished_image(&path, &saved_edits(&edits, &path)).is_err());
        let broken_edits = SavedEdits { svg: "<svg/>".into(), ..saved_edits(&edits, &path) };
        assert!(finished_image(&path, &broken_edits).is_err());
    }

    /// The file is looked at before it is read and after: another picture may be in its place at either
    /// time, and the right one at the other.
    #[test]
    fn another_picture_while_it_is_read_gives_nothing() {
        let temp_dir = TempDir::new("finished-meanwhile");
        let path = temp_dir.path().join("a.png");
        let write_picture = |brightness: u8| {
            RgbaImage::from_pixel(30, 20, Rgba([brightness, brightness, brightness, 255]))
                .save(&path)
                .unwrap()
        };
        write_picture(1);
        let mut edits = Edits::new((30, 20));
        edits.crop = Some(PixelRect { x: 0, y: 0, w: 10, h: 10 });
        let saved = saved_edits(&edits, &path);
        let changed_error = Err(t!("edits.changed_since", name = "a.png"));

        let decode_after_replacing = |path: &Path| {
            write_picture(200);
            decode::decode(path)
        };
        assert_eq!(finished_image_decoded_by(&path, &saved, decode_after_replacing), changed_error);
        let decode_then_put_back = |path: &Path| {
            let decode_result = decode::decode(path);
            write_picture(1);
            decode_result
        };
        assert_eq!(finished_image_decoded_by(&path, &saved, decode_then_put_back), changed_error);
        write_picture(1);
        assert!(finished_image(&path, &saved).is_ok());
    }

    /// Both ends of the file are the same, and its size and date; only the middle isn't.
    #[test]
    fn a_new_middle_of_the_file_is_noticed() {
        let temp_dir = TempDir::new("finished-middle");
        let path = temp_dir.path().join("a.bmp");
        let mut image = RgbaImage::from_pixel(300, 300, Rgba([9, 9, 9, 255]));
        image.save(&path).unwrap();
        let original_metadata = std::fs::metadata(&path).unwrap();
        let mut edits = Edits::new((300, 300));
        edits.crop = Some(PixelRect { x: 0, y: 0, w: 10, h: 10 });
        let saved = saved_edits(&edits, &path);
        let older_saved = SavedEdits { fingerprint: library::fingerprint_now(&path), ..saved.clone() };

        // Copied and touched, it is still the same.
        let copy_path = temp_dir.path().join("b.bmp");
        std::fs::copy(&path, &copy_path).unwrap();
        let yesterday = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
        std::fs::File::open(&copy_path).unwrap().set_modified(yesterday).unwrap();
        std::fs::rename(&copy_path, &path).unwrap();
        for saved in [&saved, &older_saved] {
            assert!(finished_image(&path, saved).is_ok());
        }

        image.put_pixel(150, 150, Rgba([200, 0, 0, 255]));
        image.save(&path).unwrap();
        std::fs::File::open(&path).unwrap().set_modified(original_metadata.modified().unwrap()).unwrap();
        assert_eq!(library::fingerprint_now(&path), older_saved.fingerprint, "what the ends say");
        assert!(finished_image(&path, &saved).is_err());
        assert!(finished_image(&path, &older_saved).is_ok(), "kept before Apertiph looked at all of it");
    }
}
