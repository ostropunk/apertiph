//! Albums point to pictures: what goes in, what becomes of an entry when its file moves or goes, and
//! that no file is ever touched.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::add_to_album::{AlbumChoice, Error, Outcome, Plan, run};
use super::*;
use crate::testutil::TempDir;

struct Setup {
    d: TempDir,
    conn: Connection,
    /// A library folder with `a.png`, and one outside with `shot.png` and `other.png`.
    lib: PathBuf,
    out: PathBuf,
}

fn picture(path: &Path, seed: u8) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    image::RgbImage::from_pixel(8, 8, image::Rgb([seed, 0, 0])).save(path).unwrap();
}

fn setup(name: &str) -> Setup {
    let d = TempDir::new(name);
    let top = d.path().canonicalize().unwrap();
    let (lib, out) = (top.join("lib"), top.join("out"));
    picture(&lib.join("a.png"), 1);
    picture(&out.join("shot.png"), 2);
    picture(&out.join("other.png"), 3);
    let conn = open(&d.path().join("db/library.db")).unwrap();
    add_root(&conn, &lib).unwrap();
    let s = Setup { d, conn, lib, out };
    s.scan();
    s
}

impl Setup {
    fn scan(&self) -> ScanReport {
        scan_with(&self.conn, true, &Default::default()).unwrap()
    }

    fn run(&self, album: &str, files: &[PathBuf]) -> Result<Outcome, Error> {
        run(&self.conn, &Plan { album: album.into(), files: files.to_vec() }, &[self.d.path().join("tmp")])
    }

    fn add(&self, album: &str, files: &[PathBuf]) -> i64 {
        match self.run(album, files) {
            Ok(Outcome::Done { album_id, .. }) => album_id,
            other => panic!("{other:?}"),
        }
    }

    fn shown(&self, view: View) -> Vec<Picture> {
        pictures_in(&self.conn, &view, Sort { by: SortBy::Name, reverse: false }).unwrap()
    }

    fn paths(&self, view: View) -> Vec<PathBuf> {
        self.shown(view).into_iter().map(|p| p.path).collect()
    }
}

/// Every file and link below `dir`: its contents (or where it leads) and its date.
fn everything(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, i64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let mut all = BTreeMap::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let (p, meta) = (e.path(), e.path().symlink_metadata().unwrap());
        if meta.is_dir() {
            all.extend(everything(&p));
        }
        let holds = match (meta.is_symlink(), meta.is_file()) {
            (true, _) => std::fs::read_link(&p).unwrap().as_os_str().as_bytes().to_vec(),
            (_, true) => std::fs::read(&p).unwrap(),
            _ => vec![],
        };
        all.insert(p, (holds, meta.mtime() * 1_000_000_000 + meta.mtime_nsec(), meta.ino()));
    }
    all
}

/// Whatever is done with albums, every file is byte for byte where it was: same contents, date and
/// place on the disk, and none more.
#[test]
fn no_album_action_touches_a_file() {
    let s = setup("album-files");
    let (a, shot, other) = (s.lib.join("a.png"), s.out.join("shot.png"), s.out.join("other.png"));
    std::fs::write(s.out.join("shot.png.xmp"), "edits").unwrap();
    picture(&s.lib.join("sub/other.png"), 3); // the same picture as the one outside
    std::os::unix::fs::symlink(&shot, s.out.join("link.png")).unwrap();
    let link = s.out.join("link.png");
    s.scan();
    let files = || (everything(&s.lib), everything(&s.out));
    let before = files();

    let trip = s.add("Trip", &[a.clone(), shot.clone(), other.clone(), link]);
    assert_eq!(s.paths(View::Album(trip)).len(), 3);
    s.add("Trip", std::slice::from_ref(&shot));
    let second = s.add("Second", &[shot.clone(), a.clone()]);
    let places = album_places(&s.conn, trip, std::slice::from_ref(&shot)).unwrap();
    remove_from_album(&s.conn, trip, std::slice::from_ref(&shot)).unwrap();
    put_back_in_albums(&s.conn, trip, &places).unwrap();
    rename_album(&s.conn, second, "Third").unwrap();
    set_rating(&s.conn, std::slice::from_ref(&shot), 4).unwrap();
    let undo = point_to(&s.conn, &shot, &other).unwrap().unwrap();
    undo_pointing(&s.conn, &undo).unwrap();
    s.scan();
    let export = s.d.path().join("export.toml");
    transfer::export(&s.conn, &export).unwrap();
    let mut elsewhere = open(&s.d.path().join("db/second.db")).unwrap();
    transfer::import(&mut elsewhere, &export).unwrap();
    delete_album(&s.conn, trip).unwrap();
    delete_album(&s.conn, second).unwrap();
    remove_root(&s.conn, &s.lib).unwrap();
    forget_unmarked_outside(&s.conn).unwrap();
    s.scan();
    assert!(files() == before, "a file was changed, moved, added or removed");
}

#[test]
fn library_pictures_go_straight_in() {
    let s = setup("album-inside");
    let r = s.run("Trip", &[s.lib.join("a.png"), s.lib.join("../lib/a.png")]).unwrap();
    assert!(matches!(&r, Outcome::Done { album, added: 1, made: true, .. } if album == "Trip"), "{r:?}");
    let r = s.run("trip", &[s.lib.join("a.png")]).unwrap();
    assert!(matches!(r, Outcome::Done { added: 0, made: false, .. }));
    // One saved just now, which no scan has seen.
    picture(&s.lib.join("new.png"), 9);
    let id = s.add("Trip", &[s.lib.join("new.png")]);
    assert_eq!(s.paths(View::Album(id)), [s.lib.join("a.png"), s.lib.join("new.png")]);
    assert!(s.shown(View::Album(id)).iter().all(|p| !p.outside));
}

/// Two albums point to one file, outside the library's folders. Only that file is in the library.
#[test]
fn an_outside_picture_has_an_entry_of_its_own() {
    let s = setup("album-outside");
    let shot = s.out.join("shot.png");
    let ids = [s.add("One", std::slice::from_ref(&shot)), s.add("Two", std::slice::from_ref(&shot))];
    for id in ids {
        let shown = s.shown(View::Album(id));
        assert!(shown.len() == 1 && shown[0].outside && !shown[0].missing, "{shown:?}");
    }
    assert!(!known(&s.conn, &s.out.join("other.png")).unwrap(), "its folder isn't taken in");
    assert_eq!(roots(&s.conn).unwrap(), std::slice::from_ref(&s.lib));
    assert_eq!(set_rating(&s.conn, std::slice::from_ref(&shot), 5).unwrap(), 1);
    add_tag(&s.conn, std::slice::from_ref(&shot), "Boat").unwrap();
    let edits = SavedEdits { svg: "<svg/>".into(), fingerprint: "x".into() };
    assert!(set_edits(&s.conn, &shot, Some(&edits)).unwrap());
    s.scan();
    let tag = tags(&s.conn).unwrap()[0].id;
    for view in [View::All, View::Rated(5), View::Tag(tag), View::Recent] {
        assert!(s.paths(view.clone()).contains(&shot), "{view:?}");
    }
    assert!(!s.paths(View::Folder(s.out.clone())).contains(&shot));
    let tree = folder_tree(&s.conn).unwrap();
    assert_eq!((tree.len(), tree[0].total()), (1, 1), "not under Folders");
    assert_eq!(view_counts(&s.conn).unwrap().all, 2);
    assert_eq!(marks(&s.conn, &shot).unwrap().unwrap().albums, ["One", "Two"]);

    // The albums go: it stays, for its marks. Without any it doesn't show, and Undo can still give them
    // back; the next start forgets it.
    ids.iter().for_each(|id| delete_album(&s.conn, *id).unwrap());
    assert_eq!((s.paths(View::All).len(), forget_unmarked_outside(&s.conn).unwrap()), (2, 0));
    set_rating(&s.conn, std::slice::from_ref(&shot), 0).unwrap();
    remove_tag(&s.conn, std::slice::from_ref(&shot), "Boat").unwrap();
    set_edits(&s.conn, &shot, None).unwrap();
    assert_eq!((s.paths(View::All).len(), view_counts(&s.conn).unwrap().all), (1, 1));
    set_favourite(&s.conn, std::slice::from_ref(&shot), true).unwrap();
    assert_eq!(s.paths(View::All).len(), 2);
    set_favourite(&s.conn, std::slice::from_ref(&shot), false).unwrap();
    assert_eq!(forget_unmarked_outside(&s.conn).unwrap(), 1);
    assert!(!known(&s.conn, &shot).unwrap());
}

