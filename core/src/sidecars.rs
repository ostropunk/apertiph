//! The files that belong to a picture and lie next to it: the XMP sidecar, whoever wrote it, and
//! the quick edits' SVG, if Apertiph did. They go where their picture goes. No GTK here.

use std::io;
use std::path::{Path, PathBuf};

use crate::fsx::{self, Moved};
use crate::{edits, xmp};

/// The sidecars that the picture has.
pub fn existing_sidecars(picture: &Path) -> Vec<PathBuf> {
    sidecar_moves(picture, picture).into_iter().map(|(from, _)| from).collect()
}

/// Each sidecar of the picture `from`, and its path once the picture is `to`.
fn sidecar_moves(from: &Path, to: &Path) -> Vec<(PathBuf, PathBuf)> {
    let xmp_paths = (xmp::sidecar_path(from), xmp::sidecar_path(to));
    let drawing_paths = (edits::sidecar_path(from), edits::sidecar_path(to));
    let mut sidecar_moves = vec![];
    if xmp_paths.0.is_file() {
        sidecar_moves.push(xmp_paths);
    }
    if drawing_paths.0.is_file() && edits::is_from_apertiph(&drawing_paths.0) {
        sidecar_moves.push(drawing_paths);
    }
    sidecar_moves
}

/// Moves a picture (see [`fsx::move_file`]) and its sidecars. An error means that nothing was moved.
/// It is also an error if another sidecar has the new name already.
pub fn move_picture(from: &Path, to: &Path) -> io::Result<Moved> {
    // The sidecars are copied first, and their originals are removed last. If this stops halfway, or
    // the original picture can't be removed, there is a sidecar too many, never one too few.
    let copied_sidecars = CopiedSidecars::copy_all(from, to)?;
    let move_result = fsx::move_file(from, to);
    match &move_result {
        Ok(Moved::Whole) => copied_sidecars.remove_originals(),
        Ok(Moved::OriginalStays(_)) => {}
        Err(_) => copied_sidecars.remove_new_copies(),
    }
    if move_result.is_ok() {
        relink_drawing(to);
    }
    move_result
}

/// Copies a picture (see [`fsx::copy_new`]), its sidecars with it.
pub fn copy_picture(from: &Path, to: &Path) -> io::Result<()> {
    let copied_sidecars = CopiedSidecars::copy_all(from, to)?;
    let copy_result = fsx::copy_new(from, to);
    match copy_result {
        Ok(()) => relink_drawing(to),
        Err(_) => copied_sidecars.remove_new_copies(),
    }
    copy_result
}

/// Links the drawing next to `picture` to the picture's present name. (If that fails, the drawing only
/// lacks its picture: the library has the edits.)
fn relink_drawing(picture: &Path) {
    if let Err(e) = edits::relink_sidecar(picture)
        && e.kind() != io::ErrorKind::NotFound
    {
        glib::g_warning!("apertiph", "{}: {e}", edits::sidecar_path(picture).display());
    }
}

/// Sidecars that were copied for a picture, as (from, to).
#[derive(Default)]
struct CopiedSidecars {
    new_copies: Vec<(PathBuf, PathBuf)>,
    /// A sidecar with the same contents was there already.
    already_there: Vec<(PathBuf, PathBuf)>,
}

impl CopiedSidecars {
    /// Copies all sidecars of the picture, or none.
    fn copy_all(from: &Path, to: &Path) -> io::Result<CopiedSidecars> {
        let mut copied_sidecars = CopiedSidecars::default();
        for (from, to) in sidecar_moves(from, to) {
            match fsx::copy_new(&from, &to) {
                Ok(()) => copied_sidecars.new_copies.push((from, to)),
                Err(e)
                    if e.kind() == io::ErrorKind::AlreadyExists
                        && fsx::same_contents(&from, &to).unwrap_or(false) =>
                {
                    copied_sidecars.already_there.push((from, to));
                }
                Err(e) => {
                    copied_sidecars.remove_new_copies();
                    return Err(e);
                }
            }
        }
        Ok(copied_sidecars)
    }

    fn remove_new_copies(&self) {
        for (from, to) in &self.new_copies {
            let _ = fsx::remove_duplicate(to, from);
        }
    }

