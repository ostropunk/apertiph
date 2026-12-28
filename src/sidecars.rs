//! The files that belong to a picture and lie next to it: the XMP sidecar, whoever wrote it, and
//! the quick edits' SVG, if Apertiph did. They go where their picture goes. No GTK here.

use std::io;
use std::path::{Path, PathBuf};

use crate::fsx::{self, Moved};
use crate::{edits, xmp};

/// Those that the picture has.
pub fn of(picture: &Path) -> Vec<PathBuf> {
    places(picture, picture).into_iter().map(|(from, _)| from).collect()
}

/// Each that the picture `from` has, and where it belongs when the picture is `to`.
fn places(from: &Path, to: &Path) -> Vec<(PathBuf, PathBuf)> {
    let marks = (xmp::sidecar(from), xmp::sidecar(to));
    let drawing = (edits::sidecar(from), edits::sidecar(to));
    let mut places = vec![];
    if marks.0.is_file() {
        places.push(marks);
    }
    if drawing.0.is_file() && edits::is_from_apertiph(&drawing.0) {
        places.push(drawing);
    }
    places
}

/// Moves a picture (see [`fsx::move_file`]), its sidecars with it. An error means that nothing
/// changed; so does another sidecar that has the new name.
pub fn move_picture(from: &Path, to: &Path) -> io::Result<Moved> {
    // The sidecars are copied first and their originals go last: stopped in the middle, or with a
    // picture that can't go, there is one too many.
    let copied = Copied::make(from, to)?;
    let moved = fsx::move_file(from, to);
    match &moved {
        Ok(Moved::Whole) => copied.remove_originals(),
        Ok(Moved::OriginalStays(_)) => {}
        Err(_) => copied.take_back(),
    }
    if moved.is_ok() {
        relink(to);
    }
    moved
}

/// Copies a picture (see [`fsx::copy_new`]), its sidecars with it.
pub fn copy_picture(from: &Path, to: &Path) -> io::Result<()> {
    let copied = Copied::make(from, to)?;
    let done = fsx::copy_new(from, to);
    match done {
        Ok(()) => relink(to),
        Err(_) => copied.take_back(),
    }
    done
}

/// The drawing next to `picture` shows the picture by its name now. (If that fails, it is only a
/// drawing without its picture: the library has the edits.)
fn relink(picture: &Path) {
    if let Err(e) = edits::relink_sidecar(picture)
        && e.kind() != io::ErrorKind::NotFound
    {
        gtk::glib::g_warning!("apertiph", "{}: {e}", edits::sidecar(picture).display());
    }
}

/// Sidecars copied to their new places: (from, to).
#[derive(Default)]
struct Copied {
    now: Vec<(PathBuf, PathBuf)>,
    /// The very same ones were there.
    before: Vec<(PathBuf, PathBuf)>,
}

impl Copied {
    /// All or none.
    fn make(from: &Path, to: &Path) -> io::Result<Copied> {
        let mut copied = Copied::default();
        for (from, to) in places(from, to) {
            match fsx::copy_new(&from, &to) {
                Ok(()) => copied.now.push((from, to)),
                Err(e)
                    if e.kind() == io::ErrorKind::AlreadyExists
                        && fsx::same_contents(&from, &to).unwrap_or(false) =>
                {
                    copied.before.push((from, to));
                }
                Err(e) => {
                    copied.take_back();
                    return Err(e);
                }
            }
        }
        Ok(copied)
    }

    fn take_back(&self) {
        for (from, to) in &self.now {
            let _ = fsx::remove_duplicate(to, from);
        }
    }