/// One in a hidden folder of a library folder: no scan looks there, so it is kept as one outside.
#[test]
fn a_hidden_folder_is_outside() {
    let s = setup("album-hidden");
    let hidden = s.lib.join(".private/h.png");
    picture(&hidden, 7);
    let id = s.add("Trip", std::slice::from_ref(&hidden));
    s.scan();
    let shown = s.shown(View::Album(id));
    assert!(shown.len() == 1 && shown[0].outside && !shown[0].missing, "{shown:?}");
    // It isn't in the sidebar's folders, nor counted there.
    let tree = folder_tree(&s.conn).unwrap();
    assert_eq!((tree.len(), tree[0].count, tree[0].children.len()), (1, 1, 0), "{tree:?}");
    // Moved into it, and out again.
    let (a, there) = (s.lib.join("a.png"), s.lib.join(".private/a.png"));
    s.add("Trip", std::slice::from_ref(&a));
    for (from, to, is_outside) in [(&a, &there, true), (&there, &a, false)] {
        std::fs::rename(from, to).unwrap();
        moved(&s.conn, from, to).unwrap();
        s.scan();
        let all = s.shown(View::Album(id));
        assert!(all.iter().any(|p| p.path == *to && p.outside == is_outside && !p.missing), "{all:?}");
    }
}

/// A library of version 7 whose album has a picture from a folder that was taken out since: the
/// picture shows in the album again after the upgrade, where it lies.
#[test]
fn an_upgrade_finds_the_pictures_of_a_folder_taken_out() {
    let s = setup("album-upgrade");
    let (a, shot) = (s.lib.join("a.png"), s.out.join("shot.png"));
    let id = s.add("Trip", &[a.clone(), shot.clone()]);
    s.conn
        .execute_batch(
            "DROP INDEX pictures_outside; DROP INDEX album_pictures_picture; DROP INDEX album_pictures_position;
             UPDATE pictures SET missing_since = 1 WHERE outside;
             DROP INDEX album_pictures_stands_in_for; ALTER TABLE album_pictures DROP COLUMN stands_in_for;
             ALTER TABLE pictures DROP COLUMN outside; ALTER TABLE pictures DROP COLUMN trashed;
             DROP INDEX albums_place; ALTER TABLE albums DROP COLUMN parent;
             ALTER TABLE albums ADD COLUMN folder TEXT; PRAGMA user_version = 7;",
        )
        .unwrap();
    let conn = open(&s.d.path().join("db/library.db")).unwrap();
    scan_with(&conn, false, &Default::default()).unwrap();
    let shown = pictures_in(&conn, &View::Album(id), Sort { by: SortBy::Name, reverse: false }).unwrap();
    let is: Vec<_> = shown.iter().map(|p| (p.path.clone(), p.outside, p.missing)).collect();
    assert_eq!(is, [(a, false, false), (shot, true, false)]);
}

/// What the entry points to after the file was moved by another program, and a scan.
#[test]
fn an_entry_follows_its_file() {
    let shot = |s: &Setup| s.out.join("shot.png");
    type Move = fn(&Setup) -> PathBuf;
    let cases: [(&str, Move, bool); 5] = [
        ("renamed in its folder", |s| s.out.join("renamed.png"), true),
        ("into the library", |s| s.lib.join("shot.png"), false),
        ("into a folder of it, under another name", |s| s.lib.join("2024/x.png"), false),
        // (Within its own library folder.)
        ("inside, renamed", |s| s.lib.join("b.png"), false),
        ("copied there, seen, then removed", |s| s.lib.join("copy.png"), false),
    ];
    for (case, to, is_outside) in cases {
        let s = setup("album-follow");
        let from = if case.starts_with("inside") { s.lib.join("a.png") } else { shot(&s) };
        let id = s.add("Trip", &[from.clone(), s.out.join("other.png")]);
        set_rating(&s.conn, std::slice::from_ref(&from), 3).unwrap();
        let to = to(&s);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        if case.starts_with("copied") {
            std::fs::copy(&from, &to).unwrap();
            s.scan();
            std::fs::remove_file(&from).unwrap();
        } else {
            std::fs::rename(&from, &to).unwrap();
        }
        scan_with(&s.conn, false, &[to.parent().unwrap().to_path_buf()].into()).unwrap();
        let shown = s.shown(View::Album(id));
        let it = shown.iter().find(|p| p.path == to).unwrap_or_else(|| panic!("{case}: {shown:?}"));
        assert_eq!((it.rating, it.outside, it.missing, shown.len()), (3, is_outside, false, 2), "{case}");
    }
}

/// Gone, or its disk isn't there: it stays in the album, shown as missing, for as long as it takes.
#[test]
fn a_missing_picture_stays_in_its_album() {
    let s = setup("album-missing");
    let (shot, a) = (s.out.join("shot.png"), s.lib.join("a.png"));
    let id = s.add("Trip", &[shot.clone(), a.clone()]);
    let away = s.d.path().join("away");
    std::fs::rename(&s.out, &away).unwrap();
    std::fs::rename(&a, s.d.path().join("a-elsewhere.png")).unwrap();
    s.scan();
    s.conn.execute("UPDATE pictures SET missing_since = 5 WHERE missing_since IS NOT NULL", []).unwrap();
    s.scan();
    assert!(s.shown(View::Album(id)).iter().all(|p| p.missing));
    assert_eq!((s.paths(View::Album(id)).len(), albums(&s.conn).unwrap()[0].count), (2, 2));
    assert_eq!(s.paths(View::All).len(), 0, "only the album shows it");
    assert_eq!(missing_of(&s.conn, &[shot.clone(), a.clone()]).unwrap().len(), 2);
    // Its marks can still be changed, and it can be taken out.
    assert_eq!(set_rating(&s.conn, std::slice::from_ref(&shot), 2).unwrap(), 1);
    remove_from_album(&s.conn, id, std::slice::from_ref(&a)).unwrap();
    // The disk is there again.
    std::fs::rename(&away, &s.out).unwrap();
    s.scan();
    let shown = s.shown(View::Album(id));
    assert_eq!((shown.len(), shown[0].missing, shown[0].rating), (1, false, 2));
}

/// While a disk is away, a copy of its picture elsewhere doesn't take the picture's place.
#[test]
fn a_copy_doesnt_replace_one_that_is_only_away() {
    let s = setup("album-away");
    let shot = s.out.join("shot.png");
    let id = s.add("Trip", std::slice::from_ref(&shot));
    std::fs::copy(&shot, s.lib.join("copy.png")).unwrap();
    s.scan();
    std::fs::rename(&s.out, s.d.path().join("away")).unwrap();
    s.scan();
    assert_eq!(s.paths(View::Album(id)), [shot]);
}

/// Put in the trash by Apertiph: out of its albums, and at its place in them when it comes back.
#[test]
fn a_trashed_picture_leaves_its_albums_until_it_is_back() {
    let s = setup("album-trash");
    let files = [s.out.join("shot.png"), s.lib.join("a.png"), s.out.join("other.png")];
    let id = s.add("Trip", &files);
    s.add("Second", &files[..1]);
    assert_eq!(albums_with(&s.conn, &files[..1]).unwrap(), 2);
    assert_eq!(albums_with(&s.conn, &files).unwrap(), 2);
    let places = album_places(&s.conn, id, &files).unwrap();
    mark_trashed(&s.conn, &files[..2]).unwrap();
    let kept: Vec<Vec<u8>> = files[..2].iter().map(|f| std::fs::read(f).unwrap()).collect();
    files[..2].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    s.scan();
    assert_eq!(s.paths(View::Album(id)), files[2..]);
    assert!(!is_album_empty(&s.conn, id).unwrap());
    for (f, bytes) in files.iter().zip(kept) {
        std::fs::write(f, bytes).unwrap();
    }
    came_back(&s.conn, &files[..2]).unwrap();
    s.scan();
    assert_eq!(s.paths(View::Album(id)).len(), 3);
    assert_eq!(album_places(&s.conn, id, &files).unwrap(), places);
    // Taken away by another program after that, it is missing, like any other.
    std::fs::remove_file(&files[0]).unwrap();
    s.scan();
    assert!(s.shown(View::Album(id)).iter().any(|p| p.path == files[0] && p.missing));
}

