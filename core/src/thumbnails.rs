//! Thumbnails in the freedesktop thumbnail cache (`~/.cache/thumbnails`), shared with file
//! managers and other viewers: Apertiph uses the thumbnails they made, and they use Apertiph's.
//! <https://specifications.freedesktop.org/thumbnail-spec/latest/>

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use image::RgbaImage;
use md5::{Digest, Md5};

use crate::decode;
use crate::edits::Edits;
use crate::library::SavedEdits;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    #[allow(dead_code)] // in the spec; Apertiph uses the bigger two
    Normal,
    Large,
    XLarge,
}

impl Size {
    pub fn pixels(self) -> u32 {
        match self {
            Size::Normal => 128,
            Size::Large => 256,
            Size::XLarge => 512,
        }
    }

    fn folder_name(self) -> &'static str {
        match self {
            Size::Normal => "normal",
            Size::Large => "large",
            Size::XLarge => "x-large",
        }
    }
}

const FAILED_FOLDER: &str = "fail/apertiph-1";

pub fn file_uri(path: &Path) -> Option<String> {
    glib::filename_to_uri(path, None).ok().map(|uri| uri.to_string())
}

fn thumbnail_file_name(uri: &str) -> String {
    let hash = Md5::digest(uri.as_bytes());
    let hex: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{hex}.png")
}

fn file_mtime(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    modified.duration_since(UNIX_EPOCH).ok().map(|since_epoch| since_epoch.as_secs())
}

pub struct Cache {
    folder: PathBuf,
}

impl Default for Cache {
    fn default() -> Self {
        Cache { folder: glib::user_cache_dir().join("thumbnails") }
    }
}

impl Cache {
    #[cfg(any(test, feature = "testing"))]
    pub fn in_folder(folder: PathBuf) -> Self {
        Cache { folder }
    }

    pub fn thumbnail_path(&self, uri: &str, size: Size) -> PathBuf {
        self.folder.join(size.folder_name()).join(thumbnail_file_name(uri))
    }

    /// Removes the thumbnails of `path` (all sizes, and a remembered failure). Needed when a picture
    /// changes twice within a second: the cache keeps dates in whole seconds, so the old thumbnail would
    /// seem up to date. The cache is shared, so other programs' thumbnails of it go too.
    pub fn remove_thumbnails(&self, path: &Path) {
        let Some(uri) = file_uri(path) else { return };
        for size in [Size::Normal, Size::Large, Size::XLarge] {
            let _ = std::fs::remove_file(self.thumbnail_path(&uri, size));
        }
        let _ = std::fs::remove_file(self.failure_path(&uri));
    }

    fn failure_path(&self, uri: &str) -> PathBuf {
        self.folder.join(FAILED_FOLDER).join(thumbnail_file_name(uri))
    }

    /// The thumbnail of `path`: from the cache if there is one that is up to date, else made now and
    /// stored. An error for a picture that can't be read; this is remembered, so it isn't tried again
    /// until the file changes.
    pub fn get_or_make(&self, path: &Path, size: Size) -> Result<RgbaImage, String> {
        let uri = file_uri(path).ok_or_else(|| t!("thumbs.not_local"))?;
        let mtime = file_mtime(path).ok_or_else(|| t!("thumbs.gone"))?;
        let cached_path = self.thumbnail_path(&uri, size);
        if is_up_to_date(&cached_path, &uri, mtime) {
            if let Ok(thumbnail) = image::open(&cached_path) {
                return Ok(thumbnail.into_rgba8());
            }
        }
        if is_up_to_date(&self.failure_path(&uri), &uri, mtime) {
            return Err(t!("thumbs.cant_read"));
        }
        match make(path, size) {
            Ok(thumbnail) => {
                let _ = write_thumbnail(&cached_path, &thumbnail, &uri, mtime);
                Ok(thumbnail)
            }
            Err(e) => {
                let _ = write_thumbnail(&self.failure_path(&uri), &RgbaImage::new(1, 1), &uri, mtime);
                Err(e)
            }
        }
    }
}

/// Whether the thumbnail file is for this picture as it was last changed.
fn is_up_to_date(thumbnail_path: &Path, uri: &str, mtime: u64) -> bool {
    let Ok(file) = File::open(thumbnail_path) else { return false };
    let Ok(reader) = png::Decoder::new(BufReader::new(file)).read_info() else { return false };
    let info = reader.info();
    let text_of = |key: &str| {
        info.uncompressed_latin1_text
            .iter()
            .find(|chunk| chunk.keyword == key)
            .map(|chunk| chunk.text.clone())
            .or_else(|| {
                info.utf8_text
                    .iter()
                    .find(|chunk| chunk.keyword == key)
                    .and_then(|chunk| chunk.get_text().ok())
            })
    };
    text_of("Thumb::URI").as_deref() == Some(uri)
        && text_of("Thumb::MTime").and_then(|seconds| seconds.parse().ok()) == Some(mtime)
}

/// Decodes the picture and shrinks it to `size`. A smaller picture isn't enlarged.
pub fn make(path: &Path, size: Size) -> Result<RgbaImage, String> {
    Ok(shrink(decode::decode_first_frame(path)?.0, size))
}

