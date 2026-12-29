//! A picture's quick edits next to it, as `IMG_1234.jpg.svg`: the drawing with a link to the
//! picture, which a browser or Inkscape opens. Written only when asked (the same setting as XMP
//! sidecars). Apertiph never reads them back: the library has the edits.
//!
//! The last line says that Apertiph wrote it, with a hash of the rest. So a file that the user or
//! another program made or changed is known, and is neither written over nor removed.

use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use md5::{Digest, Md5};

use super::Edits;
use crate::fsx::{self, name_of};
use crate::library::SavedEdits;

const SIGNATURE_START: &str = "<!-- Written by Apertiph, and left alone once it is changed. ";
/// The same, from when Apertiph was called Snaps.
const SNAPS_SIGNATURE_START: &str = "<!-- Written by Snaps, and left alone once it is changed. ";
const SIGNATURE_END: &str = " -->\n";

pub fn sidecar_path(picture: &Path) -> PathBuf {
    let mut name = picture.as_os_str().to_owned();
    name.push(".svg");
    PathBuf::from(name)
}

/// Writes the picture's edits to a file next to it. None: it has no edits, and the file that Apertiph
/// wrote there is removed. An error if there are edits to write, and a file is there that isn't as
/// Apertiph wrote it. (The caller holds [`fsx::lock_file_changes`].)
pub fn update_sidecar(picture: &Path, edits: Option<&SavedEdits>) -> io::Result<()> {
    let path = sidecar_path(picture);
    let old_bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return edits.map_or(Ok(()), |edits| write_linked_drawing(picture, &edits.svg, None));
        }
        Err(e) => return Err(e),
    };
    match edits {
        Some(edits) if unchanged_drawing(&old_bytes).is_some() => {
            write_linked_drawing(picture, &edits.svg, Some(&old_bytes))
        }
        Some(_) => Err(io::Error::other(t!("edits.sidecar_changed", name = name_of(&path)))),
        None if unchanged_drawing(&old_bytes).is_some() => std::fs::remove_file(&path),
        None => Ok(()),
    }
}

/// Call this once a picture and its sidecar have a new name: the link in the sidecar gets the
/// picture's new name. A sidecar that was changed since Apertiph wrote it stays as it is.
pub fn relink_sidecar(picture: &Path) -> io::Result<()> {
    let _change_lock = fsx::lock_file_changes();
    let old_bytes = std::fs::read(sidecar_path(picture))?;
    unchanged_drawing(&old_bytes).map_or(Ok(()), |svg| write_linked_drawing(picture, svg, Some(&old_bytes)))
}

/// Writes the drawing next to its picture, linked to it. Does nothing if the file there (`old_bytes`)
/// is the same already.
fn write_linked_drawing(picture: &Path, svg: &str, old_bytes: Option<&[u8]>) -> io::Result<()> {
    let link = picture.file_name().map(|file_name| glib::Uri::escape_bytes(file_name.as_bytes(), None));
    let svg = Edits::from_svg(svg).map_err(io::Error::other)?.to_svg(link.as_deref());
    let new_text = format!("{svg}{SIGNATURE_START}{}{SIGNATURE_END}", signature_hash(&svg));
    if old_bytes == Some(new_text.as_bytes()) {
        return Ok(());
    }
    fsx::write_atomic(&sidecar_path(picture), new_text.as_bytes())
}

/// Whether Apertiph wrote this file, also if it was changed since. (`photo.jpg.svg` can as well be a
/// drawing of the user's own.)
pub fn is_from_apertiph(sidecar: &Path) -> bool {
    std::fs::read(sidecar).is_ok_and(|bytes| {
        let text = String::from_utf8_lossy(&bytes);
        [SIGNATURE_START, SNAPS_SIGNATURE_START]
            .iter()
            .any(|signature_start| text.contains(signature_start.trim_end()))
    })
}