/// Moved in Apertiph: always followed. Out of the library's folders it stays in its albums.
#[test]
fn a_move_in_apertiph_is_followed_anywhere() {
    let s = setup("album-move");
    let (a, there) = (s.lib.join("a.png"), s.out.join("a.png"));
    let id = s.add("Trip", std::slice::from_ref(&a));
    std::fs::rename(&a, &there).unwrap();
    moved(&s.conn, &a, &there).unwrap();
    s.scan();
    let shown = s.shown(View::Album(id));
    assert!(shown.len() == 1 && shown[0].path == there && shown[0].outside, "{shown:?}");
    std::fs::rename(&there, &a).unwrap();
    moved(&s.conn, &there, &a).unwrap();
    let shown = s.shown(View::Album(id));
    assert!(shown.len() == 1 && shown[0].path == a && !shown[0].outside, "{shown:?}");
    // In no album: out of the library, its marks kept should it come back.
    delete_album(&s.conn, id).unwrap();
    std::fs::rename(&a, &there).unwrap();
    moved(&s.conn, &a, &there).unwrap();
    assert!(!known(&s.conn, &there).unwrap() && s.paths(View::All).is_empty());
}

/// A folder taken out of the library: its pictures in albums stay where they are, and in the albums.
#[test]
fn a_folder_taken_out_leaves_its_pictures_in_albums() {
    let s = setup("album-root");
    picture(&s.lib.join("b.png"), 8);
    let a = s.lib.join("a.png");
    let id = s.add("Trip", std::slice::from_ref(&a));
    s.scan();
    remove_root(&s.conn, &s.lib).unwrap();
    s.scan();
    let shown = s.shown(View::Album(id));
    assert!(shown.len() == 1 && shown[0].outside && !shown[0].missing, "{shown:?}");
    assert_eq!(s.paths(View::All), std::slice::from_ref(&a));
    // Added again: no longer outside, though the file is the same.
    add_root(&s.conn, &s.lib).unwrap();
    s.scan();
    assert!(!s.shown(View::Album(id))[0].outside);
    assert_eq!(s.paths(View::Folder(s.lib.clone())).len(), 2);
}

/// The user points out where a missing one is, also when that file is another; and takes that back.
#[test]
fn a_missing_picture_is_pointed_out() {
    let s = setup("album-point");
    let (shot, other) = (s.out.join("shot.png"), s.out.join("other.png"));
    let ids = [s.add("One", std::slice::from_ref(&shot)), s.add("Two", std::slice::from_ref(&shot))];
    set_rating(&s.conn, std::slice::from_ref(&shot), 4).unwrap();
    // The same file, where Apertiph doesn't look.
    let elsewhere = s.d.path().canonicalize().unwrap().join("elsewhere/s.png");
    std::fs::create_dir(elsewhere.parent().unwrap()).unwrap();
    std::fs::rename(&shot, &elsewhere).unwrap();
    s.scan();
    assert!(s.shown(View::Album(ids[0]))[0].missing);
    assert!(point_to(&s.conn, &shot, &elsewhere).unwrap().is_some());
    for id in ids {
        let shown = s.shown(View::Album(id));
        assert!(shown.len() == 1 && shown[0].path == elsewhere && shown[0].rating == 4, "{shown:?}");
    }
    // Another file, with a tag and an album of its own.
    std::fs::remove_file(&elsewhere).unwrap();
    s.add("One", std::slice::from_ref(&other));
    add_tag(&s.conn, std::slice::from_ref(&other), "Boat").unwrap();
    set_rating(&s.conn, std::slice::from_ref(&other), 2).unwrap();
    s.scan();
    let all = |c: &Connection| ids.map(|id| pictures_in(c, &View::Album(id), Sort::default()).unwrap());
    let (before, marks_before) = (all(&s.conn), marks(&s.conn, &other).unwrap());
    let undo = point_to(&s.conn, &elsewhere, &other).unwrap().unwrap();
    for id in ids {
        assert_eq!(s.paths(View::Album(id)), std::slice::from_ref(&other));
    }
    let own = marks(&s.conn, &other).unwrap().unwrap();
    assert_eq!((own.rating, own.tags), (2, vec!["Boat".to_string()]), "it keeps its own marks");
    undo_pointing(&s.conn, &undo).unwrap();
    assert_eq!((all(&s.conn), marks(&s.conn, &other).unwrap()), (before, marks_before));
    // What the user did after pointing stays: with a picture that had marks of its own, and with one
    // that got them all by it.
    let plain = s.lib.join("a.png");
    assert_eq!(marks(&s.conn, &plain).unwrap().unwrap().rating, 0);
    set_favourite(&s.conn, std::slice::from_ref(&elsewhere), true).unwrap();
    add_tag(&s.conn, std::slice::from_ref(&elsewhere), "Gone").unwrap();
    for (to, had) in [(other, vec!["Boat", "New"]), (plain, vec!["New"])] {
        let there = std::slice::from_ref(&to);
        let (old, albums) = (marks(&s.conn, &to).unwrap().unwrap(), all(&s.conn));
        let undo = point_to(&s.conn, &elsewhere, &to).unwrap().unwrap();
        set_rating(&s.conn, there, 5).unwrap();
        add_tag(&s.conn, there, "New").unwrap();
        let later = s.add("Later", there);
        undo_pointing(&s.conn, &undo).unwrap();
        let now = marks(&s.conn, &to).unwrap().unwrap();
        assert_eq!(
            (now.rating, now.tags, now.favourite),
            (5, had.into_iter().map(String::from).collect(), false)
        );
        assert!(now.albums.contains(&"Later".to_string()) && now.albums.len() == old.albums.len() + 1);
        assert!(s.paths(View::Album(later)).contains(&to));
        let places =
            |all: &[Vec<Picture>; 2]| all.clone().map(|v| v.into_iter().map(|p| p.path).collect::<Vec<_>>());
        assert_eq!(places(&all(&s.conn)), places(&albums));
    }
    // Not to what isn't there.
    assert_eq!(point_to(&s.conn, &elsewhere, &s.out.join("nothing.png")).unwrap(), None);
}

/// What can't go in is refused before anything is written: nothing is half done.
#[test]
fn what_cant_go_in_is_refused_whole() {
    let s = setup("album-refuse");
    let good = s.out.join("shot.png");
    let odd = s.out.join(OsStr::from_bytes(b"odd\xff.png"));
    std::fs::copy(&good, &odd).unwrap();
    std::fs::write(s.out.join("notes.png"), "x").unwrap();
    std::fs::write(s.out.join("notes.txt"), "x").unwrap();
    std::os::unix::fs::symlink(s.out.join("nowhere"), s.out.join("dead.png")).unwrap();
    std::os::unix::fs::symlink("/dev/zero", s.out.join("zero.png")).unwrap();
    let pipe = s.out.join("pipe.png");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    let tmp = s.d.path().canonicalize().unwrap().join("tmp/t.png");
    picture(&tmp, 6);
    std::os::unix::fs::symlink(&tmp, s.out.join("to-tmp.png")).unwrap();
    let bad: Vec<(&str, PathBuf)> = vec![
        ("a folder", s.out.clone()),
        ("a device", "/dev/null".into()),
        ("a link to a device", s.out.join("zero.png")),
        ("a pipe", pipe),
        ("a link that leads nowhere", s.out.join("dead.png")),
        ("gone", s.out.join("gone.png")),
        ("no picture", s.out.join("notes.txt")),
        ("a name that isn't text", odd),
        ("a relative path", "shot.png".into()),
    ];
    for (what, path) in bad {
        let r = s.run("New", &[good.clone(), path]);
        assert!(r.is_err(), "{what}: {r:?}");
    }
    for path in [tmp.clone(), s.out.join("to-tmp.png")] {
        assert_eq!(s.run("New", &[good.clone(), path]).unwrap(), Outcome::Temporary(vec![tmp.clone()]));
    }
    assert!(matches!(s.run("  ", std::slice::from_ref(&good)), Err(Error::NoName)));
    assert!(matches!(s.run("New", &[]), Err(Error::NoPictures)));
    assert!(matches!(s.run("New", &vec![good.clone(); 100_001]), Err(Error::TooMany)));
    assert!(albums(&s.conn).unwrap().is_empty() && !known(&s.conn, &good).unwrap());
    // A library folder there is one that the user chose.
    add_root(&s.conn, tmp.parent().unwrap()).unwrap();
    s.add("New", std::slice::from_ref(&tmp));
}

