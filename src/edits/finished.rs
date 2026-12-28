//! A picture file with its quick edits, for a copy to give away.

use std::path::Path;

use image::RgbaImage;

use super::Edits;
use crate::decode::Decoded;
use crate::library::{self, SavedEdits};
use crate::{decode, raw};

/// The picture in the file `path` with its kept edits. Err if they may not hide what they were made
/// to hide (the file is another now, or they can't be read): then nothing may be given away.
pub fn finished_picture(path: &Path, saved: &SavedEdits) -> Result<RgbaImage, String> {
    finished_with(path, saved, decode::decode)
}

fn finished_with(
    path: &Path,
    saved: &SavedEdits,
    read: impl FnOnce(&Path) -> Result<Decoded, String>,
) -> Result<RgbaImage, String> {
    let is_as_edited = || match saved.are_made_on(&library::whole_fingerprint_now(path)) {
        true => Ok(()),
        false => Err(t!("edits.changed_since", name = crate::fsx::name_of(path))),
    };
    is_as_edited()?;
    let mut decoded = read(path)?;
    if decoded.frames.len() != 1 {
        return Err(t!("edit.animated"));
    }
    let mut picture = decoded.frames.remove(0).image;
    if let Some(colours) = decoded.colours {
        colours.convert_to_srgb(&mut picture);
    }
    let edits = Edits::read(saved, picture.dimensions()).map_err(|e| e.to_string())?;
    let finished = edits.draw(picture).map_err(|e| e.to_string())?;
    // Nor was it replaced while it was read.
    is_as_edited()?;
    Ok(finished)
}

/// The ending for a copy's name: a photo stays small as JPEG, a screenshot sharp as PNG.
pub fn copy_ending(path: &Path) -> &'static str {
    let is_photo = matches!(decode::name_by_path(path), Some("JPEG" | "HEIC" | "AVIF")) || raw::is_raw(path);
    if is_photo { "jpg" } else { "png" }
}

#[cfg(test)]
mod tests {
    use exif::{Field, In, Tag, Value};
    use image::{Rgba, imageops};

    use super::*;
    use crate::edits::{Area, Colour, Cover, Edits, Item, Rect, save_new};
    use crate::testutil::TempDir;

    fn field(tag: Tag, value: Value) -> Field {
        Field { tag, ifd_num: In::PRIMARY, value }
    }

    fn kept(edits: &Edits, path: &Path) -> SavedEdits {
        SavedEdits { svg: edits.to_svg(None), fingerprint: library::whole_fingerprint_now(path) }
    }

    /// A photo that its camera turned, with what its metadata could give away: the copy is cropped
    /// where it was seen to be, and has nothing but its pixels.
    #[test]
    fn a_copy_has_only_the_pixels_that_show() {
        let d = TempDir::new("finished");
        let (from, to) = (d.path().join("photo.jpg"), d.path().join("copy.jpg"));
        // Stored lying, to be shown turned right: dark at the top then, which is the left here.
        let stored = RgbaImage::from_fn(64, 48, |x, _| Rgba([if x < 32 { 20 } else { 230 }; 4]));
        let fields = [
            field(Tag::Orientation, Value::Short(vec![6])),
            field(Tag::ImageDescription, Value::Ascii(vec![b"secret words".to_vec()])),
        ];
        decode::tests::jpeg_with_exif(&from, &stored, &fields);
        let before = std::fs::read(&from).unwrap();
        assert!(before.windows(6).any(|w| w == b"secret"));

        let mut edits = Edits::new((48, 64));
        edits.crop = Some(Area { x: 8, y: 40, w: 32, h: 16 });
        let cover = Cover::Solid(Colour::BLACK);
        edits.items = vec![Item::Hide { area: Rect { x: 8.0, y: 40.0, w: 8.0, h: 16.0 }, cover }];
        save_new(&finished_picture(&from, &kept(&edits, &from)).unwrap(), &to).unwrap();
        assert!(std::fs::read(&from).unwrap() == before, "the original is as it was");
        assert!(save_new(&stored, &to).is_err(), "never over a file");

        let bytes = std::fs::read(&to).unwrap();
        for word in ["secret", "Exif", "http"] {
            assert!(!bytes.windows(word.len()).any(|w| w == word.as_bytes()), "{word}");
        }
        assert_eq!(bytes.windows(2).filter(|w| *w == [0xff, 0xd8]).count(), 1, "one picture in it");
        let copy = image::open(&to).unwrap().into_rgb8();
        assert_eq!(copy.dimensions(), (32, 16));
        let is_all = |x: u32, test: fn(u8) -> bool| {
            let part = imageops::crop_imm(&copy, x, 0, 6, 16).to_image();
            part.pixels().all(|p| test(p[0]))
        };
        assert!(is_all(0, |v| v < 30), "covered");
        assert!(is_all(12, |v| v > 200), "from the light half");
    }