/// The drawing, if the file is as Apertiph wrote it.
fn unchanged_drawing(file_bytes: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(file_bytes).ok()?;
    let (svg, signature) =
        text.rsplit_once(SIGNATURE_START).or_else(|| text.rsplit_once(SNAPS_SIGNATURE_START))?;
    (signature.strip_suffix(SIGNATURE_END)? == signature_hash(svg)).then_some(svg)
}

fn signature_hash(svg: &str) -> String {
    Md5::digest(svg.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::{Colour, Cover, Item, Rect};
    use crate::testutil::TempDir;

    fn saved_edits(x: f64) -> SavedEdits {
        let mut edits = Edits::new((30, 20));
        let area = Rect { x, y: 0.0, w: 5.0, h: 5.0 };
        edits.items.push(Item::HiddenArea { area, cover: Cover::Solid(Colour::BLACK) });
        SavedEdits { svg: edits.to_svg(None), fingerprint: "x".into() }
    }

    #[test]
    fn written_changed_and_removed_with_the_edits() {
        let temp_dir = TempDir::new("svg-sidecar");
        let picture = temp_dir.path().join("å b:1.jpg");
        let sidecar_file = temp_dir.path().join("å b:1.jpg.svg");
        update_sidecar(&picture, None).unwrap();
        assert!(!sidecar_file.exists());
        for x in [1.0, 7.0] {
            update_sidecar(&picture, Some(&saved_edits(x))).unwrap();
            let text = std::fs::read_to_string(&sidecar_file).unwrap();
            assert!(text.contains(r#"href="%C3%A5%20b%3A1.jpg""#), "{text}");
            // The drawing is the same as in the library but for the link.
            assert_eq!(Edits::from_svg(&text).unwrap(), Edits::from_svg(&saved_edits(x).svg).unwrap());
        }
        update_sidecar(&picture, None).unwrap();
        assert!(!sidecar_file.exists());
    }

    #[test]
    fn a_sidecar_written_by_snaps_is_known() {
        let temp_dir = TempDir::new("svg-sidecar-snaps");
        let picture = temp_dir.path().join("a.jpg");
        let sidecar_file = sidecar_path(&picture);
        update_sidecar(&picture, Some(&saved_edits(1.0))).unwrap();
        let snaps_text =
            std::fs::read_to_string(&sidecar_file).unwrap().replace(SIGNATURE_START, SNAPS_SIGNATURE_START);
        assert!(snaps_text.contains("Written by Snaps"));
        std::fs::write(&sidecar_file, &snaps_text).unwrap();
        assert!(is_from_apertiph(&sidecar_file));
        update_sidecar(&picture, Some(&saved_edits(7.0))).unwrap();
        assert!(std::fs::read_to_string(&sidecar_file).unwrap().contains(SIGNATURE_START));
        std::fs::write(&sidecar_file, &snaps_text).unwrap();
        update_sidecar(&picture, None).unwrap();
        assert!(!sidecar_file.exists());
    }

    /// The user's own drawing, or one changed in another program.
    #[test]
    fn what_apertiph_did_not_write_is_left_alone() {
        let temp_dir = TempDir::new("svg-sidecar-other");
        let picture = temp_dir.path().join("a.jpg");
        let sidecar_file = sidecar_path(&picture);
        let assert_left_alone = |text: &str| {
            assert!(update_sidecar(&picture, Some(&saved_edits(7.0))).is_err());
            update_sidecar(&picture, None).unwrap();
            relink_sidecar(&picture).unwrap();
            assert_eq!(std::fs::read_to_string(&sidecar_file).unwrap(), text);
        };
        std::fs::write(&sidecar_file, "<svg>mine</svg>").unwrap();
        assert!(!is_from_apertiph(&sidecar_file));
        assert_left_alone("<svg>mine</svg>");

        std::fs::remove_file(&sidecar_file).unwrap();
        update_sidecar(&picture, Some(&saved_edits(1.0))).unwrap();
        let changed_text = std::fs::read_to_string(&sidecar_file).unwrap().replace("#000000", "#ffffff");
        std::fs::write(&sidecar_file, &changed_text).unwrap();
        assert!(is_from_apertiph(&sidecar_file));
        assert_left_alone(&changed_text);
    }
}