#[test]
fn where_files_dont_last() {
    let places = ["/tmp", "/run/user/1", "/home/u/.cache"].map(PathBuf::from);
    for (path, is_so) in [
        ("/tmp/a.png", true),
        ("/run/user/1/x/a.png", true),
        ("/home/u/.cache/viewer/a.png", true),
        ("/home/u/.var/app/org.example.Chat/cache/a.png", true),
        ("/home/u/.var/app/org.example.Chat/data/a.png", false),
        ("/home/u/tmp/a.png", false),
        ("/tmpfiles/a.png", false),
    ] {
        assert_eq!(is_temporary(&places, Path::new(path)), is_so, "{path}");
    }
}

/// The library folder went to another disk, and a link to it is in its place: however the file is
/// named, it is the library's picture, not one outside.
#[test]
fn a_library_folder_reached_through_a_link() {
    let s = setup("album-link");
    let big = s.d.path().canonicalize().unwrap().join("big");
    std::fs::rename(&s.lib, &big).unwrap();
    std::os::unix::fs::symlink(&big, &s.lib).unwrap();
    s.scan();
    let id = s.add("Trip", &[big.join("a.png")]);
    s.add("Trip", &[s.lib.join("a.png")]);
    let shown = s.shown(View::Album(id));
    assert!(shown.len() == 1 && shown[0].path == s.lib.join("a.png") && !shown[0].outside, "{shown:?}");
}

/// Two scanned pages: one size, the same edges, different in the middle. The library knows them apart.
#[test]
fn pictures_that_only_look_alike_are_two() {
    let s = setup("album-alike");
    let page = |path: &Path, ink: u8| {
        let mut img = image::RgbImage::from_pixel(400, 400, image::Rgb([255; 3]));
        img.put_pixel(200, 200, image::Rgb([ink; 3]));
        img.save(path).unwrap();
    };
    page(&s.lib.join("page.bmp"), 1);
    page(&s.out.join("page.bmp"), 2);
    s.scan();
    let print = fingerprint_now(&s.out.join("page.bmp"));
    assert_eq!(print, fingerprint_now(&s.lib.join("page.bmp")));
    assert!(!has_same_picture(&s.conn, &s.out.join("page.bmp"), &print).unwrap());
    assert!(has_same_picture(&s.conn, &s.lib.join("page.bmp"), &print).unwrap());
    let id = s.add("Pages", &[s.lib.join("page.bmp"), s.out.join("page.bmp")]);
    assert_eq!(s.paths(View::Album(id)).len(), 2);
}

/// Ten times as many take about ten times as long, not a hundred.
#[test]
fn many_pictures_take_their_time_only_once() {
    let s = setup("album-many");
    let plan = |sql: &str| -> String {
        let mut st = s.conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let rows = st.query_map([], |r| r.get::<_, String>(3)).unwrap();
        rows.map(|r| r.unwrap() + "\n").collect()
    };
    let shown = plan(&format!("SELECT 1 FROM pictures p WHERE {}", is_shown("p")));
    assert!(!shown.contains("SCAN album_pictures"), "{shown}");
    assert!(shown.contains("SEARCH album_pictures"), "{shown}");
    let append = plan(&APPEND_TO_ALBUM.replace("?1", "1").replace("?2", "1"));
    assert!(append.contains("album_pictures_position"), "{append}");
}

/// To another library, and one that has other folders: pictures outside are where they were, or missing
/// in their albums; nothing is left out without a word.
#[test]
fn an_export_brings_outside_pictures_along() {
    let s = setup("album-export");
    let (a, shot, other) = (s.lib.join("a.png"), s.out.join("shot.png"), s.out.join("other.png"));
    let album = s.add("Trip", &[shot.clone(), a.clone(), other.clone()]);
    set_rating(&s.conn, std::slice::from_ref(&shot), 5).unwrap();
    remove_from_album(&s.conn, album, std::slice::from_ref(&other)).unwrap();
    add_tag(&s.conn, std::slice::from_ref(&other), "Boat").unwrap();
    s.add("Gone", &[s.out.join("other.png")]);
    let file = s.d.path().join("marks.toml");
    let exported = transfer::export(&s.conn, &file).unwrap();
    assert_eq!((exported.pictures, exported.albums), (3, 2));
    std::fs::rename(&other, s.d.path().join("later.png")).unwrap();

    // A new library, without any folder.
    let mut new = open(&s.d.path().join("new/library.db")).unwrap();
    let got = transfer::import(&mut new, &file).unwrap();
    assert_eq!((got.found, got.missing, got.albums_made), (2, 1, 2));
    let shown = |c: &Connection, name: &str| -> Vec<(PathBuf, bool, bool, u8)> {
        let id = album_named(c, name).unwrap().unwrap().id;
        let all = pictures_in(c, &View::Album(id), Sort { by: SortBy::Name, reverse: false }).unwrap();
        all.into_iter().map(|p| (p.path, p.outside, p.missing, p.rating)).collect()
    };
    assert_eq!(shown(&new, "Trip"), [(a.clone(), true, false, 0), (shot.clone(), true, false, 5)]);
    assert_eq!(shown(&new, "Gone"), [(other.clone(), true, true, 0)]);
    assert_eq!(marks(&new, &other).unwrap().unwrap().tags, ["Boat"]);
    // Again: nothing more. Then its file turns up, in a folder that is added.
    transfer::import(&mut new, &file).unwrap();
    assert_eq!(shown(&new, "Trip").len(), 2);
    let found = s.out.join("found");
    std::fs::create_dir(&found).unwrap();
    std::fs::rename(s.d.path().join("later.png"), found.join("x.png")).unwrap();
    add_root(&new, &found).unwrap();
    scan(&mut new, true).unwrap();
    assert_eq!(shown(&new, "Gone"), [(found.join("x.png"), false, false, 0)]);

    // From when it was called Snaps: its albums' folder means nothing now. And paths that aren't places.
    let old = format!(
        "snaps_export = 1\n[[picture]]\npath = '{0}'\nrating = 9\n[[picture]]\npath = 'a/b.png'\noutside = true\n\
         [[album]]\nname = 'Old'\nfolder = '/x'\npictures = ['{0}', 'a/b.png', '/dev/null']\n\
         [[picture]]\npath = '/dev/null'\n",
        shot.display()
    );
    std::fs::write(&file, old).unwrap();
    let mut other = open(&s.d.path().join("other/library.db")).unwrap();
    transfer::import(&mut other, &file).unwrap();
    let all = shown(&other, "Old");
    assert_eq!(all, [("/dev/null".into(), true, true, 0), (shot, true, false, 5)]);
}