    fn remove_originals(&self) {
        for (from, to) in self.new_copies.iter().chain(&self.already_there) {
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
        let temp_dir = crate::testutil::TempDir::new("sidecar");
        let path_of = |name: &str| temp_dir.path().join(name);
        let names_in_folder = || {
            let mut names: Vec<String> = std::fs::read_dir(temp_dir.path())
                .unwrap()
                .flatten()
                .map(|entry| fsx::name_of(&entry.path()))
                .collect();
            names.sort();
            names
        };
        std::fs::write(path_of("a.cr2"), "picture").unwrap();
        std::fs::write(path_of("a.cr2.xmp"), "history").unwrap();
        assert!(matches!(move_picture(&path_of("a.cr2"), &path_of("b.cr2")), Ok(Moved::Whole)));
        assert_eq!(names_in_folder(), ["b.cr2", "b.cr2.xmp"]);
        assert_eq!(std::fs::read_to_string(path_of("b.cr2.xmp")).unwrap(), "history");
        copy_picture(&path_of("b.cr2"), &path_of("c.cr2")).unwrap();
        assert_eq!(names_in_folder(), ["b.cr2", "b.cr2.xmp", "c.cr2", "c.cr2.xmp"]);
        // The picture's name is taken: its sidecar stays too.
        std::fs::remove_file(path_of("c.cr2.xmp")).unwrap();
        assert!(move_picture(&path_of("b.cr2"), &path_of("c.cr2")).is_err());
        assert_eq!(names_in_folder(), ["b.cr2", "b.cr2.xmp", "c.cr2"]);
        // The sidecar's name is taken by another.
        std::fs::write(path_of("d.cr2.xmp"), "of another").unwrap();
        assert!(move_picture(&path_of("b.cr2"), &path_of("d.cr2")).is_err());
        assert!(copy_picture(&path_of("b.cr2"), &path_of("d.cr2")).is_err());
        assert_eq!(names_in_folder(), ["b.cr2", "b.cr2.xmp", "c.cr2", "d.cr2.xmp"]);
        assert_eq!(std::fs::read_to_string(path_of("d.cr2.xmp")).unwrap(), "of another");
    }

    /// The drawing too, with a link to the picture's new name; one that isn't Apertiph's stays.
    #[test]
    fn a_drawing_goes_with_its_picture() {
        let temp_dir = crate::testutil::TempDir::new("sidecar-drawing");
        let path_of = |name: &str| temp_dir.path().join(name);
        let contents_of = |name: &str| std::fs::read_to_string(path_of(name)).unwrap();
        let saved_edits = SavedEdits { svg: edits::Edits::new((3, 2)).to_svg(None), fingerprint: "x".into() };
        std::fs::write(path_of("a.jpg"), "picture").unwrap();
        std::fs::write(path_of("a.jpg.xmp"), "marks").unwrap();
        edits::update_sidecar(&path_of("a.jpg"), Some(&saved_edits)).unwrap();
        let first_drawing = contents_of("a.jpg.svg");
        // Its new name is taken: nothing is left of the other sidecar either.
        std::fs::write(path_of("b.jpg.svg"), "<svg>mine</svg>").unwrap();
        assert!(move_picture(&path_of("a.jpg"), &path_of("b.jpg")).is_err());
        assert!(!path_of("b.jpg.xmp").exists() && path_of("a.jpg.xmp").exists());
        assert_eq!(
            (contents_of("a.jpg.svg"), contents_of("b.jpg.svg")),
            (first_drawing.clone(), "<svg>mine</svg>".into())
        );

        assert!(matches!(move_picture(&path_of("a.jpg"), &path_of("c.jpg")), Ok(Moved::Whole)));
        assert!(!path_of("a.jpg.svg").exists());
        assert!(contents_of("c.jpg.svg").contains("href=\"c.jpg\""), "{}", contents_of("c.jpg.svg"));
        copy_picture(&path_of("c.jpg"), &path_of("d.jpg")).unwrap();
        assert!(
            contents_of("c.jpg.svg").contains("\"c.jpg\"") && contents_of("d.jpg.svg").contains("\"d.jpg\"")
        );
        assert!(matches!(move_picture(&path_of("c.jpg"), &path_of("a.jpg")), Ok(Moved::Whole)));
        assert_eq!(contents_of("a.jpg.svg"), first_drawing);
        assert_eq!(existing_sidecars(&path_of("a.jpg")), [path_of("a.jpg.xmp"), path_of("a.jpg.svg")]);

        std::fs::write(path_of("e.jpg"), "picture").unwrap();
        std::fs::write(path_of("e.jpg.svg"), "<svg>mine</svg>").unwrap();
        assert!(matches!(move_picture(&path_of("e.jpg"), &path_of("f.jpg")), Ok(Moved::Whole)));
        assert!(path_of("e.jpg.svg").exists() && !path_of("f.jpg.svg").exists());
        assert!(existing_sidecars(&path_of("e.jpg")).is_empty());
    }
}
