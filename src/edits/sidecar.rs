//! A picture's quick edits next to it, as `IMG_1234.jpg.svg`: the drawing with a link to the
//! picture, which a browser or Inkscape opens. Written only when asked (the same setting as XMP
//! sidecars). Apertiph never reads them back: the library has the edits.
//!
//! The last line says that Apertiph wrote it, with a hash of the rest. So a file that the user or
//! another program made or changed is known, and is neither written over nor removed.

use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use gtk::glib;
use md5::{Digest, Md5};

use super::Edits;
use crate::fsx::{self, name_of};
use crate::library::SavedEdits;

const SIGNED: &str = "<!-- Written by Apertiph, and left alone once it is changed. ";
/// The same, from when Apertiph was called Snaps.
const SIGNED_BEFORE: &str = "<!-- Written by Snaps, and left alone once it is changed. ";
const END: &str = " -->\n";

pub fn sidecar(picture: &Path) -> PathBuf {
    let mut name = picture.as_os_str().to_owned();
    name.push(".svg");
    PathBuf::from(name)
}

/// Writes the picture's edits next to it; None: it has none, and what Apertiph wrote there goes. An
/// error if a file is there that isn't as Apertiph wrote it. (The caller holds [`fsx::change_files`].)
pub fn write_sidecar(picture: &Path, edits: Option<&SavedEdits>) -> io::Result<()> {
    let path = sidecar(picture);
    let old = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return edits.map_or(Ok(()), |edits| write_linked(picture, &edits.svg, None));
        }
        Err(e) => return Err(e),
    };
    match edits {
        Some(edits) if as_written(&old).is_some() => write_linked(picture, &edits.svg, Some(&old)),
        Some(_) => Err(io::Error::other(t!("edits.sidecar_changed", name = name_of(&path)))),
        None if as_written(&old).is_some() => std::fs::remove_file(&path),
        None => Ok(()),
    }
}

/// The picture has another name now, and its sidecar with it: the link in that follows. One that
/// was changed since Apertiph wrote it stays as it is.
pub fn relink_sidecar(picture: &Path) -> io::Result<()> {
    let _alone = fsx::change_files();
    let old = std::fs::read(sidecar(picture))?;
    as_written(&old).map_or(Ok(()), |svg| write_linked(picture, svg, Some(&old)))
}

/// Writes the drawing next to its picture, unless that is what is there (`old`).
fn write_linked(picture: &Path, svg: &str, old: Option<&[u8]>) -> io::Result<()> {
    let link = picture.file_name().map(|n| glib::Uri::escape_bytes(n.as_bytes(), None));
    let svg = Edits::from_svg(svg).map_err(io::Error::other)?.to_svg(link.as_deref());
    let new = format!("{svg}{SIGNED}{}{END}", hash(&svg));
    if old == Some(new.as_bytes()) {
        return Ok(());
    }
    fsx::write_atomic(&sidecar(picture), new.as_bytes(), None)
}

/// Whether Apertiph wrote this file, also if it was changed since. (`photo.jpg.svg` can as well be a
/// drawing of the user's own.)
pub fn is_from_apertiph(sidecar: &Path) -> bool {
    std::fs::read(sidecar).is_ok_and(|bytes| {
        let text = String::from_utf8_lossy(&bytes);
        [SIGNED, SIGNED_BEFORE].iter().any(|signed| text.contains(signed.trim_end()))
    })
}

/// The drawing, if the file is as Apertiph wrote it.
fn as_written(file: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(file).ok()?;
    let (svg, signature) = text.rsplit_once(SIGNED).or_else(|| text.rsplit_once(SIGNED_BEFORE))?;
    (signature.strip_suffix(END)? == hash(svg)).then_some(svg)
}

fn hash(svg: &str) -> String {
    Md5::digest(svg.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::{Colour, Cover, Item, Rect};
    use crate::testutil::TempDir;

    fn edits(x: f64) -> SavedEdits {
        let mut edits = Edits::new((30, 20));
        let area = Rect { x, y: 0.0, w: 5.0, h: 5.0 };
        edits.items.push(Item::Hide { area, cover: Cover::Solid(Colour::BLACK) });
        SavedEdits { svg: edits.to_svg(None), fingerprint: "x".into() }
    }

    #[test]
    fn written_changed_and_removed_with_the_edits() {
        let d = TempDir::new("svg-sidecar");
        let picture = d.path().join("å b:1.jpg");
        let file = d.path().join("å b:1.jpg.svg");
        write_sidecar(&picture, None).unwrap();
        assert!(!file.exists());
        for x in [1.0, 7.0] {
            write_sidecar(&picture, Some(&edits(x))).unwrap();
            let text = std::fs::read_to_string(&file).unwrap();
            assert!(text.contains(r#"href="%C3%A5%20b%3A1.jpg""#), "{text}");
            // The drawing is the same as in the library but for the link.
            assert_eq!(Edits::from_svg(&text).unwrap(), Edits::from_svg(&edits(x).svg).unwrap());
        }
        write_sidecar(&picture, None).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn one_from_when_apertiph_was_snaps_is_known() {
        let d = TempDir::new("svg-sidecar-snaps");
        let picture = d.path().join("a.jpg");
        let file = sidecar(&picture);
        write_sidecar(&picture, Some(&edits(1.0))).unwrap();
        let by_snaps = std::fs::read_to_string(&file).unwrap().replace(SIGNED, SIGNED_BEFORE);
        assert!(by_snaps.contains("Written by Snaps"));
        std::fs::write(&file, &by_snaps).unwrap();
        assert!(is_from_apertiph(&file));
        write_sidecar(&picture, Some(&edits(7.0))).unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains(SIGNED));
        std::fs::write(&file, &by_snaps).unwrap();
        write_sidecar(&picture, None).unwrap();
        assert!(!file.exists());
    }

    /// The user's own drawing, or one changed in another program.
    #[test]
    fn what_apertiph_did_not_write_is_left_alone() {
        let d = TempDir::new("svg-sidecar-other");
        let picture = d.path().join("a.jpg");
        let file = sidecar(&picture);
        let is_left = |text: &str| {
            assert!(write_sidecar(&picture, Some(&edits(7.0))).is_err());
            write_sidecar(&picture, None).unwrap();
            relink_sidecar(&picture).unwrap();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        };
        std::fs::write(&file, "<svg>mine</svg>").unwrap();
        assert!(!is_from_apertiph(&file));
        is_left("<svg>mine</svg>");

        std::fs::remove_file(&file).unwrap();
        write_sidecar(&picture, Some(&edits(1.0))).unwrap();
        let changed = std::fs::read_to_string(&file).unwrap().replace("#000000", "#ffffff");
        std::fs::write(&file, &changed).unwrap();
        assert!(is_from_apertiph(&file));
        is_left(&changed);
    }
}