/// Quick edits go along, also of a picture that has nothing else; those that a picture has already stay.
#[test]
fn an_export_brings_quick_edits_along() {
    let s = setup("edits-export");
    let a = s.lib.join("a.png");
    let some = |svg: &str| SavedEdits { svg: svg.into(), fingerprint: whole_fingerprint_now(&a) };
    let first = some("<svg>\n<text>\"it's\" \\ ''' å &amp;</text>\n</svg>\n");
    set_edits(&s.conn, &a, Some(&first)).unwrap();
    let file = s.d.path().join("marks.toml");
    assert_eq!(transfer::export(&s.conn, &file).unwrap().pictures, 1);

    let mut new = open(&s.d.path().join("new/library.db")).unwrap();
    add_root(&new, &s.lib).unwrap();
    scan(&mut new, true).unwrap();
    for _ in 0..2 {
        assert_eq!(transfer::import(&mut new, &file).unwrap().kept_edits, 0);
        assert_eq!(edits(&new, &a).unwrap().as_ref(), Some(&first));
    }
    let own = some("<svg/>");
    set_edits(&new, &a, Some(&own)).unwrap();
    let got = transfer::import(&mut new, &file).unwrap();
    assert_eq!((got.found, got.kept_edits), (1, 1));
    assert_eq!(edits(&new, &a).unwrap(), Some(own));
}

/// A disk with many pictures of a large album is unplugged. The window asks these at each change, on its
/// own thread: they take milliseconds, and once took a quarter of a minute.
#[test]
fn many_missing_pictures_cost_little_time() {
    let s = setup("album-many-missing");
    let id = create_album(&s.conn, "Large").unwrap().unwrap();
    s.conn
        .execute_batch(&format!(
            "WITH RECURSIVE n(i) AS (SELECT 1000 UNION ALL SELECT i + 1 FROM n WHERE i < 50999)
             INSERT INTO pictures (id, path, folder, size, mtime, fingerprint, added, missing_since, outside)
             SELECT i, '/disk/' || i || '.jpg', '/disk', i, i, 'f' || i, i, IIF(i < 6000, 1, NULL), 0 FROM n;
             INSERT INTO album_pictures (album, picture, position)
             SELECT {id}, id, id FROM pictures WHERE id BETWEEN 1000 AND 20999;"
        ))
        .unwrap();
    let start = std::time::Instant::now();
    assert_eq!(albums(&s.conn).unwrap()[0].count, 20_000);
    let shown = pictures_in(&s.conn, &View::Album(id), Sort::default()).unwrap();
    assert_eq!(shown.iter().filter(|p| p.missing).count(), 5000);
    marks(&s.conn, Path::new("/disk/1000.jpg")).unwrap().unwrap();
    super::outside::follow_copies(&s.conn).unwrap();
    // (Without optimisation, and with other tests at the same time.)
    assert!(start.elapsed().as_millis() < 1500, "{:?}", start.elapsed());
}

/// While an Apertiph starts, which forgets the pictures outside that nothing is known of: one that is just
/// put in an album isn't among them, and the answer is that it went in.
#[test]
fn a_starting_apertiph_forgets_none_that_is_being_added() {
    let s = setup("album-starting");
    let is_done = std::sync::atomic::AtomicBool::new(false);
    let done = std::sync::atomic::Ordering::Relaxed;
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let other = open(&s.d.path().join("db/library.db")).unwrap();
            // (At every chance there is, without a pause while the other one writes.)
            other.busy_timeout(std::time::Duration::ZERO).unwrap();
            while !is_done.load(done) {
                let _ = forget_unmarked_outside(&other);
            }
        });
        let added = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for i in 0..150 {
                let shot = s.out.join(format!("{i}.png"));
                image::RgbImage::from_pixel(9, 9, image::Rgb([i, 7, 7])).save(&shot).unwrap();
                let plan = Plan { album: "Trip".into(), files: vec![shot.clone()] };
                match run(&s.conn, &plan, &[]).unwrap() {
                    Outcome::Done { new, .. } => assert_eq!(new, [shot], "{i}"),
                    other => panic!("{other:?}"),
                }
                if i % 2 == 0 {
                    // Taken out again, it is one that may be forgotten; and put in once more.
                    let shot = plan.files.clone();
                    let id = album_named(&s.conn, "Trip").unwrap().unwrap().id;
                    remove_from_album(&s.conn, id, &shot).unwrap();
                    assert!(
                        matches!(run(&s.conn, &plan, &[]).unwrap(), Outcome::Done { added: 1, .. }),
                        "{i}"
                    );
                }
            }
        }));
        is_done.store(true, done);
        added.unwrap();
    });
    assert_eq!(albums(&s.conn).unwrap()[0].count, 150);
}

/// Gone for one scan while the library has a copy: that stands in for it in the album, and leaves again
/// when it is back. Each has the marks it had.
#[test]
fn a_copy_gives_the_place_back() {
    for is_in_library in [false, true] {
        for (own_rating, copys_own) in [(4, 0), (4, 2), (0, 0)] {
            let s = setup("album-stand-in");
            let own = if is_in_library { s.lib.join("a.png") } else { s.out.join("shot.png") };
            let copy = s.lib.join("2024/copy.png");
            let id = s.add("Trip", &[own.clone(), s.out.join("other.png")]);
            set_rating(&s.conn, std::slice::from_ref(&own), own_rating).unwrap();
            std::fs::create_dir(copy.parent().unwrap()).unwrap();
            std::fs::copy(&own, &copy).unwrap();
            s.scan();
            if copys_own > 0 {
                set_rating(&s.conn, std::slice::from_ref(&copy), copys_own).unwrap();
            }
            let before = s.shown(View::Album(id));
            let away = s.d.path().join("away.png");
            for round in 0..2 {
                std::fs::rename(&own, &away).unwrap();
                s.scan();
                // (For long, and Apertiph was started again.)
                s.conn
                    .execute("UPDATE pictures SET missing_since = 5 WHERE missing_since IS NOT NULL", [])
                    .unwrap();
                forget_unmarked_outside(&s.conn).unwrap();
                s.scan();
                let mut there = s.paths(View::Album(id));
                there.sort();
                assert_eq!(there, [copy.clone(), s.out.join("other.png")], "{round}");
                assert_eq!(albums(&s.conn).unwrap()[0].count, 2);
                std::fs::rename(&away, &own).unwrap();
                assert!(s.scan().changed());
                assert_eq!(s.shown(View::Album(id)), before, "{round}");
            }
            let rating = |p: &PathBuf| marks(&s.conn, p).unwrap().unwrap().rating;
            assert_eq!(
                (rating(&own), rating(&copy)),
                (own_rating, if copys_own > 0 { copys_own } else { own_rating })
            );
            // Taken out by the user while it stands in: the album stays without.
            std::fs::rename(&own, &away).unwrap();
            s.scan();
            remove_from_album(&s.conn, id, std::slice::from_ref(&copy)).unwrap();
            std::fs::rename(&away, &own).unwrap();
            s.scan();
            assert_eq!(s.paths(View::Album(id)), [s.out.join("other.png")]);
        }
    }
}

/// The user does something with the copy while it stands in: taken out and put back by Undo, it still
/// gives the place back; put into the album by the user, it stays beside the other.
#[test]
fn a_copy_that_stands_in_can_be_taken_out_or_kept() {
    let s = setup("album-stand-in-user");
    let (own, copy) = (s.out.join("shot.png"), s.lib.join("copy.png"));
    let copies = std::slice::from_ref(&copy);
    let id = s.add("Trip", &[own.clone(), s.out.join("other.png")]);
    std::fs::copy(&own, &copy).unwrap();
    s.scan();
    let (before, away) = (s.shown(View::Album(id)), s.d.path().join("away.png"));
    let is_away = |yes: bool| {
        let (from, to) = if yes { (&own, &away) } else { (&away, &own) };
        std::fs::rename(from, to).unwrap();
        s.scan();
    };
    // Undone while the original is away, and after it is back.
    for is_back_first in [false, true] {
        is_away(true);
        assert!(s.paths(View::Album(id)).contains(&copy));
        let places = album_places(&s.conn, id, copies).unwrap();
        remove_from_album(&s.conn, id, copies).unwrap();
        if is_back_first {
            is_away(false);
        }
        put_back_in_albums(&s.conn, id, &places).unwrap();
        if is_back_first {
            s.scan();
        } else {
            is_away(false);
        }
        assert_eq!(s.shown(View::Album(id)), before, "back first: {is_back_first}");
    }
    is_away(true);
    assert_eq!(s.add("Trip", copies), id);
    let shown = s.paths(View::Album(id));
    assert!(shown.len() == 2 && shown.contains(&copy), "{shown:?}");
    assert_eq!(albums(&s.conn).unwrap()[0].count, 2);
    for _ in 0..2 {
        is_away(false);
        let shown = s.paths(View::Album(id));
        assert!(shown.len() == 3 && shown.contains(&copy) && shown.contains(&own), "{shown:?}");
        is_away(true);
    }
}