    fn remove_originals(&self) {
        for (from, to) in self.now.iter().chain(&self.before) {
            let _ = fsx::remove_duplicate(from, to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::SavedEdits;

    /// A picture's sidecar goes where it goes, under its name, and back; never over another one.
    #[test]
    fn a_sidecar_goes_with_its_picture() {
        let d = crate::testutil::TempDir::new("sidecar");
        let p = |n: &str| d.path().join(n);
        let there = || {
            let mut v: Vec<String> =
                std::fs::read_dir(d.path()).unwrap().flatten().map(|e| fsx::name_of(&e.path())).collect();
            v.sort();
            v
        };
        std::fs::write(p("a.cr2"), "picture").unwrap();
        std::fs::write(p("a.cr2.xmp"), "history").unwrap();
        assert!(matches!(move_picture(&p("a.cr2"), &p("b.cr2")), Ok(Moved::Whole)));
        assert_eq!(there(), ["b.cr2", "b.cr2.xmp"]);
        assert_eq!(std::fs::read_to_string(p("b.cr2.xmp")).unwrap(), "history");
        copy_picture(&p("b.cr2"), &p("c.cr2")).unwrap();
        assert_eq!(there(), ["b.cr2", "b.cr2.xmp", "c.cr2", "c.cr2.xmp"]);
        // The picture's name is taken: its sidecar stays too.
        std::fs::remove_file(p("c.cr2.xmp")).unwrap();
        assert!(move_picture(&p("b.cr2"), &p("c.cr2")).is_err());
        assert_eq!(there(), ["b.cr2", "b.cr2.xmp", "c.cr2"]);
        // The sidecar's name is taken by another.
        std::fs::write(p("d.cr2.xmp"), "of another").unwrap();
        assert!(move_picture(&p("b.cr2"), &p("d.cr2")).is_err());
        assert!(copy_picture(&p("b.cr2"), &p("d.cr2")).is_err());
        assert_eq!(there(), ["b.cr2", "b.cr2.xmp", "c.cr2", "d.cr2.xmp"]);
        assert_eq!(std::fs::read_to_string(p("d.cr2.xmp")).unwrap(), "of another");
    }

    /// The drawing too, with a link to the picture's new name; one that isn't Apertiph's stays.
    #[test]
    fn a_drawing_goes_with_its_picture() {
        let d = crate::testutil::TempDir::new("sidecar-drawing");
        let p = |n: &str| d.path().join(n);
        let contents = |n: &str| std::fs::read_to_string(p(n)).unwrap();
        let saved = SavedEdits { svg: edits::Edits::new((3, 2)).to_svg(None), fingerprint: "x".into() };
        std::fs::write(p("a.jpg"), "picture").unwrap();
        std::fs::write(p("a.jpg.xmp"), "marks").unwrap();
        edits::write_sidecar(&p("a.jpg"), Some(&saved)).unwrap();
        let first = contents("a.jpg.svg");
        // Its new name is taken: nothing is left of the other sidecar either.
        std::fs::write(p("b.jpg.svg"), "<svg>mine</svg>").unwrap();
        assert!(move_picture(&p("a.jpg"), &p("b.jpg")).is_err());
        assert!(!p("b.jpg.xmp").exists() && p("a.jpg.xmp").exists());
        assert_eq!((contents("a.jpg.svg"), contents("b.jpg.svg")), (first.clone(), "<svg>mine</svg>".into()));

        assert!(matches!(move_picture(&p("a.jpg"), &p("c.jpg")), Ok(Moved::Whole)));
        assert!(!p("a.jpg.svg").exists());
        assert!(contents("c.jpg.svg").contains("href=\"c.jpg\""), "{}", contents("c.jpg.svg"));
        copy_picture(&p("c.jpg"), &p("d.jpg")).unwrap();
        assert!(contents("c.jpg.svg").contains("\"c.jpg\"") && contents("d.jpg.svg").contains("\"d.jpg\""));
        assert!(matches!(move_picture(&p("c.jpg"), &p("a.jpg")), Ok(Moved::Whole)));
        assert_eq!(contents("a.jpg.svg"), first);
        assert_eq!(of(&p("a.jpg")), [p("a.jpg.xmp"), p("a.jpg.svg")]);

        std::fs::write(p("e.jpg"), "picture").unwrap();
        std::fs::write(p("e.jpg.svg"), "<svg>mine</svg>").unwrap();
        assert!(matches!(move_picture(&p("e.jpg"), &p("f.jpg")), Ok(Moved::Whole)));
        assert!(p("e.jpg.svg").exists() && !p("f.jpg.svg").exists());
        assert!(of(&p("e.jpg")).is_empty());
    }
}
