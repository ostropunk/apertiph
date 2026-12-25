//! Putting pictures into an album by name, from anywhere: `snaps add-to-album`, D-Bus, the
//! album dialog. An album holds only library pictures, so a picture from outside the library is
//! first copied or moved into a library folder (the album remembers which), or its folder is
//! added to the library. With no choice made, the caller asks the user ([`Outcome::Ask`]).
//!
//! No GTK here: it runs on its own connection, off the main thread, or in a `snaps` with no window.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::fsx::{self, Moved, name_of};
use crate::{folder, library};

/// Why pictures couldn't be put into the album. Shown to the user as it says.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", t!("albums.needs_name"))]
    NoName,
    #[error("{}", t!("bring.no_pictures"))]
    NoPictures,
    #[error("{}", t!("bring.not_a_file", name = .0.display()))]
    NotAFile(PathBuf),
    #[error("{}", t!("bring.not_a_picture", name = name_of(.0)))]
    NotAPicture(PathBuf),
    #[error("{}", t!("albums.folder_outside", name = .0.display()))]
    FolderOutside(PathBuf),
    #[error("{}", t!("bring.name_taken"))]
    NameTaken,
    #[error("{}", t!("bring.file_error", name = name_of(.path), error = .source))]
    File { path: PathBuf, source: std::io::Error },
    #[error("{}", t!("bring.library_error", error = .0))]
    Library(#[from] rusqlite::Error),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    Copy,
    Move,
    AddFolder,
}