/// Another file has its name now, and it comes back beside that under a new one: a scan finds it. Where
/// none looks, the user does.
#[test]
fn a_picture_whose_name_was_taken_is_found() {
    for by_hand in [false, true] {
        let s = setup("album-name-taken");
        let (shot, away) = (s.out.join("shot.png"), s.d.path().join("away.png"));
        let id = s.add("Trip", std::slice::from_ref(&shot));
        set_rating(&s.conn, std::slice::from_ref(&shot), 5).unwrap();
        std::fs::rename(&shot, &away).unwrap();
        s.scan();
        s.conn.execute("UPDATE pictures SET missing_since = 5 WHERE missing_since IS NOT NULL", []).unwrap();
        picture(&shot, 77);
        s.scan();
        let gone = s.shown(View::Album(id));
        assert!(gone.len() == 1 && gone[0].missing, "{gone:?}");
        assert_eq!(path_before(&gone[0].path), shot);
        let back =
            if by_hand { s.d.path().canonicalize().unwrap().join("x/b.png") } else { s.out.join("b.png") };
        std::fs::create_dir_all(back.parent().unwrap()).unwrap();
        std::fs::rename(&away, &back).unwrap();
        s.scan();
        if by_hand {
            assert!(point_to(&s.conn, &gone[0].path, &back).unwrap().is_some());
        }
        let shown = s.shown(View::Album(id));
        let is: Vec<_> = shown.iter().map(|p| (p.path.clone(), p.rating, p.missing)).collect();
        assert_eq!(is, [(back, 5, false)]);
    }
}