/// Makes the thumbnail of a picture with its quick edits. It is made anew each time and isn't put in the
/// cache, because other programs would show it for the file, which doesn't have the edits. Edits that
/// can't be used are left out, as in the viewer.
pub fn make_with_edits(path: &Path, edits: &SavedEdits, size: Size) -> Result<RgbaImage, String> {
    let image = decode::decode_first_frame(path)?.0;
    let edited_image = match Edits::from_saved(edits, image.dimensions()) {
        Ok(edits) => edits.draw_on(image).map_err(|e| e.to_string())?,
        Err(_) => image,
    };
    Ok(shrink(edited_image, size))
}

fn shrink(image: RgbaImage, size: Size) -> RgbaImage {
    let (w, h) = image.dimensions();
    let max_side = size.pixels();
    if w <= max_side && h <= max_side {
        return image;
    }
    let scale = max_side as f64 / w.max(h) as f64;
    let (thumbnail_w, thumbnail_h) =
        (((w as f64 * scale).round() as u32).max(1), ((h as f64 * scale).round() as u32).max(1));
    image::imageops::thumbnail(&image, thumbnail_w, thumbnail_h)
}

/// Writes a thumbnail the way the spec asks: PNG with the picture's URI and date, readable only
/// by the user. The file is replaced in one step.
fn write_thumbnail(path: &Path, thumbnail: &RgbaImage, uri: &str, mtime: u64) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let folder = path.parent().expect("a folder");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
    let mut png_bytes = vec![];
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, thumbnail.width(), thumbnail.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let add_text = |encoder: &mut png::Encoder<_>, key: &str, value: &str| {
            encoder.add_text_chunk(key.into(), value.into())
        };
        add_text(&mut encoder, "Thumb::URI", uri).map_err(std::io::Error::other)?;
        add_text(&mut encoder, "Thumb::MTime", &mtime.to_string()).map_err(std::io::Error::other)?;
        add_text(&mut encoder, "Software", "Apertiph").map_err(std::io::Error::other)?;
        let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
        writer.write_image_data(thumbnail.as_raw()).map_err(std::io::Error::other)?;
        writer.finish().map_err(std::io::Error::other)?;
    }
    crate::fsx::write_atomic_with_mode(path, &png_bytes, 0o600)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use image::Rgba;

    #[test]
    fn name_follows_the_spec() {
        // The spec's own example.
        assert_eq!(
            thumbnail_file_name("file:///home/jens/photos/me.png"),
            "c6ee772d9e49320e97ec29a7eb5b1697.png"
        );
        assert_eq!(file_uri(Path::new("/tmp/a b.png")).unwrap(), "file:///tmp/a%20b.png");
    }

    #[test]
    fn made_once_then_reused() {
        let temp_dir = TempDir::new("thumbs");
        let cache = Cache::in_folder(temp_dir.path().join("cache"));
        let picture_path = temp_dir.path().join("big.png");
        RgbaImage::from_pixel(1000, 500, Rgba([200, 10, 10, 255])).save(&picture_path).unwrap();

        let thumbnail = cache.get_or_make(&picture_path, Size::Large).unwrap();
        assert_eq!(thumbnail.dimensions(), (256, 128));
        let stored_path = cache.thumbnail_path(&file_uri(&picture_path).unwrap(), Size::Large);
        assert!(stored_path.exists());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&stored_path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(is_up_to_date(
            &stored_path,
            &file_uri(&picture_path).unwrap(),
            file_mtime(&picture_path).unwrap()
        ));

        // Reused: a marked copy proves the cached file is what comes back.
        let mut marked_thumbnail = thumbnail.clone();
        marked_thumbnail.put_pixel(0, 0, Rgba([1, 2, 3, 255]));
        write_thumbnail(
            &stored_path,
            &marked_thumbnail,
            &file_uri(&picture_path).unwrap(),
            file_mtime(&picture_path).unwrap(),
        )
        .unwrap();
        assert_eq!(
            cache.get_or_make(&picture_path, Size::Large).unwrap().get_pixel(0, 0),
            &Rgba([1, 2, 3, 255])
        );

        // The picture changes: made again.
        let file = File::options().write(true).open(&picture_path).unwrap();
        file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
        assert_ne!(
            cache.get_or_make(&picture_path, Size::Large).unwrap().get_pixel(0, 0),
            &Rgba([1, 2, 3, 255])
        );
    }

    #[test]
    fn small_pictures_are_not_enlarged() {
        let temp_dir = TempDir::new("thumbs-small");
        let picture_path = temp_dir.path().join("small.png");
        RgbaImage::new(40, 30).save(&picture_path).unwrap();
        assert_eq!(make(&picture_path, Size::Large).unwrap().dimensions(), (40, 30));
    }

    #[test]
    fn failures_are_remembered() {
        let temp_dir = TempDir::new("thumbs-fail");
        let cache = Cache::in_folder(temp_dir.path().join("cache"));
        let picture_path = temp_dir.path().join("broken.png");
        std::fs::write(&picture_path, b"nope").unwrap();
        assert!(cache.get_or_make(&picture_path, Size::Large).is_err());
        assert!(cache.failure_path(&file_uri(&picture_path).unwrap()).exists());
        assert!(cache.get_or_make(&picture_path, Size::Large).is_err());
        assert!(cache.get_or_make(&temp_dir.path().join("missing.png"), Size::Large).is_err());
    }
}