impl How {
    pub fn parse(s: &str) -> Option<Option<How>> {
        match s {
            "" | "ask" => Some(None),
            "copy" => Some(Some(How::Copy)),
            "move" => Some(Some(How::Move)),
            "add-folder" => Some(Some(How::AddFolder)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub album: String,
    pub files: Vec<PathBuf>,
    /// None: ask, if any picture is outside the library.
    pub how: Option<How>,
    /// Copy or move into this folder (and remember it for the album); else the album's own.
    pub to: Option<PathBuf>,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done {
        album: String,
        added: usize,
        /// The album, the pictures that went in (not those there already), and whether the
        /// album was made for them: for Undo.
        album_id: i64,
        new: Vec<PathBuf>,
        made: bool,
        /// Folders now in the library: the window's scanner watches them from now on.
        roots_added: Vec<PathBuf>,
        /// Originals that should have moved and are still there too: how many, and why the first.
        originals_stay: Option<(usize, String)>,
    },
    /// Some pictures are outside the library and nothing says what to do with them.
    Ask {
        outside: Vec<PathBuf>,
        /// Where they would be copied or moved to: the album's folder, else the library's first.
        folder: Option<PathBuf>,
    },
}

/// `dir/name`, or `dir/stem (2).ext`… if that is taken by another file; and whether the same
/// picture is there already (every byte the same). It is used as it is then: sending a screenshot
/// twice makes no copy.
fn place_in(dir: &Path, from: &Path) -> (PathBuf, bool) {
    let name = name_of(from);
    let p = Path::new(&name);
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let mut to = dir.join(&name);
    let mut n = 2;
    while fsx::name_taken(&to) {
        if fsx::same_contents(from, &to).unwrap_or(false) {
            return (to, true);
        }
        to = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    (to, false)
}

/// Puts a picture from outside the library into `dir`: where it is now, and why its original is
/// still there though it should have moved.
fn copy_or_move(from: &Path, dir: &Path, moving: bool) -> Result<(PathBuf, Option<String>), Error> {
    let fail = |source| Error::File { path: from.to_path_buf(), source };
    let (to, there) = place_in(dir, from);
    let stays = match (moving, there) {
        (false, true) => None,
        (false, false) => {
            crate::xmp::copy_picture(from, &to).map_err(fail)?;
            None
        }
        (true, true) => fsx::remove_duplicate(from, &to).err(),
        (true, false) => match crate::xmp::move_picture(from, &to).map_err(fail)? {
            Moved::Whole => None,
            Moved::OriginalStays(e) => Some(e),
        },
    };
    Ok((to, stays.map(|e| e.to_string())))
}

/// Opens the library file and does what `plan` says: for a thread of its own.
pub fn run_in_default_library(plan: &Plan) -> Result<Outcome, Error> {
    let mut conn = library::open(&library::default_path())?;
    run(&mut conn, plan)
}

/// Does what `plan` says, or says what it needs to know first.
pub fn run(conn: &mut Connection, plan: &Plan) -> Result<Outcome, Error> {
    let album_name = library::clean_name(&plan.album).ok_or(Error::NoName)?;
    if plan.files.is_empty() {
        return Err(Error::NoPictures);
    }
    for f in &plan.files {
        if !f.is_file() {
            return Err(Error::NotAFile(f.clone()));
        }
        if !folder::is_picture(f) {
            return Err(Error::NotAPicture(f.clone()));
        }
    }
    let roots = library::roots(conn)?;
    // Each picture as the library spells it, else (outside it) the file itself.
    let inside = |p: &Path| library::path_in(&roots, p);
    let mut paths = vec![];
    let mut outside = vec![];
    for f in &plan.files {
        paths.push(inside(f).unwrap_or_else(|| {
            let f = f.canonicalize().unwrap_or_else(|_| f.clone());
            outside.push(f.clone());
            f
        }));
    }
    let album = library::album_named(conn, &album_name)?;
    let remembered = match &album {
        Some(a) => library::album_folder(conn, a.id)?.and_then(|f| inside(&f)).filter(|f| f.is_dir()),
        None => None,
    };
    let to = match &plan.to {
        Some(t) => {
            let t = t.canonicalize().map_err(|source| Error::File { path: t.clone(), source })?;
            Some(inside(&t).ok_or(Error::FolderOutside(t))?)
        }
        None => remembered.clone(),
    };
    let how = match plan.how {
        _ if outside.is_empty() => None,
        // Copy or move, but where to isn't known yet: ask (with the library's first folder).
        Some(How::Copy | How::Move) if to.is_none() => {
            return Ok(Outcome::Ask { outside, folder: roots.first().cloned() });
        }
        Some(h) => Some(h),
        None => return Ok(Outcome::Ask { outside, folder: to.or_else(|| roots.first().cloned()) }),
    };

    let mut originals_stay: Option<(usize, String)> = None;
    let mut roots_added = vec![];
    let mut force: HashSet<PathBuf> = HashSet::new();
    match how {
        None => {}
        Some(How::AddFolder) => {
            let mut dirs: Vec<PathBuf> =
                outside.iter().filter_map(|f| f.parent().map(Path::to_path_buf)).collect();
            dirs.sort();
            dirs.dedup();
            for d in dirs {
                library::add_root(conn, &d)?;
                roots_added.push(d);
            }
        }
        Some(h @ (How::Copy | How::Move)) => {
            let dir = to.clone().expect("checked above");
            for p in paths.iter_mut().filter(|p| outside.contains(p)) {
                let (to, stays) = copy_or_move(p, &dir, h == How::Move)?;
                *p = to;
                if let Some(e) = stays {
                    originals_stay.get_or_insert((0, e)).0 += 1;
                }
            }
            force.insert(dir);
        }
    }
    // Pictures the scanner hasn't seen yet (just saved, just copied, a new folder): now.
    let unseen = paths.iter().any(|p| !library::known(conn, p).unwrap_or(false));
    if unseen {
        for p in &paths {
            if let Some(d) = p.parent() {
                force.insert(d.to_path_buf());
            }
        }
        library::scan_with(conn, false, &force)?;
    }
    let made = album.is_none();
    let id = match album {
        Some(a) => a.id,
        None => library::create_album(conn, &album_name)?.ok_or(Error::NameTaken)?,
    };
    if let (Some(dir), Some(How::Copy | How::Move)) = (&to, how) {
        if remembered.as_ref() != Some(dir) {
            library::set_album_folder(conn, id, dir)?;
        }
    }
    let new = library::add_to_album_listed(conn, id, &paths)?;
    Ok(Outcome::Done {
        album: album_name,
        added: new.len(),
        album_id: id,
        new,
        made,
        roots_added,
        originals_stay,
    })
}

/// What `Done` says to the user.
pub fn done_text(album: &str, added: usize, given: usize) -> String {
    match (added, given) {
        (0, 1) => t!("bring.already_one", album = album),
        (0, _) => t!("bring.already_all", album = album),
        (n, _) => tn!("bring.added", n, album = album),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn picture(path: &Path, seed: u8) {
        let img = image::RgbImage::from_pixel(8, 8, image::Rgb([seed, 0, 0]));
        img.save(path).unwrap();
    }

    /// A library with one folder `lib` holding `a.png`, and `out/shot.png` outside it.
    fn setup(name: &str) -> (TempDir, Connection, PathBuf, PathBuf) {
        let d = TempDir::new(name);
        let lib = d.path().join("lib");
        let out = d.path().join("out");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        picture(&lib.join("a.png"), 1);
        picture(&out.join("shot.png"), 2);
        let mut conn = library::open(&d.path().join("lib.db")).unwrap();
        library::add_root(&conn, &lib).unwrap();
        library::scan(&mut conn, true).unwrap();
        (d, conn, lib.canonicalize().unwrap(), out.canonicalize().unwrap())
    }

    fn plan(album: &str, files: &[PathBuf], how: Option<How>, to: Option<&Path>) -> Plan {
        Plan { album: album.into(), files: files.to_vec(), how, to: to.map(Path::to_path_buf) }
    }

    fn names(conn: &Connection, album: &str) -> Vec<String> {
        let id = library::album_named(conn, album).unwrap().unwrap().id;
        library::pictures_in(
            conn,
            &library::View::Album(id),
            library::Sort { by: library::SortBy::Name, reverse: false },
        )
        .unwrap()
        .into_iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect()
    }

    #[test]
    fn library_pictures_go_straight_in() {
        let (_d, mut conn, lib, _) = setup("bring-inside");
        let r = run(&mut conn, &plan("Trip", &[lib.join("a.png")], None, None)).unwrap();
        assert!(
            matches!(&r, Outcome::Done { album, added: 1, roots_added, made: true, .. }
            if album == "Trip" && roots_added.is_empty()),
            "{r:?}"
        );
        assert_eq!(names(&conn, "trip"), ["a.png"]);
        // Again: nothing new.
        let r = run(&mut conn, &plan("trip", &[lib.join("a.png")], None, None)).unwrap();
        assert!(matches!(r, Outcome::Done { added: 0, .. }));
    }

    #[test]
    fn a_picture_just_saved_in_the_library_is_found() {
        let (_d, mut conn, lib, _) = setup("bring-new");
        picture(&lib.join("new.png"), 9);
        run(&mut conn, &plan("Trip", &[lib.join("new.png")], None, None)).unwrap();
        assert_eq!(names(&conn, "Trip"), ["new.png"]);
    }

    #[test]
    fn outside_asks_first() {
        let (_d, mut conn, lib, out) = setup("bring-ask");
        let r = run(&mut conn, &plan("Shots", &[out.join("shot.png")], None, None)).unwrap();
        assert_eq!(r, Outcome::Ask { outside: vec![out.join("shot.png")], folder: Some(lib) });
        assert!(library::album_named(&conn, "Shots").unwrap().is_none()); // nothing done yet
    }

    #[test]
    fn copy_into_the_album_folder_and_remember_it() {
        let (_d, mut conn, lib, out) = setup("bring-copy");
        let sub = lib.join("shots");
        std::fs::create_dir(&sub).unwrap();
        let shot = out.join("shot.png");
        run(&mut conn, &plan("Shots", std::slice::from_ref(&shot), Some(How::Copy), Some(&sub))).unwrap();
        assert!(shot.exists() && sub.join("shot.png").exists());
        assert_eq!(names(&conn, "Shots"), ["shot.png"]);
        // Next time, no folder given: the album's own, no question. The same picture again
        // makes no second copy; another one with the same name gets its own.
        run(&mut conn, &plan("Shots", std::slice::from_ref(&shot), Some(How::Copy), None)).unwrap();
        assert!(!sub.join("shot (2).png").exists());
        picture(&shot, 3);
        run(&mut conn, &plan("Shots", std::slice::from_ref(&shot), Some(How::Copy), None)).unwrap();
        assert!(sub.join("shot (2).png").exists());
        assert_eq!(names(&conn, "Shots").len(), 2);
    }

    #[test]
    fn copy_without_a_folder_asks_where() {
        let (_d, mut conn, lib, out) = setup("bring-where");
        let r = run(&mut conn, &plan("Shots", &[out.join("shot.png")], Some(How::Copy), None)).unwrap();
        assert!(matches!(r, Outcome::Ask { folder: Some(f), .. } if f == lib));
    }

    #[test]
    fn move_takes_it_out_of_where_it_was() {
        let (_d, mut conn, lib, out) = setup("bring-move");
        std::fs::write(out.join("shot.png.xmp"), "edits").unwrap();
        run(&mut conn, &plan("Shots", &[out.join("shot.png")], Some(How::Move), Some(&lib))).unwrap();
        assert!(!out.join("shot.png").exists() && lib.join("shot.png").exists());
        assert!(!out.join("shot.png.xmp").exists() && lib.join("shot.png.xmp").exists());
        assert_eq!(names(&conn, "Shots"), ["shot.png"]);
    }

    #[test]
    fn add_folder_brings_the_whole_folder() {
        let (_d, mut conn, _, out) = setup("bring-folder");
        picture(&out.join("other.png"), 4);
        let r = run(&mut conn, &plan("Shots", &[out.join("shot.png")], Some(How::AddFolder), None)).unwrap();
        assert!(
            matches!(&r, Outcome::Done { album, added: 1, roots_added, .. }
            if album == "Shots" && roots_added == &vec![out.clone()]),
            "{r:?}"
        );
        assert!(library::roots(&conn).unwrap().contains(&out));
        assert!(library::known(&conn, &out.join("other.png")).unwrap());
        assert_eq!(names(&conn, "Shots"), ["shot.png"]);
    }

    #[test]
    fn refuses_what_it_cannot_take() {
        let (_d, mut conn, lib, out) = setup("bring-refuse");
        std::fs::write(out.join("notes.txt"), "x").unwrap();
        assert!(run(&mut conn, &plan("A", &[out.join("notes.txt")], None, None)).is_err());
        assert!(run(&mut conn, &plan("A", &[out.join("gone.png")], None, None)).is_err());
        assert!(run(&mut conn, &plan("  ", &[lib.join("a.png")], None, None)).is_err());
        // A folder outside the library to copy to.
        let r = run(&mut conn, &plan("A", &[out.join("shot.png")], Some(How::Copy), Some(&out)));
        assert!(matches!(r, Err(Error::FolderOutside(_))));
    }

    /// The library folder went to another disk, and a link to it is in its place.
    fn moved_behind_a_link(d: &TempDir, lib: &Path) -> PathBuf {
        let big = d.path().join("big");
        std::fs::rename(lib, &big).unwrap();
        std::os::unix::fs::symlink(&big, lib).unwrap();
        big
    }

    /// The picture is in the library already: nothing is moved, and nothing removed.
    #[test]
    fn a_library_folder_reached_through_a_link_keeps_its_picture() {
        let (d, mut conn, lib, out) = setup("bring-link");
        let shots = lib.join("shots");
        std::fs::create_dir(&shots).unwrap();
        run(&mut conn, &plan("Trip", &[out.join("shot.png")], Some(How::Copy), Some(&shots))).unwrap();
        let big = moved_behind_a_link(&d, &lib);
        picture(&shots.join("s.png"), 7);
        for given in [shots.join("s.png"), big.join("shots/s.png")] {
            run(&mut conn, &plan("Trip", &[given], Some(How::Move), None)).unwrap();
            assert!(big.join("shots/s.png").exists());
        }
        assert_eq!(names(&conn, "Trip"), ["s.png", "shot.png"]);
        // From outside, into the linked folder, however it is spelled; kept as the library spells it.
        for (n, to) in [&shots, &big.join("shots")].into_iter().enumerate() {
            let file = out.join(format!("{n}.png"));
            picture(&file, 20 + n as u8);
            run(&mut conn, &plan("Trip", &[file], Some(How::Move), Some(to))).unwrap();
            assert!(library::known(&conn, &shots.join(format!("{n}.png"))).unwrap());
        }
    }

    /// Two scanned pages: one size, the same edges, different in the middle. Both are kept.
    #[test]
    fn pictures_that_only_look_alike_are_both_kept() {
        let (_d, mut conn, lib, out) = setup("bring-alike");
        let page = |path: &Path, ink: u8| {
            let mut img = image::RgbImage::from_pixel(400, 400, image::Rgb([255; 3]));
            img.put_pixel(200, 200, image::Rgb([ink; 3]));
            img.save(path).unwrap();
        };
        page(&lib.join("page.bmp"), 1);
        page(&out.join("page.bmp"), 2);
        library::scan(&mut conn, true).unwrap();
        let mine = std::fs::read(out.join("page.bmp")).unwrap();
        let print = library::fingerprint(&out.join("page.bmp"), mine.len() as u64).unwrap();
        assert_eq!(print, library::fingerprint(&lib.join("page.bmp"), mine.len() as u64).unwrap());
        assert!(!library::has_same_picture(&conn, &out.join("page.bmp"), &print).unwrap());
        assert!(library::has_same_picture(&conn, &lib.join("page.bmp"), &print).unwrap());

        run(&mut conn, &plan("Pages", &[out.join("page.bmp")], Some(How::Move), Some(&lib))).unwrap();
        assert!(std::fs::read(lib.join("page (2).bmp")).unwrap() == mine);
        assert!(std::fs::read(lib.join("page.bmp")).unwrap() != mine);
        // The very same picture again: the one there is used, and the original goes.
        std::fs::write(out.join("page.bmp"), &mine).unwrap();
        run(&mut conn, &plan("Pages", &[out.join("page.bmp")], Some(How::Move), Some(&lib))).unwrap();
        assert!(!out.join("page.bmp").exists() && !lib.join("page (3).bmp").exists());
    }
}
