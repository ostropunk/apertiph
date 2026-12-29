//! Thumbnails in the freedesktop thumbnail cache (`~/.cache/thumbnails`), shared with file
//! managers and other viewers: what they made, Apertiph reuses, and the other way round.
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

    fn dir(self) -> &'static str {
        match self {
            Size::Normal => "normal",
            Size::Large => "large",
            Size::XLarge => "x-large",
        }
    }
}

const FAIL_DIR: &str = "fail/apertiph-1";

pub fn uri(path: &Path) -> Option<String> {
    glib::filename_to_uri(path, None).ok().map(|u| u.to_string())
}

fn file_name(uri: &str) -> String {
    let hash = Md5::digest(uri.as_bytes());
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    format!("{hex}.png")
}

fn mtime(path: &Path) -> Option<u64> {
    let m = std::fs::metadata(path).ok()?.modified().ok()?;
    m.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

pub struct Cache {
    root: PathBuf,
}

impl Default for Cache {
    fn default() -> Self {
        Cache { root: glib::user_cache_dir().join("thumbnails") }
    }
}

impl Cache {
    #[cfg(any(test, feature = "testing"))]
    pub fn at(root: PathBuf) -> Self {
        Cache { root }
    }

    pub fn path_for(&self, uri: &str, size: Size) -> PathBuf {
        self.root.join(size.dir()).join(file_name(uri))
    }

    /// Drops what the cache has for `path` (all sizes, and a failure), for a picture that changed
    /// within the second its thumbnail is dated by. Everyone's thumbnails, not only Apertiph's.
    pub fn forget(&self, path: &Path) {
        let Some(uri) = uri(path) else { return };
        for size in [Size::Normal, Size::Large, Size::XLarge] {
            let _ = std::fs::remove_file(self.path_for(&uri, size));
        }
        let _ = std::fs::remove_file(self.fail_path(&uri));
    }

    fn fail_path(&self, uri: &str) -> PathBuf {
        self.root.join(FAIL_DIR).join(file_name(uri))
    }

    /// The thumbnail of `path`: from the cache if it is there and still fits the file, else made
    /// now and stored. An error for a picture that can't be read (remembered, so it isn't tried
    /// again until the file changes).
    pub fn get(&self, path: &Path, size: Size) -> Result<RgbaImage, String> {
        let uri = uri(path).ok_or_else(|| t!("thumbs.not_local"))?;
        let mtime = mtime(path).ok_or_else(|| t!("thumbs.gone"))?;
        let cached = self.path_for(&uri, size);
        if is_valid(&cached, &uri, mtime) {
            if let Ok(img) = image::open(&cached) {
                return Ok(img.into_rgba8());
            }
        }
        if is_valid(&self.fail_path(&uri), &uri, mtime) {
            return Err(t!("thumbs.cant_read"));
        }
        match make(path, size) {
            Ok(img) => {
                let _ = write(&cached, &img, &uri, mtime);
                Ok(img)
            }
            Err(e) => {
                let _ = write(&self.fail_path(&uri), &RgbaImage::new(1, 1), &uri, mtime);
                Err(e)
            }
        }
    }
}

/// A thumbnail file that names this picture and its current date.
fn is_valid(thumb: &Path, uri: &str, mtime: u64) -> bool {
    let Ok(f) = File::open(thumb) else { return false };
    let Ok(reader) = png::Decoder::new(BufReader::new(f)).read_info() else { return false };
    let info = reader.info();
    let get = |key: &str| {
        info.uncompressed_latin1_text
            .iter()
            .find(|t| t.keyword == key)
            .map(|t| t.text.clone())
            .or_else(|| info.utf8_text.iter().find(|t| t.keyword == key).and_then(|t| t.get_text().ok()))
    };
    get("Thumb::URI").as_deref() == Some(uri)
        && get("Thumb::MTime").and_then(|m| m.parse().ok()) == Some(mtime)
}

/// Decodes the picture and shrinks it to fit `size` (never enlarged).
pub fn make(path: &Path, size: Size) -> Result<RgbaImage, String> {
    Ok(shrink(decode::decode_first(path)?.0, size))
}

/// The thumbnail of a picture with its quick edits. Made anew each time, and not put in the cache:
/// other programs show the picture's file by that. Edits that can't be used are left out, as in the
/// viewer.
pub fn with_edits(path: &Path, edits: &SavedEdits, size: Size) -> Result<RgbaImage, String> {
    let picture = decode::decode_first(path)?.0;
    let finished = match Edits::read(edits, picture.dimensions()) {
        Ok(edits) => edits.draw(picture).map_err(|e| e.to_string())?,
        Err(_) => picture,
    };
    Ok(shrink(finished, size))
}

fn shrink(img: RgbaImage, size: Size) -> RgbaImage {
    let (w, h) = img.dimensions();
    let max = size.pixels();
    if w <= max && h <= max {
        return img;
    }
    let s = max as f64 / w.max(h) as f64;
    let (tw, th) = (((w as f64 * s).round() as u32).max(1), ((h as f64 * s).round() as u32).max(1));
    image::imageops::thumbnail(&img, tw, th)
}

/// Writes a thumbnail the way the spec asks: PNG with the picture's URI and date, readable only
/// by the user, put in place in one step.
fn write(dest: &Path, img: &RgbaImage, uri: &str, mtime: u64) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = dest.parent().expect("a folder");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let mut png_bytes = vec![];
    {
        let mut enc = png::Encoder::new(&mut png_bytes, img.width(), img.height());
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let text = |e: &mut png::Encoder<_>, k: &str, v: &str| e.add_text_chunk(k.into(), v.into());
        text(&mut enc, "Thumb::URI", uri).map_err(std::io::Error::other)?;
        text(&mut enc, "Thumb::MTime", &mtime.to_string()).map_err(std::io::Error::other)?;
        text(&mut enc, "Software", "Apertiph").map_err(std::io::Error::other)?;
        let mut w = enc.write_header().map_err(std::io::Error::other)?;
        w.write_image_data(img.as_raw()).map_err(std::io::Error::other)?;
        w.finish().map_err(std::io::Error::other)?;
    }
    crate::fsx::write_atomic(dest, &png_bytes, Some(0o600))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use image::Rgba;

    #[test]
    fn name_follows_the_spec() {
        // The spec's own example.
        assert_eq!(file_name("file:///home/jens/photos/me.png"), "c6ee772d9e49320e97ec29a7eb5b1697.png");
        assert_eq!(uri(Path::new("/tmp/a b.png")).unwrap(), "file:///tmp/a%20b.png");
    }

    #[test]
    fn made_once_then_reused() {
        let d = TempDir::new("thumbs");
        let cache = Cache::at(d.path().join("cache"));
        let pic = d.path().join("big.png");
        RgbaImage::from_pixel(1000, 500, Rgba([200, 10, 10, 255])).save(&pic).unwrap();

        let t = cache.get(&pic, Size::Large).unwrap();
        assert_eq!(t.dimensions(), (256, 128));
        let stored = cache.path_for(&uri(&pic).unwrap(), Size::Large);
        assert!(stored.exists());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&stored).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(is_valid(&stored, &uri(&pic).unwrap(), mtime(&pic).unwrap()));

        // Reused: a marked copy proves the cached file is what comes back.
        let mut marked = t.clone();
        marked.put_pixel(0, 0, Rgba([1, 2, 3, 255]));
        write(&stored, &marked, &uri(&pic).unwrap(), mtime(&pic).unwrap()).unwrap();
        assert_eq!(cache.get(&pic, Size::Large).unwrap().get_pixel(0, 0), &Rgba([1, 2, 3, 255]));

        // The picture changes: made again.
        let f = File::options().write(true).open(&pic).unwrap();
        f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
        assert_ne!(cache.get(&pic, Size::Large).unwrap().get_pixel(0, 0), &Rgba([1, 2, 3, 255]));
    }

    #[test]
    fn small_pictures_are_not_enlarged() {
        let d = TempDir::new("thumbs-small");
        let pic = d.path().join("small.png");
        RgbaImage::new(40, 30).save(&pic).unwrap();
        assert_eq!(make(&pic, Size::Large).unwrap().dimensions(), (40, 30));
    }

    #[test]
    fn failures_are_remembered() {
        let d = TempDir::new("thumbs-fail");
        let cache = Cache::at(d.path().join("cache"));
        let pic = d.path().join("broken.png");
        std::fs::write(&pic, b"nope").unwrap();
        assert!(cache.get(&pic, Size::Large).is_err());
        assert!(cache.fail_path(&uri(&pic).unwrap()).exists());
        assert!(cache.get(&pic, Size::Large).is_err());
        assert!(cache.get(&d.path().join("missing.png"), Size::Large).is_err());
    }
}