/// The folder mounted in a second place: a file reached that way is the picture there is.
#[test]
fn a_file_reached_through_another_mount_is_one_picture() {
    const IN_CHILD: &str = "APERTIPH_TEST_MOUNTS";
    if let Some(top) = std::env::var_os(IN_CHILD).map(PathBuf::from) {
        let conn = open(&top.join("db/library.db")).unwrap();
        add_root(&conn, &top.join("lib")).unwrap();
        let add =
            |files: &[PathBuf]| match run(&conn, &Plan { album: "Trip".into(), files: files.into() }, &[]) {
                Ok(Outcome::Done { new, .. }) => new,
                other => panic!("{other:?}"),
            };
        let (shot, a) = (top.join("out/shot.png"), top.join("lib/a.png"));
        assert_eq!(add(&[shot.clone(), a.clone()]), [shot, a]);
        assert_eq!(
            add(&[top.join("again/shot.png"), top.join("again-lib/a.png")]),
            [""; 0].map(PathBuf::from)
        );
        // (Two names in one file system are two pictures.)
        let linked = top.join("out/linked.png");
        std::fs::hard_link(top.join("out/shot.png"), &linked).unwrap();
        assert_eq!(add(std::slice::from_ref(&linked)), [linked]);
        return;
    }
    let d = TempDir::new("album-mounts");
    let top = d.path().canonicalize().unwrap();
    picture(&top.join("lib/a.png"), 1);
    picture(&top.join("out/shot.png"), 2);
    for dir in ["again", "again-lib"] {
        std::fs::create_dir(top.join(dir)).unwrap();
    }
    let in_own_mounts = |script: &str| {
        let mut c = std::process::Command::new("unshare");
        c.args(["--user", "--map-root-user", "--mount", "sh", "-ec", script, "sh"]).arg(&top);
        c
    };
    if !in_own_mounts("mount --bind \"$1/out\" \"$1/again\"").output().is_ok_and(|o| o.status.success()) {
        eprintln!("nothing can be mounted here: skipped");
        return;
    }
    let name = "library::album_tests::a_file_reached_through_another_mount_is_one_picture";
    let out = in_own_mounts(
        "mount --bind \"$1/out\" \"$1/again\"; mount --bind \"$1/lib\" \"$1/again-lib\"; exec \"$2\" --exact \"$3\"",
    )
    .arg(std::env::current_exe().unwrap())
    .arg(name)
    .env(IN_CHILD, &top)
    .output()
    .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && said.contains("1 passed"),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The ways to all albums, as the sidebar lists them.
fn ways(conn: &Connection) -> Vec<String> {
    listed(&album_tree(conn).unwrap(), None).iter().map(ListedAlbum::way).collect()
}

/// Albums at these ways (`Comics/Hero`), those around them made too; their ids.
fn albums_at<const N: usize>(conn: &Connection, ways: [&str; N]) -> [i64; N] {
    ways.map(|way| {
        way.split('/').fold(None, |at, name| {
            album_at(conn, name, at).unwrap().or_else(|| create_album_in(conn, name, at).unwrap())
        })
    })
    .map(Option::unwrap)
}

fn count(conn: &Connection, id: i64) -> usize {
    album_tree(conn).unwrap().iter().find_map(|a| a.find(id)).unwrap().count
}

#[test]
fn an_album_has_what_is_in_its_sub_albums() {
    let s = setup("sub-albums");
    let (a, shot, other) = (s.lib.join("a.png"), s.out.join("shot.png"), s.out.join("other.png"));
    let before = [&a, &shot, &other].map(|p| std::fs::read(p).unwrap());
    let [comics, hero, old] = albums_at(&s.conn, ["Comics", "Comics/Hero", "Comics/Hero/Old"]);
    let [elsewhere] = albums_at(&s.conn, ["Elsewhere"]);
    s.add("Hero", &[a.clone(), shot.clone()]);
    s.add("Comics/Hero/Old", &[shot.clone(), other.clone()]);
    s.add("Elsewhere", std::slice::from_ref(&other));
    let shown = |id| {
        let paths = s.paths(View::Album(id));
        assert_eq!(count(&s.conn, id), paths.len());
        paths
    };
    // One that is in two of them shows once.
    let all = [a.clone(), other.clone(), shot.clone()];
    assert_eq!((shown(comics), shown(hero)), (all.to_vec(), all.to_vec()));
    assert_eq!(shown(old), [other.clone(), shot.clone()]);
    let put_in: Vec<_> = albums_of(&s.conn, &shot).unwrap().iter().map(|a| a.id).collect();
    assert_eq!(put_in, [hero, old], "not those around them");
    assert_eq!(marks(&s.conn, &shot).unwrap().unwrap().albums, ["Comics › Hero", "Comics › Hero › Old"]);

    // Taken out of the outermost: out of those in it, not out of another. And back where it was.
    let both = [shot.clone(), other.clone()];
    let places = album_places(&s.conn, comics, &both).unwrap();
    assert_eq!(places.iter().map(|p| p.album).collect::<Vec<_>>(), [hero, old, old]);
    remove_from_album(&s.conn, comics, &both).unwrap();
    assert_eq!((shown(comics), shown(old), shown(elsewhere)), (vec![a], vec![], vec![other.clone()]));
    put_back_in_albums(&s.conn, comics, &places).unwrap();
    assert_eq!((shown(comics), shown(old).len()), (all.to_vec(), 2));
    assert_eq!(album_places(&s.conn, comics, &both).unwrap(), places);
    // Put into it as well, and that taken back: the one further down keeps it.
    s.add("Comics", &both[..1]);
    take_back_from_album(&s.conn, comics, &both[..1]).unwrap();
    assert_eq!(shown(comics), all);

    // One moved away takes its own along.
    assert_eq!(move_album(&s.conn, old, None).unwrap(), Move::Done);
    assert_eq!(
        (shown(comics), shown(old)),
        (all[..1].iter().chain(&all[2..]).cloned().collect(), both_sorted(&both))
    );
    assert_eq!(move_album(&s.conn, old, Some(hero)).unwrap(), Move::Done);
    // Deleted: those in it go too, and all pictures stay in the one around it, in order.
    albums_at(&s.conn, ["Comics/Hero/Old/Older", "Comics/Robots"]);
    delete_album(&s.conn, hero).unwrap();
    assert_eq!(ways(&s.conn), ["Comics", "Comics › Robots", "Elsewhere"]);
    assert_eq!(shown(comics), all);
    let mut places = album_places(&s.conn, comics, &all).unwrap();
    places.sort_by_key(|p| p.position);
    assert_eq!(places.iter().map(|p| &p.path).collect::<Vec<_>>(), [&all[0], &shot, &other]);
    // The outermost: all in it go, and no picture is lost to the library or to another album.
    delete_album(&s.conn, comics).unwrap();
    assert_eq!(ways(&s.conn), ["Elsewhere"]);
    assert_eq!(shown(elsewhere), std::slice::from_ref(&other));
    assert_eq!([&all[0], &shot, &other].map(|p| std::fs::read(p).unwrap()), before);
}

fn both_sorted(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut paths = paths.to_vec();
    paths.sort();
    paths
}

#[test]
fn a_name_is_one_albums_only_in_the_same_place() {
    let s = setup("sub-album-names");
    let all = ["Comics/Hero/Covers", "Comics/Robots/Covers", "Covers", "Comics/Comics"];
    let [hero, robots, top, inner] = albums_at(&s.conn, all);
    let [comics, hero_album] = albums_at(&s.conn, ["Comics", "Comics/Hero"]);
    assert_eq!(albums(&s.conn).unwrap().len(), 7);
    // Beside each other they can't, whatever the case; nor in none.
    for (name, parent) in [("covers", Some(hero_album)), ("COVERS", None), ("New", Some(77)), (" ", None)] {
        assert_eq!(create_album_in(&s.conn, name, parent).unwrap(), None, "{name}");
    }
    assert!(
        !rename_album(&s.conn, hero_album, "robots").unwrap()
            && !rename_album(&s.conn, comics, "Covers").unwrap()
    );
    assert!(rename_album(&s.conn, hero_album, "HERO").unwrap(), "its own, written in another way");
    assert!(rename_album(&s.conn, hero_album, "Hero").unwrap());

    // By name: the outermost, else the only one; else the user has to say which.
    let called = |text: &str| match album_called(&s.conn, text).unwrap() {
        Called::One { id, .. } => vec![id.to_string()],
        Called::Several(ways) => ways,
        Called::None => vec![],
    };
    assert_eq!((called("covers"), called(" Comics ")), (vec![top.to_string()], vec![comics.to_string()]));
    assert_eq!(called("comics/robots/COVERS"), [robots.to_string()]);
    assert_eq!((called("Hero"), called("Robots/Covers")), (vec![hero_album.to_string()], vec![]));
    delete_album(&s.conn, top).unwrap();
    assert_eq!(called("Covers"), ["Comics › Hero › Covers", "Comics › Robots › Covers"]);
    let a = [s.lib.join("a.png")];
    let said = s.run("Covers", &a).unwrap_err().to_string();
    assert!(said.contains("Comics › Hero › Covers, Comics › Robots › Covers"), "{said}");
    assert_eq!(s.add("Comics/Hero/Covers", &a), hero);
    // Made where the way says, if that is there; else it is a name with a stroke in it.
    s.add("comics/hero/Drafts", &a);
    s.add("AC/DC", &a);
    let now = ways(&s.conn);
    assert!(now.contains(&"Comics › Hero › Drafts".into()) && now.contains(&"AC/DC".into()), "{now:?}");
    let picked = AlbumChoice::Picked { id: robots, name: "Covers".into() };
    let into = |album| run(&s.conn, &Plan { album, files: a.to_vec() }, &[]);
    assert!(matches!(into(picked), Ok(Outcome::Done { album_id, made: false, .. }) if album_id == robots));
    let gone = AlbumChoice::Picked { id: 77, name: "Covers".into() };
    assert!(matches!(into(gone), Err(Error::Gone)));
    let Ok(Outcome::Done { album_id: new, made: true, .. }) = into(AlbumChoice::New("Covers".into())) else {
        panic!("a new one in none, though others have the name")
    };
    assert!(matches!(into(AlbumChoice::New("covers".into())), Err(Error::NameTaken)));

    // Moving: never into itself or what is in it, nor beside one with the name.
    for (id, parent) in [(comics, comics), (comics, hero_album), (comics, hero), (hero, 77), (77, comics)] {
        assert_eq!(move_album(&s.conn, id, Some(parent)).unwrap(), Move::Impossible, "{id} in {parent}");
    }
    assert_eq!(move_album(&s.conn, robots, Some(hero_album)).unwrap(), Move::NameTaken);
    assert_eq!(move_album(&s.conn, robots, None).unwrap(), Move::NameTaken);
    assert_eq!(move_album(&s.conn, robots, Some(inner)).unwrap(), Move::Done);
    assert_eq!(move_album(&s.conn, robots, Some(inner)).unwrap(), Move::Done, "where it is");
    let goes_to = |id| listed(&album_tree(&s.conn).unwrap(), Some(id)).len();
    assert_eq!((goes_to(comics), goes_to(hero_album)), (2, 6), "neither itself nor what is in it");

    // Deleted, with those in it: albums with their names elsewhere stay.
    delete_album(&s.conn, comics).unwrap();
    assert_eq!(ways(&s.conn), ["AC/DC", "Covers"]);
    assert_eq!(count(&s.conn, new), 1);
    let [outer, _] = albums_at(&s.conn, ["Same", "Same/Same"]);
    delete_album(&s.conn, outer).unwrap();
    assert_eq!(ways(&s.conn), ["AC/DC", "Covers"]);
}

#[test]
fn an_export_brings_sub_albums_along() {
    let s = setup("sub-albums-export");
    let a = [s.lib.join("a.png")];
    let shot = [s.out.join("shot.png")];
    albums_at(&s.conn, ["Z/Covers", "Z/Middle/Covers", "Covers", "Z/Empty"]);
    s.add("Z/Covers", &a);
    s.add("Z/Middle/Covers", &shot);
    let file = s.d.path().join("export.toml");
    transfer::export(&s.conn, &file).unwrap();
    let mut other = open(&s.d.path().join("other/library.db")).unwrap();
    let got = transfer::import(&mut other, &file).unwrap();
    assert_eq!((ways(&other), got.albums_made), (ways(&s.conn), 6));
    let has = |c: &Connection, way: &str| {
        let Called::One { id, .. } = album_called(c, way).unwrap() else { panic!("{way}") };
        pictures_in(c, &View::Album(id), Sort::default()).unwrap().len()
    };
    assert_eq!(["Z", "Z/Covers", "Z/Middle/Covers", "Covers"].map(|w| has(&other, w)), [2, 1, 1, 0]);
    // Again: nothing more.
    assert_eq!(transfer::import(&mut other, &file).unwrap().albums_made, 0);

    // From before there were sub-albums: into the one with that name, wherever the user has put it since.
    let old = format!(
        "snaps_export = 1\n[[picture]]\npath = '{0}'\n[[album]]\nname = 'Middle'\npictures = ['{0}']\n\
         [[album]]\nname = 'New'\n[[album]]\nname = ' '\nin = ['Z', '']\n",
        a[0].display()
    );
    std::fs::write(&file, old).unwrap();
    assert_eq!(transfer::import(&mut other, &file).unwrap().albums_made, 1);
    assert_eq!((has(&other, "Z/Middle"), has(&other, "New")), (2, 0));
}

/// Speed: what the window reads each time something changes.
#[test]
fn many_albums_cost_little_time() {
    let s = setup("many-albums");
    s.conn
        .execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1000 UNION ALL SELECT i + 1 FROM n WHERE i < 20999)
             INSERT INTO pictures (id, path, folder, size, mtime, fingerprint, added)
             SELECT i, '/disk/' || i || '.jpg', '/disk', i, i, 'f' || i, i FROM n;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 300)
             INSERT INTO albums (id, name, parent) SELECT i, 'a' || i, IIF(i = 1, NULL, i / 5 + 1) FROM n WHERE i != 1
             UNION ALL SELECT 1, 'a1', NULL ORDER BY 1;
             INSERT INTO album_pictures (album, picture, position) SELECT id % 300 + 1, id, id FROM pictures WHERE id >= 1000;",
        )
        .unwrap();
    let start = std::time::Instant::now();
    assert_eq!(count(&s.conn, 1), 20_000);
    assert_eq!(first_pictures_in(&s.conn, &View::Album(1), Sort::default(), None).unwrap().len(), 20_000);
    println!("{:?}", start.elapsed());
    assert!(start.elapsed().as_secs() < 3, "{:?}", start.elapsed());
}

