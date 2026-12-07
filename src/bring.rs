//! Putting pictures into an album by name, from anywhere: `snaps add-to-album`, D-Bus, the
//! album dialog. An album holds only library pictures, so a picture from outside the library is
//! first copied or moved into a library folder (the album remembers which), or its folder is
//! added to the library. With no choice made, the caller asks the user ([`Outcome::Ask`]).
//!
//! No GTK here: it runs on its own connection, off the main thread, or in a `snaps` with no window.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::{folder, library};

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

#[derive(Clone, Debug)]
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
        /// Folders now in the library: the window's scanner watches them from now on.
        roots_added: Vec<PathBuf>,
    },
    /// Some pictures are outside the library and nothing says what to do with them.
    Ask {
        outside: Vec<PathBuf>,
        /// Where they would be copied or moved to: the album's folder, else the library's first.
        folder: Option<PathBuf>,
    },
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `dir/name`, or `dir/stem (2).ext`… if that is taken by another file. The same picture already
/// there (same size and fingerprint) is used as it is: sending a screenshot twice makes no copy.
fn place_in(dir: &Path, from: &Path) -> std::io::Result<(PathBuf, bool)> {
    let name = name_of(from);
    let to = dir.join(&name);
    let same = |a: &Path, b: &Path| -> bool {
        let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) else { return false };
        ma.len() == mb.len()
            && library::fingerprint(a, ma.len()).ok().is_some()
            && library::fingerprint(a, ma.len()).ok() == library::fingerprint(b, mb.len()).ok()
    };
    if !to.exists() {
        return Ok((to, false));
    }
    if same(from, &to) {
        return Ok((to, true));
    }
    let p = Path::new(&name);
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for n in 2.. {
        let to = dir.join(format!("{stem} ({n}){ext}"));
        if !to.exists() {
            return Ok((to, false));
        }
        if same(from, &to) {
            return Ok((to, true));
        }
    }
    unreachable!()
}

fn copy_or_move(from: &Path, dir: &Path, moving: bool) -> Result<PathBuf, String> {
    let fail = |e: std::io::Error| format!("“{}”: {e}", name_of(from));
    let (to, there) = place_in(dir, from).map_err(fail)?;
    if there {
        if moving {
            std::fs::remove_file(from).map_err(fail)?;
        }
        return Ok(to);
    }
    if moving {
        std::fs::rename(from, &to)
            .or_else(|_| std::fs::copy(from, &to).and_then(|_| std::fs::remove_file(from)))
            .map_err(fail)?;
    } else {
        std::fs::copy(from, &to).map_err(fail)?;
    }
    Ok(to)
}

/// Does what `plan` says, or says what it needs to know first. Errors are sentences for the user.
pub fn run(conn: &mut Connection, plan: &Plan) -> Result<Outcome, String> {
    let db = |e: rusqlite::Error| format!("The library: {e}");
    let Some(album_name) = library::clean_name(&plan.album) else {
        return Err("An album needs a name".into());
    };
    if plan.files.is_empty() {
        return Err("No pictures given".into());
    }
    for f in &plan.files {
        if !f.is_file() {
            return Err(format!("“{}” isn't a file", f.display()));
        }
        if !folder::is_picture(f) {
            return Err(format!("“{}” isn't a picture Snaps can show", name_of(f)));
        }
    }
    let files: Vec<PathBuf> =
        plan.files.iter().map(|f| f.canonicalize().unwrap_or_else(|_| f.clone())).collect();
    let roots = library::roots(conn).map_err(db)?;
    let inside = |p: &Path| roots.iter().any(|r| p.starts_with(r));
    let outside: Vec<PathBuf> = files.iter().filter(|f| !inside(f)).cloned().collect();
    let album = library::album_named(conn, &album_name).map_err(db)?;
    let remembered = match &album {
        Some(a) => library::album_folder(conn, a.id).map_err(db)?.filter(|f| inside(f) && f.is_dir()),
        None => None,
    };
    let to = match &plan.to {
        Some(t) => {
            let t = t.canonicalize().map_err(|e| format!("“{}”: {e}", t.display()))?;
            if !inside(&t) {
                return Err(format!("“{}” isn't in the library: pick one of its folders", t.display()));
            }
            Some(t)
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

    let mut paths = files.clone();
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
                library::add_root(conn, &d).map_err(db)?;
                roots_added.push(d);
            }
        }
        Some(h @ (How::Copy | How::Move)) => {
            let dir = to.clone().expect("checked above");
            for p in paths.iter_mut().filter(|p| !inside(p)) {
                *p = copy_or_move(p, &dir, h == How::Move)?;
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
        library::scan_with(conn, false, &force).map_err(db)?;
    }
    let id = match album {
        Some(a) => a.id,
        None => library::create_album(conn, &album_name).map_err(db)?.ok_or("The album's name is taken")?,
    };
    if let (Some(dir), Some(How::Copy | How::Move)) = (&to, how) {
        if remembered.as_ref() != Some(dir) {
            library::set_album_folder(conn, id, dir).map_err(db)?;
        }
    }
    let added = library::add_to_album(conn, id, &paths).map_err(db)?;
    Ok(Outcome::Done { album: album_name, added, roots_added })
}

/// What `Done` says to the user.
pub fn done_text(album: &str, added: usize, given: usize) -> String {
    match (added, given) {
        (0, 1) => format!("Already in the album “{album}”"),
        (0, _) => format!("All already in the album “{album}”"),
        (1, _) => format!("1 picture added to the album “{album}”"),
        (n, _) => format!("{n} pictures added to the album “{album}”"),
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
        library::pictures_in(conn, &library::View::Album(id))
            .unwrap()
            .into_iter()
            .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn library_pictures_go_straight_in() {
        let (_d, mut conn, lib, _) = setup("bring-inside");
        let r = run(&mut conn, &plan("Trip", &[lib.join("a.png")], None, None)).unwrap();
        assert_eq!(r, Outcome::Done { album: "Trip".into(), added: 1, roots_added: vec![] });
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
        run(&mut conn, &plan("Shots", &[out.join("shot.png")], Some(How::Move), Some(&lib))).unwrap();
        assert!(!out.join("shot.png").exists() && lib.join("shot.png").exists());
        assert_eq!(names(&conn, "Shots"), ["shot.png"]);
    }

    #[test]
    fn add_folder_brings_the_whole_folder() {
        let (_d, mut conn, _, out) = setup("bring-folder");
        picture(&out.join("other.png"), 4);
        let r = run(&mut conn, &plan("Shots", &[out.join("shot.png")], Some(How::AddFolder), None)).unwrap();
        assert_eq!(r, Outcome::Done { album: "Shots".into(), added: 1, roots_added: vec![out.clone()] });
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
        assert!(r.unwrap_err().contains("isn't in the library"));
    }
}