    #[test]
    fn edits_that_may_not_hide_any_more_give_nothing() {
        let d = TempDir::new("finished-not");
        let path = d.path().join("a.png");
        let picture = |v: u8, w: u32| RgbaImage::from_pixel(w, 20, Rgba([v, v, v, 255])).save(&path).unwrap();
        picture(1, 30);
        let mut edits = Edits::new((30, 20));
        edits.crop = Some(Area { x: 0, y: 0, w: 10, h: 10 });
        let saved = kept(&edits, &path);
        assert_eq!(finished_picture(&path, &saved).unwrap().dimensions(), (10, 10));
        // The file was replaced by another picture as large.
        picture(200, 30);
        let error = finished_picture(&path, &saved).unwrap_err();
        assert_eq!(error, t!("edits.changed_since", name = "a.png"));
        // By a larger one, though the edits were made anew by something that didn't look.
        picture(200, 40);
        assert!(finished_picture(&path, &kept(&edits, &path)).is_err());
        let broken = SavedEdits { svg: "<svg/>".into(), ..kept(&edits, &path) };
        assert!(finished_picture(&path, &broken).is_err());
    }

    /// The file is looked at before it is read and after: another picture may be in its place at either
    /// time, and the right one at the other.
    #[test]
    fn another_picture_while_it_is_read_gives_nothing() {
        let d = TempDir::new("finished-meanwhile");
        let path = d.path().join("a.png");
        let picture = |v: u8| RgbaImage::from_pixel(30, 20, Rgba([v, v, v, 255])).save(&path).unwrap();
        picture(1);
        let mut edits = Edits::new((30, 20));
        edits.crop = Some(Area { x: 0, y: 0, w: 10, h: 10 });
        let saved = kept(&edits, &path);
        let changed = Err(t!("edits.changed_since", name = "a.png"));

        let replaced_first = |path: &Path| {
            picture(200);
            decode::decode(path)
        };
        assert_eq!(finished_with(&path, &saved, replaced_first), changed);
        let put_back_after = |path: &Path| {
            let read = decode::decode(path);
            picture(1);
            read
        };
        assert_eq!(finished_with(&path, &saved, put_back_after), changed);
        picture(1);
        assert!(finished_picture(&path, &saved).is_ok());
    }

    /// Both ends of the file are the same, and its size and date; only the middle isn't.
    #[test]
    fn a_new_middle_of_the_file_is_noticed() {
        let d = TempDir::new("finished-middle");
        let path = d.path().join("a.bmp");
        let mut picture = RgbaImage::from_pixel(300, 300, Rgba([9, 9, 9, 255]));
        picture.save(&path).unwrap();
        let before = std::fs::metadata(&path).unwrap();
        let mut edits = Edits::new((300, 300));
        edits.crop = Some(Area { x: 0, y: 0, w: 10, h: 10 });
        let saved = kept(&edits, &path);
        let earlier = SavedEdits { fingerprint: library::fingerprint_now(&path), ..saved.clone() };

        // Copied and touched, it is still the same.
        let copy = d.path().join("b.bmp");
        std::fs::copy(&path, &copy).unwrap();
        let day_before = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
        std::fs::File::open(&copy).unwrap().set_modified(day_before).unwrap();
        std::fs::rename(&copy, &path).unwrap();
        for saved in [&saved, &earlier] {
            assert!(finished_picture(&path, saved).is_ok());
        }

        picture.put_pixel(150, 150, Rgba([200, 0, 0, 255]));
        picture.save(&path).unwrap();
        std::fs::File::open(&path).unwrap().set_modified(before.modified().unwrap()).unwrap();
        assert_eq!(library::fingerprint_now(&path), earlier.fingerprint, "what the ends say");
        assert!(finished_picture(&path, &saved).is_err());
        assert!(finished_picture(&path, &earlier).is_ok(), "kept before Apertiph looked at all of it");
    }
}