#[test]
fn undo_after_an_album_is_gone_loses_no_picture() {
    let s = setup("sub-album-gone");
    let (a, shot) = (s.lib.join("a.png"), s.out.join("shot.png"));
    let both = [a.clone(), shot.clone()];
    let [comics, hero] = albums_at(&s.conn, ["Comics", "Comics/Hero"]);
    s.add("Comics", &both[..1]);
    s.add("Comics/Hero", &both);
    assert_eq!(albums_with(&s.conn, &both[1..]).unwrap(), 2, "the one around it too");
    let places = album_places(&s.conn, comics, &both).unwrap();
    remove_from_album(&s.conn, comics, &both).unwrap();
    delete_album(&s.conn, hero).unwrap();
    // A new album doesn't take the old one's number, or it would get the pictures.
    let new = create_album_in(&s.conn, "Unrelated", None).unwrap().unwrap();
    assert_ne!(new, hero);
    put_back_in_albums(&s.conn, comics, &places).unwrap();
    assert_eq!((s.paths(View::Album(comics)), count(&s.conn, new)), (both.to_vec(), 0));
    // All gone: nothing to put them in, and nothing goes wrong.
    delete_album(&s.conn, comics).unwrap();
    put_back_in_albums(&s.conn, comics, &places).unwrap();
}

#[test]
fn an_albums_name_can_be_typed_with_other_spaces() {
    let s = setup("album-spaces");
    let a = [s.lib.join("a.png")];
    let [trip, hero, stroke] = albums_at(&s.conn, ["My Trip", "Comics/Hero", "AC/DC"]);
    for (typed, album) in
        [(" My  Trip", trip), ("Comics / Hero", hero), ("comics/  hero ", hero), ("AC / DC", stroke)]
    {
        assert_eq!(s.add(typed, &a), album, "{typed}");
    }
    // Two at the same way as it is typed: the user has to say which.
    create_album_in(&s.conn, "AC/DC", None).unwrap().unwrap();
    assert_eq!(
        album_called(&s.conn, "AC/DC").unwrap(),
        Called::Several(vec!["AC › DC".into(), "AC/DC".into()])
    );
    // Said before the user is asked where to save one that won't last.
    let temporary = [s.out.canonicalize().unwrap()];
    let plan = |album: &str| Plan { album: album.into(), files: vec![s.out.join("shot.png")] };
    assert!(matches!(run(&s.conn, &plan("AC/DC"), &temporary), Err(Error::Several(..))));
    assert!(matches!(run(&s.conn, &plan("My Trip"), &temporary), Ok(Outcome::Temporary(_))));
}

/// A picture that stands in for a missing one in one album, and was put in the other itself: with one of
/// them deleted, both the picture and the missing one stay.
#[test]
fn a_stand_in_and_its_original_survive_a_deletion() {
    for stands_in_the_outer in [true, false] {
        let s = setup("sub-album-stand-in");
        let [comics, hero] = albums_at(&s.conn, ["Comics", "Comics/Hero"]);
        let both = [s.lib.join("a.png"), s.out.join("shot.png")];
        s.add("Comics", &both[..1]);
        s.add("Comics/Hero", &both[..1]);
        let id = |p: &PathBuf| -> i64 {
            s.conn
                .query_row("SELECT id FROM pictures WHERE path = ?1", [p.to_string_lossy()], |r| r.get(0))
                .unwrap()
        };
        s.add("Other", &both[1..]);
        let in_album = if stands_in_the_outer { comics } else { hero };
        s.conn
            .execute(
                "UPDATE album_pictures SET stands_in_for = ?1 WHERE album = ?2 AND picture = ?3",
                [id(&both[1]), in_album, id(&both[0])],
            )
            .unwrap();
        delete_album(&s.conn, hero).unwrap();
        assert_eq!(s.paths(View::Album(comics)), both);
        assert!(album_places(&s.conn, comics, &both).unwrap().iter().all(|p| p.stands_in_for.is_none()));
    }
}

/// A copy stands in for one missing picture in an album, and for another in the one around it.
#[test]
fn a_copy_that_stands_in_for_two_survives_a_deletion() {
    let s = setup("sub-album-two-stand-ins");
    let [comics, hero] = albums_at(&s.conn, ["Comics", "Comics/Hero"]);
    let files = [s.lib.join("a.png"), s.out.join("other.png"), s.out.join("shot.png")];
    s.add("Comics", &files[..1]);
    s.add("Comics/Hero", &files[..1]);
    s.add("Elsewhere", &files[1..]);
    let stands_in = "UPDATE album_pictures SET stands_in_for = (SELECT id FROM pictures WHERE path = ?1) WHERE album = ?2";
    for (missing, album) in [(&files[1], comics), (&files[2], hero)] {
        s.conn.execute(stands_in, rusqlite::params![missing.to_string_lossy(), album]).unwrap();
    }
    delete_album(&s.conn, hero).unwrap();
    let places = album_places(&s.conn, comics, &files).unwrap();
    let of = |p: &PathBuf| places.iter().find(|place| place.path == *p).map(|p| p.stands_in_for.is_some());
    assert_eq!(
        (of(&files[0]), of(&files[2])),
        (Some(true), Some(false)),
        "it stands in for one, the other is in it"
    );
}

/// Version 9 makes the albums' tables anew: all that is in them stays, and what another program left
/// behind doesn't stop it.
#[test]
fn an_upgrade_to_sub_albums_loses_nothing() {
    let d = TempDir::new("album-version-9");
    let db = d.path().join("library.db");
    let old = Connection::open(&db).unwrap();
    super::schema::upgrade(&old, 0, 8).unwrap();
    old.execute_batch(
        "PRAGMA foreign_keys = OFF;
         INSERT INTO pictures (id, path, folder, size, mtime, fingerprint, missing_since)
             VALUES (1, '/x/a.png', '/x', 1, 1, 'f', NULL), (2, '/x/b.png', '/x', 1, 1, 'g', 5);
         INSERT INTO albums (id, name, created) VALUES (3, 'Trip', 7), (9, 'Åre', NULL), (10, 'åre', 8);
         INSERT INTO album_pictures (album, picture, position, stands_in_for)
             VALUES (3, 1, 4, 2), (3, 2, 1, NULL), (10, 1, 2, 77), (3, 88, 3, NULL), (99, 1, 1, NULL);",
    )
    .unwrap();
    drop(old);
    let c = open(&db).unwrap();
    let rows = |sql: &str| -> Vec<String> {
        let mut st = c.prepare(sql).unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(
        rows("SELECT concat_ws('|', id, name, created, parent) FROM albums ORDER BY id"),
        ["3|Trip|7", "9|Åre", "10|åre|8"]
    );
    assert_eq!(
        rows("SELECT concat_ws('|', album, picture, position, stands_in_for) FROM album_pictures ORDER BY 1"),
        ["10|1|2", "3|1|4|2", "3|2|1"]
    );
    assert!(rows("SELECT \"table\" FROM pragma_foreign_key_check").is_empty());
    // Numbers go on after the last.
    assert_eq!(create_album_in(&c, "New", Some(3)).unwrap(), Some(11));
    delete_album(&c, 3).unwrap();
    assert_eq!(rows("SELECT name FROM albums ORDER BY id"), ["Åre", "åre"]);
    assert_eq!(album_pictures_of(&c, 3), 0);
}

fn album_pictures_of(conn: &Connection, album: i64) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM album_pictures WHERE album = ?1", [album], |r| r.get(0)).unwrap()
}
