//! Albums point to pictures: what goes in, what becomes of an entry when its file moves or goes, and
//! that no file is ever touched.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::add_to_album::{AddToAlbumPlan, AddToAlbumResult, AlbumChoice, Error, add_pictures};
use super::*;
use crate::testutil::TempDir;

struct Setup {
    temp_dir: TempDir,
    conn: Connection,
    /// A library folder with `a.png`, and a folder outside the library with `shot.png` and `other.png`.
    library_folder: PathBuf,
    outside_folder: PathBuf,
}

fn save_picture(path: &Path, seed: u8) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    image::RgbImage::from_pixel(8, 8, image::Rgb([seed, 0, 0])).save(path).unwrap();
}

fn setup(name: &str) -> Setup {
    let temp_dir = TempDir::new(name);
    let top_folder = temp_dir.path().canonicalize().unwrap();
    let (library_folder, outside_folder) = (top_folder.join("lib"), top_folder.join("out"));
    save_picture(&library_folder.join("a.png"), 1);
    save_picture(&outside_folder.join("shot.png"), 2);
    save_picture(&outside_folder.join("other.png"), 3);
    let conn = open(&temp_dir.path().join("db/library.db")).unwrap();
    add_root(&conn, &library_folder).unwrap();
    let setup = Setup { temp_dir, conn, library_folder, outside_folder };
    setup.scan();
    setup
}

impl Setup {
    fn scan(&self) -> ScanReport {
        scan_with(&self.conn, true, &Default::default()).unwrap()
    }

    fn try_add(&self, album: &str, files: &[PathBuf]) -> Result<AddToAlbumResult, Error> {
        add_pictures(
            &self.conn,
            &AddToAlbumPlan { album: album.into(), files: files.to_vec() },
            &[self.temp_dir.path().join("tmp")],
        )
    }

    fn add(&self, album: &str, files: &[PathBuf]) -> i64 {
        match self.try_add(album, files) {
            Ok(AddToAlbumResult::Added { album_id, .. }) => album_id,
            outcome => panic!("{outcome:?}"),
        }
    }

    fn shown(&self, view: View) -> Vec<Picture> {
        pictures_in(&self.conn, &view, Sort { by: SortBy::Name, is_reversed: false }).unwrap()
    }

    fn paths(&self, view: View) -> Vec<PathBuf> {
        self.shown(view).into_iter().map(|picture| picture.path).collect()
    }
}

/// Every file, link and folder below `folder`: its contents (for a link, where it leads), its date and its
/// inode number.
fn all_files(folder: &Path) -> BTreeMap<PathBuf, (Vec<u8>, i64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        let (path, metadata) = (entry.path(), entry.path().symlink_metadata().unwrap());
        if metadata.is_dir() {
            files.extend(all_files(&path));
        }
        let contents = match (metadata.is_symlink(), metadata.is_file()) {
            (true, _) => std::fs::read_link(&path).unwrap().as_os_str().as_bytes().to_vec(),
            (_, true) => std::fs::read(&path).unwrap(),
            _ => vec![],
        };
        files.insert(
            path,
            (contents, metadata.mtime() * 1_000_000_000 + metadata.mtime_nsec(), metadata.ino()),
        );
    }
    files
}

/// Whatever is done with albums, every file is byte for byte where it was: same contents, date and
/// place on the disk, and none more.
#[test]
fn no_album_action_touches_a_file() {
    let setup = setup("album-files");
    let (inside_picture, shot, other) = (
        setup.library_folder.join("a.png"),
        setup.outside_folder.join("shot.png"),
        setup.outside_folder.join("other.png"),
    );
    std::fs::write(setup.outside_folder.join("shot.png.xmp"), "edits").unwrap();
    save_picture(&setup.library_folder.join("sub/other.png"), 3); // the same picture as the one outside
    std::os::unix::fs::symlink(&shot, setup.outside_folder.join("link.png")).unwrap();
    let link = setup.outside_folder.join("link.png");
    setup.scan();
    let all_contents = || (all_files(&setup.library_folder), all_files(&setup.outside_folder));
    let files_before = all_contents();

    let trip = setup.add("Trip", &[inside_picture.clone(), shot.clone(), other.clone(), link]);
    assert_eq!(setup.paths(View::Album(trip)).len(), 3);
    setup.add("Trip", std::slice::from_ref(&shot));
    let second = setup.add("Second", &[shot.clone(), inside_picture.clone()]);
    let memberships = album_memberships(&setup.conn, trip, std::slice::from_ref(&shot)).unwrap();
    remove_from_album(&setup.conn, trip, std::slice::from_ref(&shot)).unwrap();
    put_back_in_albums(&setup.conn, trip, &memberships).unwrap();
    rename_album(&setup.conn, second, "Third").unwrap();
    set_rating(&setup.conn, std::slice::from_ref(&shot), 4).unwrap();
    let replacement = relink_missing_picture(&setup.conn, &shot, &other).unwrap().unwrap();
    undo_replacement(&setup.conn, &replacement).unwrap();
    setup.scan();
    let export = setup.temp_dir.path().join("export.toml");
    transfer::export(&setup.conn, &export).unwrap();
    let mut other_conn = open(&setup.temp_dir.path().join("db/second.db")).unwrap();
    transfer::import(&mut other_conn, &export).unwrap();
    delete_album(&setup.conn, trip).unwrap();
    delete_album(&setup.conn, second).unwrap();
    remove_root(&setup.conn, &setup.library_folder).unwrap();
    forget_unmarked_outside(&setup.conn).unwrap();
    setup.scan();
    assert!(all_contents() == files_before, "a file was changed, moved, added or removed");
}

#[test]
fn library_pictures_go_straight_in() {
    let setup = setup("album-inside");
    let outcome = setup
        .try_add("Trip", &[setup.library_folder.join("a.png"), setup.library_folder.join("../lib/a.png")])
        .unwrap();
    assert!(
        matches!(&outcome, AddToAlbumResult::Added { album_name, added_count: 1, is_new_album: true, .. } if album_name == "Trip"),
        "{outcome:?}"
    );
    let outcome = setup.try_add("trip", &[setup.library_folder.join("a.png")]).unwrap();
    assert!(matches!(outcome, AddToAlbumResult::Added { added_count: 0, is_new_album: false, .. }));
    // One saved just now, which no scan has seen.
    save_picture(&setup.library_folder.join("new.png"), 9);
    let album = setup.add("Trip", &[setup.library_folder.join("new.png")]);
    assert_eq!(
        setup.paths(View::Album(album)),
        [setup.library_folder.join("a.png"), setup.library_folder.join("new.png")]
    );
    assert!(setup.shown(View::Album(album)).iter().all(|picture| !picture.is_outside));
}

/// Two albums point to one file, outside the library's folders. Only that file is in the library.
#[test]
fn an_outside_picture_has_an_entry_of_its_own() {
    let setup = setup("album-outside");
    let shot = setup.outside_folder.join("shot.png");
    let albums =
        [setup.add("One", std::slice::from_ref(&shot)), setup.add("Two", std::slice::from_ref(&shot))];
    for album in albums {
        let shown = setup.shown(View::Album(album));
        assert!(shown.len() == 1 && shown[0].is_outside && !shown[0].is_missing, "{shown:?}");
    }
    assert!(
        !is_in_library(&setup.conn, &setup.outside_folder.join("other.png")).unwrap(),
        "its folder isn't taken in"
    );
    assert_eq!(roots(&setup.conn).unwrap(), std::slice::from_ref(&setup.library_folder));
    assert_eq!(set_rating(&setup.conn, std::slice::from_ref(&shot), 5).unwrap(), 1);
    add_tag(&setup.conn, std::slice::from_ref(&shot), "Boat").unwrap();
    let edits = SavedEdits { svg: "<svg/>".into(), fingerprint: "x".into() };
    assert!(set_edits(&setup.conn, &shot, Some(&edits)).unwrap());
    setup.scan();
    let tag = all_tags(&setup.conn).unwrap()[0].id;
    for view in [View::AllPictures, View::Rated(5), View::Tag(tag), View::Recent] {
        assert!(setup.paths(view.clone()).contains(&shot), "{view:?}");
    }
    assert!(!setup.paths(View::Folder(setup.outside_folder.clone())).contains(&shot));
    let tree = folder_tree(&setup.conn).unwrap();
    assert_eq!((tree.len(), tree[0].total_count()), (1, 1), "not under Folders");
    assert_eq!(view_counts(&setup.conn).unwrap().all_pictures, 2);
    assert_eq!(marks_of(&setup.conn, &shot).unwrap().unwrap().albums, ["One", "Two"]);

    // The albums go: it stays, for its marks. Without any it doesn't show, and Undo can still give them
    // back; the next start forgets it.
    albums.iter().for_each(|album| delete_album(&setup.conn, *album).unwrap());
    assert_eq!((setup.paths(View::AllPictures).len(), forget_unmarked_outside(&setup.conn).unwrap()), (2, 0));
    set_rating(&setup.conn, std::slice::from_ref(&shot), 0).unwrap();
    remove_tag(&setup.conn, std::slice::from_ref(&shot), "Boat").unwrap();
    set_edits(&setup.conn, &shot, None).unwrap();
    assert_eq!(
        (setup.paths(View::AllPictures).len(), view_counts(&setup.conn).unwrap().all_pictures),
        (1, 1)
    );
    set_favourite(&setup.conn, std::slice::from_ref(&shot), true).unwrap();
    assert_eq!(setup.paths(View::AllPictures).len(), 2);
    set_favourite(&setup.conn, std::slice::from_ref(&shot), false).unwrap();
    assert_eq!(forget_unmarked_outside(&setup.conn).unwrap(), 1);
    assert!(!is_in_library(&setup.conn, &shot).unwrap());
}

/// One in a hidden folder of a library folder: no scan looks there, so it is kept as one outside.
#[test]
fn a_hidden_folder_is_outside() {
    let setup = setup("album-hidden");
    let hidden = setup.library_folder.join(".private/h.png");
    save_picture(&hidden, 7);
    let album = setup.add("Trip", std::slice::from_ref(&hidden));
    setup.scan();
    let shown = setup.shown(View::Album(album));
    assert!(shown.len() == 1 && shown[0].is_outside && !shown[0].is_missing, "{shown:?}");
    // It isn't in the sidebar's folders, nor counted there.
    let tree = folder_tree(&setup.conn).unwrap();
    assert_eq!((tree.len(), tree[0].own_count, tree[0].children.len()), (1, 1, 0), "{tree:?}");
    // Moved into it, and out again.
    let (inside_picture, hidden_path) =
        (setup.library_folder.join("a.png"), setup.library_folder.join(".private/a.png"));
    setup.add("Trip", std::slice::from_ref(&inside_picture));
    for (from, to, is_outside) in
        [(&inside_picture, &hidden_path, true), (&hidden_path, &inside_picture, false)]
    {
        std::fs::rename(from, to).unwrap();
        record_move(&setup.conn, from, to).unwrap();
        setup.scan();
        let pictures = setup.shown(View::Album(album));
        assert!(
            pictures.iter().any(|picture| picture.path == *to
                && picture.is_outside == is_outside
                && !picture.is_missing),
            "{pictures:?}"
        );
    }
}

/// A library of version 7 whose album has a picture from a folder that was taken out since: the
/// picture shows in the album again after the upgrade, where it lies.
#[test]
fn an_upgrade_finds_the_pictures_of_a_folder_taken_out() {
    let setup = setup("album-upgrade");
    let (inside_picture, shot) = (setup.library_folder.join("a.png"), setup.outside_folder.join("shot.png"));
    let album = setup.add("Trip", &[inside_picture.clone(), shot.clone()]);
    setup.conn
        .execute_batch(
            "DROP INDEX pictures_outside; DROP INDEX album_pictures_picture; DROP INDEX album_pictures_position;
             UPDATE pictures SET missing_since = 1 WHERE outside;
             DROP INDEX album_pictures_stands_in_for; ALTER TABLE album_pictures DROP COLUMN stands_in_for;
             ALTER TABLE pictures DROP COLUMN outside; ALTER TABLE pictures DROP COLUMN trashed;
             DROP INDEX albums_place; ALTER TABLE albums DROP COLUMN parent;
             ALTER TABLE albums ADD COLUMN folder TEXT; PRAGMA user_version = 7;",
        )
        .unwrap();
    let conn = open(&setup.temp_dir.path().join("db/library.db")).unwrap();
    scan_with(&conn, false, &Default::default()).unwrap();
    let shown =
        pictures_in(&conn, &View::Album(album), Sort { by: SortBy::Name, is_reversed: false }).unwrap();
    let actual: Vec<_> =
        shown.iter().map(|picture| (picture.path.clone(), picture.is_outside, picture.is_missing)).collect();
    assert_eq!(actual, [(inside_picture, false, false), (shot, true, false)]);
}

/// What the entry points to after the file was moved by another program, and a scan.
#[test]
fn an_entry_follows_its_file() {
    let shot = |setup: &Setup| setup.outside_folder.join("shot.png");
    type NewPath = fn(&Setup) -> PathBuf;
    let cases: [(&str, NewPath, bool); 5] = [
        ("renamed in its folder", |setup| setup.outside_folder.join("renamed.png"), true),
        ("into the library", |setup| setup.library_folder.join("shot.png"), false),
        ("into a folder of it, under another name", |setup| setup.library_folder.join("2024/x.png"), false),
        // (Within its own library folder.)
        ("inside, renamed", |setup| setup.library_folder.join("b.png"), false),
        ("copied there, seen, then removed", |setup| setup.library_folder.join("copy.png"), false),
    ];
    for (case, find_new_path, is_outside) in cases {
        let setup = setup("album-follow");
        let old_path =
            if case.starts_with("inside") { setup.library_folder.join("a.png") } else { shot(&setup) };
        let album = setup.add("Trip", &[old_path.clone(), setup.outside_folder.join("other.png")]);
        set_rating(&setup.conn, std::slice::from_ref(&old_path), 3).unwrap();
        let new_path = find_new_path(&setup);
        std::fs::create_dir_all(new_path.parent().unwrap()).unwrap();
        if case.starts_with("copied") {
            std::fs::copy(&old_path, &new_path).unwrap();
            setup.scan();
            std::fs::remove_file(&old_path).unwrap();
        } else {
            std::fs::rename(&old_path, &new_path).unwrap();
        }
        scan_with(&setup.conn, false, &[new_path.parent().unwrap().to_path_buf()].into()).unwrap();
        let shown = setup.shown(View::Album(album));
        let followed = shown
            .iter()
            .find(|picture| picture.path == new_path)
            .unwrap_or_else(|| panic!("{case}: {shown:?}"));
        assert_eq!(
            (followed.rating, followed.is_outside, followed.is_missing, shown.len()),
            (3, is_outside, false, 2),
            "{case}"
        );
    }
}

/// Gone, or its disk isn't there: it stays in the album, shown as missing, for as long as it takes.
#[test]
fn a_missing_picture_stays_in_its_album() {
    let setup = setup("album-missing");
    let (shot, inside_picture) = (setup.outside_folder.join("shot.png"), setup.library_folder.join("a.png"));
    let album = setup.add("Trip", &[shot.clone(), inside_picture.clone()]);
    let away = setup.temp_dir.path().join("away");
    std::fs::rename(&setup.outside_folder, &away).unwrap();
    std::fs::rename(&inside_picture, setup.temp_dir.path().join("a-elsewhere.png")).unwrap();
    setup.scan();
    setup.conn.execute("UPDATE pictures SET missing_since = 5 WHERE missing_since IS NOT NULL", []).unwrap();
    setup.scan();
    assert!(setup.shown(View::Album(album)).iter().all(|picture| picture.is_missing));
    assert_eq!((setup.paths(View::Album(album)).len(), all_albums(&setup.conn).unwrap()[0].count), (2, 2));
    assert_eq!(setup.paths(View::AllPictures).len(), 0, "only the album shows it");
    assert_eq!(missing_among(&setup.conn, &[shot.clone(), inside_picture.clone()]).unwrap().len(), 2);
    // Its marks can still be changed, and it can be taken out.
    assert_eq!(set_rating(&setup.conn, std::slice::from_ref(&shot), 2).unwrap(), 1);
    remove_from_album(&setup.conn, album, std::slice::from_ref(&inside_picture)).unwrap();
    // The disk is there again.
    std::fs::rename(&away, &setup.outside_folder).unwrap();
    setup.scan();
    let shown = setup.shown(View::Album(album));
    assert_eq!((shown.len(), shown[0].is_missing, shown[0].rating), (1, false, 2));
}

/// While a disk is away, a copy of its picture elsewhere doesn't take the picture's place.
#[test]
fn a_copy_doesnt_replace_one_that_is_only_away() {
    let setup = setup("album-away");
    let shot = setup.outside_folder.join("shot.png");
    let album = setup.add("Trip", std::slice::from_ref(&shot));
    std::fs::copy(&shot, setup.library_folder.join("copy.png")).unwrap();
    setup.scan();
    std::fs::rename(&setup.outside_folder, setup.temp_dir.path().join("away")).unwrap();
    setup.scan();
    assert_eq!(setup.paths(View::Album(album)), [shot]);
}

/// Put in the trash by Apertiph: out of its albums, and at its place in them when it comes back.
#[test]
fn a_trashed_picture_leaves_its_albums_until_it_is_back() {
    let setup = setup("album-trash");
    let files = [
        setup.outside_folder.join("shot.png"),
        setup.library_folder.join("a.png"),
        setup.outside_folder.join("other.png"),
    ];
    let album = setup.add("Trip", &files);
    setup.add("Second", &files[..1]);
    assert_eq!(count_albums_showing(&setup.conn, &files[..1]).unwrap(), 2);
    assert_eq!(count_albums_showing(&setup.conn, &files).unwrap(), 2);
    let memberships = album_memberships(&setup.conn, album, &files).unwrap();
    mark_trashed(&setup.conn, &files[..2]).unwrap();
    let contents: Vec<Vec<u8>> = files[..2].iter().map(|file| std::fs::read(file).unwrap()).collect();
    files[..2].iter().for_each(|file| std::fs::remove_file(file).unwrap());
    setup.scan();
    assert_eq!(setup.paths(View::Album(album)), files[2..]);
    assert!(!is_album_empty(&setup.conn, album).unwrap());
    for (file, bytes) in files.iter().zip(contents) {
        std::fs::write(file, bytes).unwrap();
    }
    mark_present(&setup.conn, &files[..2]).unwrap();
    setup.scan();
    assert_eq!(setup.paths(View::Album(album)).len(), 3);
    assert_eq!(album_memberships(&setup.conn, album, &files).unwrap(), memberships);
    // Taken away by another program after that, it is missing, like any other.
    std::fs::remove_file(&files[0]).unwrap();
    setup.scan();
    assert!(
        setup.shown(View::Album(album)).iter().any(|picture| picture.path == files[0] && picture.is_missing)
    );
}

/// Exported while it is in the trash: the albums of the library that imports it don't show it as missing. It is
/// there when its file is.
#[test]
fn a_trashed_picture_is_trashed_after_an_import_too() {
    let from = setup("export-trash");
    let files = [from.library_folder.join("a.png"), from.outside_folder.join("shot.png")];
    from.add("Trip", &files);
    mark_trashed(&from.conn, &files).unwrap();
    let contents: Vec<Vec<u8>> = files.iter().map(|file| std::fs::read(file).unwrap()).collect();
    files.iter().for_each(|file| std::fs::remove_file(file).unwrap());
    let export_path = from.outside_folder.join("marks.toml");
    transfer::export(&from.conn, &export_path).unwrap();

    let mut conn = TABLES.open_in_memory().unwrap();
    transfer::import(&mut conn, &export_path).unwrap();
    let AlbumMatch::Single { id, .. } = find_album_by_name(&conn, "Trip").unwrap() else {
        panic!("no album")
    };
    let shown_paths = |conn: &Connection| {
        let shown =
            pictures_in(conn, &View::Album(id), Sort { by: SortBy::Name, is_reversed: false }).unwrap();
        shown.into_iter().map(|picture| picture.path).collect::<Vec<_>>()
    };
    assert_eq!(shown_paths(&conn), Vec::<PathBuf>::new());
    files.iter().zip(contents).for_each(|(file, bytes)| std::fs::write(file, bytes).unwrap());
    mark_present(&conn, &files).unwrap();
    assert_eq!(shown_paths(&conn).len(), 2);
}

/// The kept copy of a trashed picture keeps its own marks in an import, and another picture that then takes the
/// trashed one's name gets none.
#[test]
fn a_trashed_pictures_marks_go_to_no_other_picture() {
    let from = setup("export-trashed-copy");
    let (kept_file, trashed_file) = (from.library_folder.join("a.png"), from.library_folder.join("z.png"));
    std::fs::copy(&kept_file, &trashed_file).unwrap();
    from.scan();
    set_rating(&from.conn, std::slice::from_ref(&kept_file), 5).unwrap();
    set_rating(&from.conn, std::slice::from_ref(&trashed_file), 1).unwrap();
    from.add("Trip", std::slice::from_ref(&trashed_file));
    mark_trashed(&from.conn, std::slice::from_ref(&trashed_file)).unwrap();
    std::fs::remove_file(&trashed_file).unwrap();
    let export_path = from.outside_folder.join("marks.toml");
    transfer::export(&from.conn, &export_path).unwrap();

    let mut conn = TABLES.open_in_memory().unwrap();
    add_root(&conn, &from.library_folder).unwrap();
    scan_with(&conn, true, &Default::default()).unwrap();
    // An import by an earlier Apertiph left it as missing: that is mended.
    transfer::import(&mut conn, &export_path).unwrap();
    conn.execute("UPDATE pictures SET trashed = 0", []).unwrap();
    transfer::import(&mut conn, &export_path).unwrap();
    let rating_of = |path: &Path| -> i64 {
        conn.query_row(
            "SELECT rating FROM pictures WHERE path = ?1 AND missing_since IS NULL",
            [path.to_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap()
    };
    assert_eq!(rating_of(&kept_file), 5);
    let AlbumMatch::Single { id, .. } = find_album_by_name(&conn, "Trip").unwrap() else {
        panic!("no album")
    };
    let sort = Sort { by: SortBy::Name, is_reversed: false };
    assert_eq!(pictures_in(&conn, &View::Album(id), sort).unwrap(), []);
    image::RgbImage::from_pixel(7, 5, image::Rgb([1, 2, 3])).save(&trashed_file).unwrap();
    scan_with(&conn, true, &Default::default()).unwrap();
    assert_eq!(rating_of(&trashed_file), 0);
}

/// Moved in Apertiph: always followed. Out of the library's folders it stays in its albums.
#[test]
fn a_move_in_apertiph_is_followed_anywhere() {
    let setup = setup("album-move");
    let (inside_picture, outside_path) =
        (setup.library_folder.join("a.png"), setup.outside_folder.join("a.png"));
    let album = setup.add("Trip", std::slice::from_ref(&inside_picture));
    std::fs::rename(&inside_picture, &outside_path).unwrap();
    record_move(&setup.conn, &inside_picture, &outside_path).unwrap();
    setup.scan();
    let shown = setup.shown(View::Album(album));
    assert!(shown.len() == 1 && shown[0].path == outside_path && shown[0].is_outside, "{shown:?}");
    std::fs::rename(&outside_path, &inside_picture).unwrap();
    record_move(&setup.conn, &outside_path, &inside_picture).unwrap();
    let shown = setup.shown(View::Album(album));
    assert!(shown.len() == 1 && shown[0].path == inside_picture && !shown[0].is_outside, "{shown:?}");
    // In no album: out of the library, its marks kept should it come back.
    delete_album(&setup.conn, album).unwrap();
    std::fs::rename(&inside_picture, &outside_path).unwrap();
    record_move(&setup.conn, &inside_picture, &outside_path).unwrap();
    assert!(!is_in_library(&setup.conn, &outside_path).unwrap() && setup.paths(View::AllPictures).is_empty());
}

/// A folder taken out of the library: its pictures in albums stay where they are, and in the albums.
#[test]
fn a_folder_taken_out_leaves_its_pictures_in_albums() {
    let setup = setup("album-root");
    save_picture(&setup.library_folder.join("b.png"), 8);
    let inside_picture = setup.library_folder.join("a.png");
    let album = setup.add("Trip", std::slice::from_ref(&inside_picture));
    setup.scan();
    remove_root(&setup.conn, &setup.library_folder).unwrap();
    setup.scan();
    let shown = setup.shown(View::Album(album));
    assert!(shown.len() == 1 && shown[0].is_outside && !shown[0].is_missing, "{shown:?}");
    assert_eq!(setup.paths(View::AllPictures), std::slice::from_ref(&inside_picture));
    // Added again: no longer outside, though the file is the same.
    add_root(&setup.conn, &setup.library_folder).unwrap();
    setup.scan();
    assert!(!setup.shown(View::Album(album))[0].is_outside);
    assert_eq!(setup.paths(View::Folder(setup.library_folder.clone())).len(), 2);
}

/// The user points out where a missing one is, also when that file is another; and takes that back.
#[test]
fn a_missing_picture_is_pointed_out() {
    let setup = setup("album-point");
    let (shot, other) = (setup.outside_folder.join("shot.png"), setup.outside_folder.join("other.png"));
    let albums =
        [setup.add("One", std::slice::from_ref(&shot)), setup.add("Two", std::slice::from_ref(&shot))];
    set_rating(&setup.conn, std::slice::from_ref(&shot), 4).unwrap();
    // The same file, where Apertiph doesn't look.
    let elsewhere = setup.temp_dir.path().canonicalize().unwrap().join("elsewhere/s.png");
    std::fs::create_dir(elsewhere.parent().unwrap()).unwrap();
    std::fs::rename(&shot, &elsewhere).unwrap();
    setup.scan();
    assert!(setup.shown(View::Album(albums[0]))[0].is_missing);
    assert!(relink_missing_picture(&setup.conn, &shot, &elsewhere).unwrap().is_some());
    for album in albums {
        let shown = setup.shown(View::Album(album));
        assert!(shown.len() == 1 && shown[0].path == elsewhere && shown[0].rating == 4, "{shown:?}");
    }
    // Another file, with a tag and an album of its own.
    std::fs::remove_file(&elsewhere).unwrap();
    setup.add("One", std::slice::from_ref(&other));
    add_tag(&setup.conn, std::slice::from_ref(&other), "Boat").unwrap();
    set_rating(&setup.conn, std::slice::from_ref(&other), 2).unwrap();
    setup.scan();
    let pictures_in_albums = |conn: &Connection| {
        albums.map(|album| pictures_in(conn, &View::Album(album), Sort::default()).unwrap())
    };
    let (pictures_before, marks_before) =
        (pictures_in_albums(&setup.conn), marks_of(&setup.conn, &other).unwrap());
    let replacement = relink_missing_picture(&setup.conn, &elsewhere, &other).unwrap().unwrap();
    for album in albums {
        assert_eq!(setup.paths(View::Album(album)), std::slice::from_ref(&other));
    }
    let own_marks = marks_of(&setup.conn, &other).unwrap().unwrap();
    assert_eq!((own_marks.rating, own_marks.tags), (2, vec!["Boat".to_string()]), "it keeps its own marks");
    undo_replacement(&setup.conn, &replacement).unwrap();
    assert_eq!(
        (pictures_in_albums(&setup.conn), marks_of(&setup.conn, &other).unwrap()),
        (pictures_before, marks_before)
    );
    // What the user did after pointing stays: with a picture that had marks of its own, and with one
    // that got them all by it.
    let unmarked = setup.library_folder.join("a.png");
    assert_eq!(marks_of(&setup.conn, &unmarked).unwrap().unwrap().rating, 0);
    set_favourite(&setup.conn, std::slice::from_ref(&elsewhere), true).unwrap();
    add_tag(&setup.conn, std::slice::from_ref(&elsewhere), "Gone").unwrap();
    for (target, expected_tags) in [(other, vec!["Boat", "New"]), (unmarked, vec!["New"])] {
        let targets = std::slice::from_ref(&target);
        let (old_marks, old_pictures) =
            (marks_of(&setup.conn, &target).unwrap().unwrap(), pictures_in_albums(&setup.conn));
        let replacement = relink_missing_picture(&setup.conn, &elsewhere, &target).unwrap().unwrap();
        set_rating(&setup.conn, targets, 5).unwrap();
        add_tag(&setup.conn, targets, "New").unwrap();
        let later_album = setup.add("Later", targets);
        undo_replacement(&setup.conn, &replacement).unwrap();
        let marks_now = marks_of(&setup.conn, &target).unwrap().unwrap();
        assert_eq!(
            (marks_now.rating, marks_now.tags, marks_now.is_favourite),
            (5, expected_tags.into_iter().map(String::from).collect(), false)
        );
        assert!(
            marks_now.albums.contains(&"Later".to_string())
                && marks_now.albums.len() == old_marks.albums.len() + 1
        );
        assert!(setup.paths(View::Album(later_album)).contains(&target));
        let paths_of = |by_album: &[Vec<Picture>; 2]| {
            by_album
                .clone()
                .map(|pictures| pictures.into_iter().map(|picture| picture.path).collect::<Vec<_>>())
        };
        assert_eq!(paths_of(&pictures_in_albums(&setup.conn)), paths_of(&old_pictures));
    }
    // A file that doesn't exist can't be pointed out.
    assert_eq!(
        relink_missing_picture(&setup.conn, &elsewhere, &setup.outside_folder.join("nothing.png")).unwrap(),
        None
    );
}

/// What can't go in is refused before anything is written: nothing is half done.
#[test]
fn what_cant_go_in_is_refused_whole() {
    let setup = setup("album-refuse");
    let valid_file = setup.outside_folder.join("shot.png");
    let not_text = setup.outside_folder.join(OsStr::from_bytes(b"odd\xff.png"));
    std::fs::copy(&valid_file, &not_text).unwrap();
    std::fs::write(setup.outside_folder.join("notes.png"), "x").unwrap();
    std::fs::write(setup.outside_folder.join("notes.txt"), "x").unwrap();
    std::os::unix::fs::symlink(setup.outside_folder.join("nowhere"), setup.outside_folder.join("dead.png"))
        .unwrap();
    std::os::unix::fs::symlink("/dev/zero", setup.outside_folder.join("zero.png")).unwrap();
    let pipe = setup.outside_folder.join("pipe.png");
    let status = std::process::Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(status.success());
    let temporary = setup.temp_dir.path().canonicalize().unwrap().join("tmp/t.png");
    save_picture(&temporary, 6);
    std::os::unix::fs::symlink(&temporary, setup.outside_folder.join("to-tmp.png")).unwrap();
    let refused: Vec<(&str, PathBuf)> = vec![
        ("a folder", setup.outside_folder.clone()),
        ("a device", "/dev/null".into()),
        ("a link to a device", setup.outside_folder.join("zero.png")),
        ("a pipe", pipe),
        ("a link that leads nowhere", setup.outside_folder.join("dead.png")),
        ("gone", setup.outside_folder.join("gone.png")),
        ("no picture", setup.outside_folder.join("notes.txt")),
        ("a name that isn't text", not_text),
        ("a relative path", "shot.png".into()),
    ];
    for (case, path) in refused {
        let result = setup.try_add("New", &[valid_file.clone(), path]);
        assert!(result.is_err(), "{case}: {result:?}");
    }
    for path in [temporary.clone(), setup.outside_folder.join("to-tmp.png")] {
        assert_eq!(
            setup.try_add("New", &[valid_file.clone(), path]).unwrap(),
            AddToAlbumResult::Temporary(vec![temporary.clone()])
        );
    }
    assert!(matches!(setup.try_add("  ", std::slice::from_ref(&valid_file)), Err(Error::NoName)));
    assert!(matches!(setup.try_add("New", &[]), Err(Error::NoPictures)));
    assert!(matches!(setup.try_add("New", &vec![valid_file.clone(); 100_001]), Err(Error::TooMany)));
    assert!(all_albums(&setup.conn).unwrap().is_empty() && !is_in_library(&setup.conn, &valid_file).unwrap());
    // A library folder there is one that the user chose.
    add_root(&setup.conn, temporary.parent().unwrap()).unwrap();
    setup.add("New", std::slice::from_ref(&temporary));
}

#[test]
fn where_files_dont_last() {
    let folders = ["/tmp", "/run/user/1", "/home/u/.cache"].map(PathBuf::from);
    for (path, expected) in [
        ("/tmp/a.png", true),
        ("/run/user/1/x/a.png", true),
        ("/home/u/.cache/viewer/a.png", true),
        ("/home/u/.var/app/org.example.Chat/cache/a.png", true),
        ("/home/u/.var/app/org.example.Chat/data/a.png", false),
        ("/home/u/tmp/a.png", false),
        ("/tmpfiles/a.png", false),
    ] {
        assert_eq!(is_in_temporary_folder(&folders, Path::new(path)), expected, "{path}");
    }
}

/// The library folder went to another disk, and a link to it is in its place: however the file is
/// named, it is the library's picture, not one outside.
#[test]
fn a_library_folder_reached_through_a_link() {
    let setup = setup("album-link");
    let other_disk = setup.temp_dir.path().canonicalize().unwrap().join("big");
    std::fs::rename(&setup.library_folder, &other_disk).unwrap();
    std::os::unix::fs::symlink(&other_disk, &setup.library_folder).unwrap();
    setup.scan();
    let album = setup.add("Trip", &[other_disk.join("a.png")]);
    setup.add("Trip", &[setup.library_folder.join("a.png")]);
    let shown = setup.shown(View::Album(album));
    assert!(
        shown.len() == 1 && shown[0].path == setup.library_folder.join("a.png") && !shown[0].is_outside,
        "{shown:?}"
    );
}

/// Two scanned pages: one size, the same edges, different in the middle. The library knows them apart.
#[test]
fn pictures_that_only_look_alike_are_two() {
    let setup = setup("album-alike");
    let save_page = |path: &Path, ink: u8| {
        let mut image = image::RgbImage::from_pixel(400, 400, image::Rgb([255; 3]));
        image.put_pixel(200, 200, image::Rgb([ink; 3]));
        image.save(path).unwrap();
    };
    save_page(&setup.library_folder.join("page.bmp"), 1);
    save_page(&setup.outside_folder.join("page.bmp"), 2);
    setup.scan();
    let fingerprint = fingerprint_now(&setup.outside_folder.join("page.bmp"));
    assert_eq!(fingerprint, fingerprint_now(&setup.library_folder.join("page.bmp")));
    assert!(!has_same_picture(&setup.conn, &setup.outside_folder.join("page.bmp"), &fingerprint).unwrap());
    assert!(has_same_picture(&setup.conn, &setup.library_folder.join("page.bmp"), &fingerprint).unwrap());
    let album =
        setup.add("Pages", &[setup.library_folder.join("page.bmp"), setup.outside_folder.join("page.bmp")]);
    assert_eq!(setup.paths(View::Album(album)).len(), 2);
}

/// Ten times as many take about ten times as long, not a hundred.
#[test]
fn many_pictures_take_their_time_only_once() {
    let setup = setup("album-many");
    let query_plan = |sql: &str| -> String {
        let mut statement = setup.conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let rows = statement.query_map([], |row| row.get::<_, String>(3)).unwrap();
        rows.map(|row| row.unwrap() + "\n").collect()
    };
    let shown_plan = query_plan(&format!("SELECT 1 FROM pictures p WHERE {}", is_shown_sql("p")));
    assert!(!shown_plan.contains("SCAN album_pictures"), "{shown_plan}");
    assert!(shown_plan.contains("SEARCH album_pictures"), "{shown_plan}");
    let append_plan = query_plan(&APPEND_TO_ALBUM_SQL.replace("?1", "1").replace("?2", "1"));
    assert!(append_plan.contains("album_pictures_position"), "{append_plan}");
}

/// To another library, and one that has other folders: pictures outside are where they were, or missing
/// in their albums; nothing is left out without a word.
#[test]
fn an_export_brings_outside_pictures_along() {
    let setup = setup("album-export");
    let (inside_picture, shot, other) = (
        setup.library_folder.join("a.png"),
        setup.outside_folder.join("shot.png"),
        setup.outside_folder.join("other.png"),
    );
    let album = setup.add("Trip", &[shot.clone(), inside_picture.clone(), other.clone()]);
    set_rating(&setup.conn, std::slice::from_ref(&shot), 5).unwrap();
    remove_from_album(&setup.conn, album, std::slice::from_ref(&other)).unwrap();
    add_tag(&setup.conn, std::slice::from_ref(&other), "Boat").unwrap();
    setup.add("Gone", &[setup.outside_folder.join("other.png")]);
    let file = setup.temp_dir.path().join("marks.toml");
    let exported = transfer::export(&setup.conn, &file).unwrap();
    assert_eq!((exported.pictures, exported.albums), (3, 2));
    std::fs::rename(&other, setup.temp_dir.path().join("later.png")).unwrap();

    // A new library, without any folder.
    let mut new_conn = open(&setup.temp_dir.path().join("new/library.db")).unwrap();
    let imported = transfer::import(&mut new_conn, &file).unwrap();
    assert_eq!((imported.found, imported.missing, imported.albums_made), (2, 1, 2));
    let shown_in = |conn: &Connection, name: &str| -> Vec<(PathBuf, bool, bool, u8)> {
        let album = album_named(conn, name).unwrap().unwrap().id;
        let pictures =
            pictures_in(conn, &View::Album(album), Sort { by: SortBy::Name, is_reversed: false }).unwrap();
        pictures
            .into_iter()
            .map(|picture| (picture.path, picture.is_outside, picture.is_missing, picture.rating))
            .collect()
    };
    assert_eq!(
        shown_in(&new_conn, "Trip"),
        [(inside_picture.clone(), true, false, 0), (shot.clone(), true, false, 5)]
    );
    assert_eq!(shown_in(&new_conn, "Gone"), [(other.clone(), true, true, 0)]);
    assert_eq!(marks_of(&new_conn, &other).unwrap().unwrap().tags, ["Boat"]);
    // Again: nothing more. Then its file turns up, in a folder that is added.
    transfer::import(&mut new_conn, &file).unwrap();
    assert_eq!(shown_in(&new_conn, "Trip").len(), 2);
    let found_folder = setup.outside_folder.join("found");
    std::fs::create_dir(&found_folder).unwrap();
    std::fs::rename(setup.temp_dir.path().join("later.png"), found_folder.join("x.png")).unwrap();
    add_root(&new_conn, &found_folder).unwrap();
    scan(&mut new_conn, true).unwrap();
    assert_eq!(shown_in(&new_conn, "Gone"), [(found_folder.join("x.png"), false, false, 0)]);

    // From when it was called Snaps: its albums' folder means nothing now. And paths that aren't places.
    let old_export = format!(
        "snaps_export = 1\n[[picture]]\npath = '{0}'\nrating = 9\n[[picture]]\npath = 'a/b.png'\noutside = true\n\
         [[album]]\nname = 'Old'\nfolder = '/x'\npictures = ['{0}', 'a/b.png', '/dev/null']\n\
         [[picture]]\npath = '/dev/null'\n",
        shot.display()
    );
    std::fs::write(&file, old_export).unwrap();
    let mut other_conn = open(&setup.temp_dir.path().join("other/library.db")).unwrap();
    transfer::import(&mut other_conn, &file).unwrap();
    let pictures = shown_in(&other_conn, "Old");
    assert_eq!(pictures, [("/dev/null".into(), true, true, 0), (shot, true, false, 5)]);
}

/// Quick edits go along, also of a picture that has nothing else; those that a picture has already stay.
#[test]
fn an_export_brings_quick_edits_along() {
    let setup = setup("edits-export");
    let inside_picture = setup.library_folder.join("a.png");
    let edits_with =
        |svg: &str| SavedEdits { svg: svg.into(), fingerprint: whole_file_fingerprint(&inside_picture) };
    let first_edits = edits_with("<svg>\n<text>\"it's\" \\ ''' å &amp;</text>\n</svg>\n");
    set_edits(&setup.conn, &inside_picture, Some(&first_edits)).unwrap();
    let file = setup.temp_dir.path().join("marks.toml");
    assert_eq!(transfer::export(&setup.conn, &file).unwrap().pictures, 1);

    let mut new_conn = open(&setup.temp_dir.path().join("new/library.db")).unwrap();
    add_root(&new_conn, &setup.library_folder).unwrap();
    scan(&mut new_conn, true).unwrap();
    for _ in 0..2 {
        assert_eq!(transfer::import(&mut new_conn, &file).unwrap().kept_edits, 0);
        assert_eq!(edits_of(&new_conn, &inside_picture).unwrap().as_ref(), Some(&first_edits));
    }
    let own_edits = edits_with("<svg/>");
    set_edits(&new_conn, &inside_picture, Some(&own_edits)).unwrap();
    let imported = transfer::import(&mut new_conn, &file).unwrap();
    assert_eq!((imported.found, imported.kept_edits), (1, 1));
    assert_eq!(edits_of(&new_conn, &inside_picture).unwrap(), Some(own_edits));
}

/// A disk with many pictures of a large album is unplugged. The window asks for all of this at each change, on
/// its own thread, so it must be fast: it takes milliseconds. (It once took a quarter of a minute.)
#[test]
fn many_missing_pictures_cost_little_time() {
    let setup = setup("album-many-missing");
    let album = create_album(&setup.conn, "Large").unwrap().unwrap();
    setup
        .conn
        .execute_batch(&format!(
            "WITH RECURSIVE n(i) AS (SELECT 1000 UNION ALL SELECT i + 1 FROM n WHERE i < 50999)
             INSERT INTO pictures (id, path, folder, size, mtime, fingerprint, added, missing_since, outside)
             SELECT i, '/disk/' || i || '.jpg', '/disk', i, i, 'f' || i, i, IIF(i < 6000, 1, NULL), 0 FROM n;
             INSERT INTO album_pictures (album, picture, position)
             SELECT {album}, id, id FROM pictures WHERE id BETWEEN 1000 AND 20999;"
        ))
        .unwrap();
    let start = std::time::Instant::now();
    assert_eq!(all_albums(&setup.conn).unwrap()[0].count, 20_000);
    let shown = pictures_in(&setup.conn, &View::Album(album), Sort::default()).unwrap();
    assert_eq!(shown.iter().filter(|picture| picture.is_missing).count(), 5000);
    marks_of(&setup.conn, Path::new("/disk/1000.jpg")).unwrap().unwrap();
    super::outside::let_copies_stand_in(&setup.conn).unwrap();
    // (Without optimisation, and with other tests at the same time.)
    assert!(start.elapsed().as_millis() < 1500, "{:?}", start.elapsed());
}

/// While an Apertiph starts, which forgets the pictures outside that nothing is known of: one that is just
/// put in an album isn't among them, and the answer is that it went in.
#[test]
fn a_starting_apertiph_forgets_none_that_is_being_added() {
    let setup = setup("album-starting");
    let is_done = std::sync::atomic::AtomicBool::new(false);
    let ordering = std::sync::atomic::Ordering::Relaxed;
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let other_conn = open(&setup.temp_dir.path().join("db/library.db")).unwrap();
            // (At every chance there is, without a pause while the other one writes.)
            other_conn.busy_timeout(std::time::Duration::ZERO).unwrap();
            while !is_done.load(ordering) {
                let _ = forget_unmarked_outside(&other_conn);
            }
        });
        let adding_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for i in 0..150 {
                let shot = setup.outside_folder.join(format!("{i}.png"));
                image::RgbImage::from_pixel(9, 9, image::Rgb([i, 7, 7])).save(&shot).unwrap();
                let plan = AddToAlbumPlan { album: "Trip".into(), files: vec![shot.clone()] };
                match add_pictures(&setup.conn, &plan, &[]).unwrap() {
                    AddToAlbumResult::Added { added_pictures, .. } => {
                        assert_eq!(added_pictures, [shot], "{i}")
                    }
                    outcome => panic!("{outcome:?}"),
                }
                if i % 2 == 0 {
                    // Taken out again, it is one that may be forgotten; and put in once more.
                    let shots = plan.files.clone();
                    let album = album_named(&setup.conn, "Trip").unwrap().unwrap().id;
                    remove_from_album(&setup.conn, album, &shots).unwrap();
                    assert!(
                        matches!(
                            add_pictures(&setup.conn, &plan, &[]).unwrap(),
                            AddToAlbumResult::Added { added_count: 1, .. }
                        ),
                        "{i}"
                    );
                }
            }
        }));
        is_done.store(true, ordering);
        adding_result.unwrap();
    });
    assert_eq!(all_albums(&setup.conn).unwrap()[0].count, 150);
}

/// Gone for one scan while the library has a copy: that stands in for it in the album, and leaves again
/// when it is back. Each has the marks it had.
#[test]
fn a_copy_gives_the_place_back() {
    for is_in_library in [false, true] {
        for (own_rating, copy_rating) in [(4, 0), (4, 2), (0, 0)] {
            let setup = setup("album-stand-in");
            let original = if is_in_library {
                setup.library_folder.join("a.png")
            } else {
                setup.outside_folder.join("shot.png")
            };
            let copy = setup.library_folder.join("2024/copy.png");
            let album = setup.add("Trip", &[original.clone(), setup.outside_folder.join("other.png")]);
            set_rating(&setup.conn, std::slice::from_ref(&original), own_rating).unwrap();
            std::fs::create_dir(copy.parent().unwrap()).unwrap();
            std::fs::copy(&original, &copy).unwrap();
            setup.scan();
            if copy_rating > 0 {
                set_rating(&setup.conn, std::slice::from_ref(&copy), copy_rating).unwrap();
            }
            let shown_before = setup.shown(View::Album(album));
            let away = setup.temp_dir.path().join("away.png");
            for round in 0..2 {
                std::fs::rename(&original, &away).unwrap();
                setup.scan();
                // (For long, and Apertiph was started again.)
                setup
                    .conn
                    .execute("UPDATE pictures SET missing_since = 5 WHERE missing_since IS NOT NULL", [])
                    .unwrap();
                forget_unmarked_outside(&setup.conn).unwrap();
                setup.scan();
                let mut paths = setup.paths(View::Album(album));
                paths.sort();
                assert_eq!(paths, [copy.clone(), setup.outside_folder.join("other.png")], "{round}");
                assert_eq!(all_albums(&setup.conn).unwrap()[0].count, 2);
                std::fs::rename(&away, &original).unwrap();
                assert!(setup.scan().has_changes());
                assert_eq!(setup.shown(View::Album(album)), shown_before, "{round}");
            }
            let rating_of = |path: &PathBuf| marks_of(&setup.conn, path).unwrap().unwrap().rating;
            assert_eq!(
                (rating_of(&original), rating_of(&copy)),
                (own_rating, if copy_rating > 0 { copy_rating } else { own_rating })
            );
            // Taken out by the user while it stands in: the album stays without.
            std::fs::rename(&original, &away).unwrap();
            setup.scan();
            remove_from_album(&setup.conn, album, std::slice::from_ref(&copy)).unwrap();
            std::fs::rename(&away, &original).unwrap();
            setup.scan();
            assert_eq!(setup.paths(View::Album(album)), [setup.outside_folder.join("other.png")]);
        }
    }
}

/// The user does something with the copy while it stands in: taken out and put back by Undo, it still
/// gives the place back; put into the album by the user, it stays beside the other.
#[test]
fn a_copy_that_stands_in_can_be_taken_out_or_kept() {
    let setup = setup("album-stand-in-user");
    let (original, copy) = (setup.outside_folder.join("shot.png"), setup.library_folder.join("copy.png"));
    let copies = std::slice::from_ref(&copy);
    let album = setup.add("Trip", &[original.clone(), setup.outside_folder.join("other.png")]);
    std::fs::copy(&original, &copy).unwrap();
    setup.scan();
    let (shown_before, away) = (setup.shown(View::Album(album)), setup.temp_dir.path().join("away.png"));
    let set_away = |is_away: bool| {
        let (from, to) = if is_away { (&original, &away) } else { (&away, &original) };
        std::fs::rename(from, to).unwrap();
        setup.scan();
    };
    // Undone while the original is away, and after it is back.
    for is_back_first in [false, true] {
        set_away(true);
        assert!(setup.paths(View::Album(album)).contains(&copy));
        let memberships = album_memberships(&setup.conn, album, copies).unwrap();
        remove_from_album(&setup.conn, album, copies).unwrap();
        if is_back_first {
            set_away(false);
        }
        put_back_in_albums(&setup.conn, album, &memberships).unwrap();
        if is_back_first {
            setup.scan();
        } else {
            set_away(false);
        }
        assert_eq!(setup.shown(View::Album(album)), shown_before, "back first: {is_back_first}");
    }
    set_away(true);
    assert_eq!(setup.add("Trip", copies), album);
    let shown = setup.paths(View::Album(album));
    assert!(shown.len() == 2 && shown.contains(&copy), "{shown:?}");
    assert_eq!(all_albums(&setup.conn).unwrap()[0].count, 2);
    for _ in 0..2 {
        set_away(false);
        let shown = setup.paths(View::Album(album));
        assert!(shown.len() == 3 && shown.contains(&copy) && shown.contains(&original), "{shown:?}");
        set_away(true);
    }
}

/// Another file has its name now, and it comes back beside that under a new one: a scan finds it. Where
/// none looks, the user does.
#[test]
fn a_picture_whose_name_was_taken_is_found() {
    for by_hand in [false, true] {
        let setup = setup("album-name-taken");
        let (shot, away) = (setup.outside_folder.join("shot.png"), setup.temp_dir.path().join("away.png"));
        let album = setup.add("Trip", std::slice::from_ref(&shot));
        set_rating(&setup.conn, std::slice::from_ref(&shot), 5).unwrap();
        std::fs::rename(&shot, &away).unwrap();
        setup.scan();
        setup
            .conn
            .execute("UPDATE pictures SET missing_since = 5 WHERE missing_since IS NOT NULL", [])
            .unwrap();
        save_picture(&shot, 77);
        setup.scan();
        let missing_pictures = setup.shown(View::Album(album));
        assert!(missing_pictures.len() == 1 && missing_pictures[0].is_missing, "{missing_pictures:?}");
        assert_eq!(last_known_path(&missing_pictures[0].path), shot);
        let new_path = if by_hand {
            setup.temp_dir.path().canonicalize().unwrap().join("x/b.png")
        } else {
            setup.outside_folder.join("b.png")
        };
        std::fs::create_dir_all(new_path.parent().unwrap()).unwrap();
        std::fs::rename(&away, &new_path).unwrap();
        setup.scan();
        if by_hand {
            assert!(
                relink_missing_picture(&setup.conn, &missing_pictures[0].path, &new_path).unwrap().is_some()
            );
        }
        let shown = setup.shown(View::Album(album));
        let actual: Vec<_> =
            shown.iter().map(|picture| (picture.path.clone(), picture.rating, picture.is_missing)).collect();
        assert_eq!(actual, [(new_path, 5, false)]);
    }
}

/// The folder mounted in a second place: a file reached that way is the picture there is.
#[test]
fn a_file_reached_through_another_mount_is_one_picture() {
    const CHILD_FOLDER_VAR: &str = "APERTIPH_TEST_MOUNTS";
    if let Some(top_folder) = std::env::var_os(CHILD_FOLDER_VAR).map(PathBuf::from) {
        let conn = open(&top_folder.join("db/library.db")).unwrap();
        add_root(&conn, &top_folder.join("lib")).unwrap();
        let add = |files: &[PathBuf]| match add_pictures(
            &conn,
            &AddToAlbumPlan { album: "Trip".into(), files: files.into() },
            &[],
        ) {
            Ok(AddToAlbumResult::Added { added_pictures, .. }) => added_pictures,
            outcome => panic!("{outcome:?}"),
        };
        let (shot, inside_picture) = (top_folder.join("out/shot.png"), top_folder.join("lib/a.png"));
        assert_eq!(add(&[shot.clone(), inside_picture.clone()]), [shot, inside_picture]);
        assert_eq!(
            add(&[top_folder.join("again/shot.png"), top_folder.join("again-lib/a.png")]),
            [""; 0].map(PathBuf::from)
        );
        // (Two names in one file system are two pictures.)
        let linked = top_folder.join("out/linked.png");
        std::fs::hard_link(top_folder.join("out/shot.png"), &linked).unwrap();
        assert_eq!(add(std::slice::from_ref(&linked)), [linked]);
        return;
    }
    let temp_dir = TempDir::new("album-mounts");
    let top_folder = temp_dir.path().canonicalize().unwrap();
    save_picture(&top_folder.join("lib/a.png"), 1);
    save_picture(&top_folder.join("out/shot.png"), 2);
    for folder in ["again", "again-lib"] {
        std::fs::create_dir(top_folder.join(folder)).unwrap();
    }
    let command_in_own_mounts = |script: &str| {
        let mut command = std::process::Command::new("unshare");
        command.args(["--user", "--map-root-user", "--mount", "sh", "-ec", script, "sh"]).arg(&top_folder);
        command
    };
    if !command_in_own_mounts("mount --bind \"$1/out\" \"$1/again\"")
        .output()
        .is_ok_and(|output| output.status.success())
    {
        eprintln!("nothing can be mounted here: skipped");
        return;
    }
    let test_name = "library::album_tests::a_file_reached_through_another_mount_is_one_picture";
    let output = command_in_own_mounts(
        "mount --bind \"$1/out\" \"$1/again\"; mount --bind \"$1/lib\" \"$1/again-lib\"; exec \"$2\" --exact \"$3\"",
    )
    .arg(std::env::current_exe().unwrap())
    .arg(test_name)
    .env(CHILD_FOLDER_VAR, &top_folder)
    .output()
    .unwrap();
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && printed.contains("1 passed"),
        "{printed}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The full names of all albums, in the order of the sidebar.
fn full_names(conn: &Connection) -> Vec<String> {
    flat_album_list(&album_tree(conn).unwrap(), None).iter().map(ListedAlbum::full_name).collect()
}

/// Makes the albums with these full names (`Comics/Hero`), and those that contain them. Returns their ids.
fn albums_at<const N: usize>(conn: &Connection, full_names: [&str; N]) -> [i64; N] {
    full_names
        .map(|full_name| {
            full_name.split('/').fold(None, |parent, name| {
                album_in_parent(conn, name, parent)
                    .unwrap()
                    .or_else(|| create_album_in(conn, name, parent).unwrap())
            })
        })
        .map(Option::unwrap)
}

fn count_shown(conn: &Connection, album_id: i64) -> usize {
    album_tree(conn).unwrap().iter().find_map(|album| album.find(album_id)).unwrap().count
}

#[test]
fn an_album_has_what_is_in_its_sub_albums() {
    let setup = setup("sub-albums");
    let (inside_picture, shot, other) = (
        setup.library_folder.join("a.png"),
        setup.outside_folder.join("shot.png"),
        setup.outside_folder.join("other.png"),
    );
    let contents_before = [&inside_picture, &shot, &other].map(|path| std::fs::read(path).unwrap());
    let [comics, hero, old] = albums_at(&setup.conn, ["Comics", "Comics/Hero", "Comics/Hero/Old"]);
    let [elsewhere] = albums_at(&setup.conn, ["Elsewhere"]);
    setup.add("Hero", &[inside_picture.clone(), shot.clone()]);
    setup.add("Comics/Hero/Old", &[shot.clone(), other.clone()]);
    setup.add("Elsewhere", std::slice::from_ref(&other));
    let shown_in = |album| {
        let paths = setup.paths(View::Album(album));
        assert_eq!(count_shown(&setup.conn, album), paths.len());
        paths
    };
    // One that is in two of them shows once.
    let all_paths = [inside_picture.clone(), other.clone(), shot.clone()];
    assert_eq!((shown_in(comics), shown_in(hero)), (all_paths.to_vec(), all_paths.to_vec()));
    assert_eq!(shown_in(old), [other.clone(), shot.clone()]);
    let album_ids: Vec<_> = albums_of(&setup.conn, &shot).unwrap().iter().map(|album| album.id).collect();
    assert_eq!(album_ids, [hero, old], "not those around them");
    assert_eq!(
        marks_of(&setup.conn, &shot).unwrap().unwrap().albums,
        ["Comics › Hero", "Comics › Hero › Old"]
    );

    // Taken out of the outermost album: also out of its sub-albums, but not out of other albums. Then put
    // back where they were.
    let both_paths = [shot.clone(), other.clone()];
    let memberships = album_memberships(&setup.conn, comics, &both_paths).unwrap();
    assert_eq!(memberships.iter().map(|membership| membership.album).collect::<Vec<_>>(), [hero, old, old]);
    remove_from_album(&setup.conn, comics, &both_paths).unwrap();
    assert_eq!(
        (shown_in(comics), shown_in(old), shown_in(elsewhere)),
        (vec![inside_picture], vec![], vec![other.clone()])
    );
    put_back_in_albums(&setup.conn, comics, &memberships).unwrap();
    assert_eq!((shown_in(comics), shown_in(old).len()), (all_paths.to_vec(), 2));
    assert_eq!(album_memberships(&setup.conn, comics, &both_paths).unwrap(), memberships);
    // Put into it as well, and that taken back: the one further down keeps it.
    setup.add("Comics", &both_paths[..1]);
    undo_add_to_album(&setup.conn, comics, &both_paths[..1]).unwrap();
    assert_eq!(shown_in(comics), all_paths);

    // One moved away takes its own along.
    assert_eq!(move_album(&setup.conn, old, None).unwrap(), MoveAlbumResult::Moved);
    assert_eq!(
        (shown_in(comics), shown_in(old)),
        (all_paths[..1].iter().chain(&all_paths[2..]).cloned().collect(), sorted_paths(&both_paths))
    );
    assert_eq!(move_album(&setup.conn, old, Some(hero)).unwrap(), MoveAlbumResult::Moved);
    // Deleted: those in it go too, and all pictures stay in the one around it, in order.
    albums_at(&setup.conn, ["Comics/Hero/Old/Older", "Comics/Robots"]);
    delete_album(&setup.conn, hero).unwrap();
    assert_eq!(full_names(&setup.conn), ["Comics", "Comics › Robots", "Elsewhere"]);
    assert_eq!(shown_in(comics), all_paths);
    let mut memberships = album_memberships(&setup.conn, comics, &all_paths).unwrap();
    memberships.sort_by_key(|membership| membership.position);
    assert_eq!(
        memberships.iter().map(|membership| &membership.path).collect::<Vec<_>>(),
        [&all_paths[0], &shot, &other]
    );
    // The outermost: all in it go, and no picture is lost to the library or to another album.
    delete_album(&setup.conn, comics).unwrap();
    assert_eq!(full_names(&setup.conn), ["Elsewhere"]);
    assert_eq!(shown_in(elsewhere), std::slice::from_ref(&other));
    assert_eq!([&all_paths[0], &shot, &other].map(|path| std::fs::read(path).unwrap()), contents_before);
}

fn sorted_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut paths = paths.to_vec();
    paths.sort();
    paths
}

#[test]
fn a_name_is_one_albums_only_in_the_same_place() {
    let setup = setup("sub-album-names");
    let new_albums = ["Comics/Hero/Covers", "Comics/Robots/Covers", "Covers", "Comics/Comics"];
    let [hero_covers, robots_covers, top_covers, inner] = albums_at(&setup.conn, new_albums);
    let [comics, hero_album] = albums_at(&setup.conn, ["Comics", "Comics/Hero"]);
    assert_eq!(all_albums(&setup.conn).unwrap().len(), 7);
    // Two albums in the same place can't have the same name, whatever the case. The parent must exist, and
    // the name can't be empty.
    for (name, parent) in [("covers", Some(hero_album)), ("COVERS", None), ("New", Some(77)), (" ", None)] {
        assert_eq!(create_album_in(&setup.conn, name, parent).unwrap(), None, "{name}");
    }
    assert!(
        !rename_album(&setup.conn, hero_album, "robots").unwrap()
            && !rename_album(&setup.conn, comics, "Covers").unwrap()
    );
    assert!(rename_album(&setup.conn, hero_album, "HERO").unwrap(), "its own, written in another way");
    assert!(rename_album(&setup.conn, hero_album, "Hero").unwrap());

    // By name: the outermost, else the only one; else the user has to say which.
    let matches_for = |text: &str| match find_album_by_name(&setup.conn, text).unwrap() {
        AlbumMatch::Single { id: album_id, .. } => vec![album_id.to_string()],
        AlbumMatch::Several(full_names) => full_names,
        AlbumMatch::None => vec![],
    };
    assert_eq!(
        (matches_for("covers"), matches_for(" Comics ")),
        (vec![top_covers.to_string()], vec![comics.to_string()])
    );
    assert_eq!(matches_for("comics/robots/COVERS"), [robots_covers.to_string()]);
    assert_eq!((matches_for("Hero"), matches_for("Robots/Covers")), (vec![hero_album.to_string()], vec![]));
    delete_album(&setup.conn, top_covers).unwrap();
    assert_eq!(matches_for("Covers"), ["Comics › Hero › Covers", "Comics › Robots › Covers"]);
    let inside_pictures = [setup.library_folder.join("a.png")];
    let message = setup.try_add("Covers", &inside_pictures).unwrap_err().to_string();
    assert!(message.contains("Comics › Hero › Covers, Comics › Robots › Covers"), "{message}");
    assert_eq!(setup.add("Comics/Hero/Covers", &inside_pictures), hero_covers);
    // Made in the album that the path names, if that exists; otherwise the slash is a part of the name.
    setup.add("comics/hero/Drafts", &inside_pictures);
    setup.add("AC/DC", &inside_pictures);
    let names_now = full_names(&setup.conn);
    assert!(
        names_now.contains(&"Comics › Hero › Drafts".into()) && names_now.contains(&"AC/DC".into()),
        "{names_now:?}"
    );
    let picked = AlbumChoice::Picked { id: robots_covers, name: "Covers".into() };
    let add_into =
        |album| add_pictures(&setup.conn, &AddToAlbumPlan { album, files: inside_pictures.to_vec() }, &[]);
    assert!(
        matches!(add_into(picked), Ok(AddToAlbumResult::Added { album_id, is_new_album: false, .. }) if album_id == robots_covers)
    );
    let deleted_album = AlbumChoice::Picked { id: 77, name: "Covers".into() };
    assert!(matches!(add_into(deleted_album), Err(Error::AlbumGone)));
    let Ok(AddToAlbumResult::Added { album_id: new_album, is_new_album: true, .. }) =
        add_into(AlbumChoice::New("Covers".into()))
    else {
        panic!("a new one in none, though others have the name")
    };
    assert!(matches!(add_into(AlbumChoice::New("covers".into())), Err(Error::NameTaken)));

    // Moving: never into itself or what is in it, nor beside one with the name.
    for (album, parent) in
        [(comics, comics), (comics, hero_album), (comics, hero_covers), (hero_covers, 77), (77, comics)]
    {
        assert_eq!(
            move_album(&setup.conn, album, Some(parent)).unwrap(),
            MoveAlbumResult::Impossible,
            "{album} in {parent}"
        );
    }
    assert_eq!(move_album(&setup.conn, robots_covers, Some(hero_album)).unwrap(), MoveAlbumResult::NameTaken);
    assert_eq!(move_album(&setup.conn, robots_covers, None).unwrap(), MoveAlbumResult::NameTaken);
    assert_eq!(move_album(&setup.conn, robots_covers, Some(inner)).unwrap(), MoveAlbumResult::Moved);
    assert_eq!(
        move_album(&setup.conn, robots_covers, Some(inner)).unwrap(),
        MoveAlbumResult::Moved,
        "where it is"
    );
    let count_move_targets = |album| flat_album_list(&album_tree(&setup.conn).unwrap(), Some(album)).len();
    assert_eq!(
        (count_move_targets(comics), count_move_targets(hero_album)),
        (2, 6),
        "neither itself nor what is in it"
    );

    // Deleted, with those in it: albums with their names elsewhere stay.
    delete_album(&setup.conn, comics).unwrap();
    assert_eq!(full_names(&setup.conn), ["AC/DC", "Covers"]);
    assert_eq!(count_shown(&setup.conn, new_album), 1);
    let [outer, _] = albums_at(&setup.conn, ["Same", "Same/Same"]);
    delete_album(&setup.conn, outer).unwrap();
    assert_eq!(full_names(&setup.conn), ["AC/DC", "Covers"]);
}

#[test]
fn an_export_brings_sub_albums_along() {
    let setup = setup("sub-albums-export");
    let inside_pictures = [setup.library_folder.join("a.png")];
    let shot = [setup.outside_folder.join("shot.png")];
    albums_at(&setup.conn, ["Z/Covers", "Z/Middle/Covers", "Covers", "Z/Empty"]);
    setup.add("Z/Covers", &inside_pictures);
    setup.add("Z/Middle/Covers", &shot);
    let file = setup.temp_dir.path().join("export.toml");
    transfer::export(&setup.conn, &file).unwrap();
    let mut other_conn = open(&setup.temp_dir.path().join("other/library.db")).unwrap();
    let imported = transfer::import(&mut other_conn, &file).unwrap();
    assert_eq!((full_names(&other_conn), imported.albums_made), (full_names(&setup.conn), 6));
    let count_in = |conn: &Connection, full_name: &str| {
        let AlbumMatch::Single { id: album_id, .. } = find_album_by_name(conn, full_name).unwrap() else {
            panic!("{full_name}")
        };
        pictures_in(conn, &View::Album(album_id), Sort::default()).unwrap().len()
    };
    assert_eq!(
        ["Z", "Z/Covers", "Z/Middle/Covers", "Covers"].map(|full_name| count_in(&other_conn, full_name)),
        [2, 1, 1, 0]
    );
    // Again: nothing more.
    assert_eq!(transfer::import(&mut other_conn, &file).unwrap().albums_made, 0);

    // From before there were sub-albums: into the one with that name, wherever the user has put it since.
    let old_export = format!(
        "snaps_export = 1\n[[picture]]\npath = '{0}'\n[[album]]\nname = 'Middle'\npictures = ['{0}']\n\
         [[album]]\nname = 'New'\n[[album]]\nname = ' '\nin = ['Z', '']\n",
        inside_pictures[0].display()
    );
    std::fs::write(&file, old_export).unwrap();
    assert_eq!(transfer::import(&mut other_conn, &file).unwrap().albums_made, 1);
    assert_eq!((count_in(&other_conn, "Z/Middle"), count_in(&other_conn, "New")), (2, 0));
}

/// Speed: what the window reads each time something changes.
#[test]
fn many_albums_cost_little_time() {
    let setup = setup("many-albums");
    setup.conn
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
    assert_eq!(count_shown(&setup.conn, 1), 20_000);
    assert_eq!(first_pictures_in(&setup.conn, &View::Album(1), Sort::default(), None).unwrap().len(), 20_000);
    println!("{:?}", start.elapsed());
    assert!(start.elapsed().as_secs() < 3, "{:?}", start.elapsed());
}

#[test]
fn undo_after_an_album_is_gone_loses_no_picture() {
    let setup = setup("sub-album-gone");
    let (inside_picture, shot) = (setup.library_folder.join("a.png"), setup.outside_folder.join("shot.png"));
    let both_paths = [inside_picture.clone(), shot.clone()];
    let [comics, hero] = albums_at(&setup.conn, ["Comics", "Comics/Hero"]);
    setup.add("Comics", &both_paths[..1]);
    setup.add("Comics/Hero", &both_paths);
    assert_eq!(count_albums_showing(&setup.conn, &both_paths[1..]).unwrap(), 2, "the one around it too");
    let memberships = album_memberships(&setup.conn, comics, &both_paths).unwrap();
    remove_from_album(&setup.conn, comics, &both_paths).unwrap();
    delete_album(&setup.conn, hero).unwrap();
    // A new album doesn't get the old one's id, or it would get the pictures.
    let new_album = create_album_in(&setup.conn, "Unrelated", None).unwrap().unwrap();
    assert_ne!(new_album, hero);
    put_back_in_albums(&setup.conn, comics, &memberships).unwrap();
    assert_eq!(
        (setup.paths(View::Album(comics)), count_shown(&setup.conn, new_album)),
        (both_paths.to_vec(), 0)
    );
    // All gone: nothing to put them in, and nothing goes wrong.
    delete_album(&setup.conn, comics).unwrap();
    put_back_in_albums(&setup.conn, comics, &memberships).unwrap();
}

#[test]
fn an_albums_name_can_be_typed_with_other_spaces() {
    let setup = setup("album-spaces");
    let inside_pictures = [setup.library_folder.join("a.png")];
    let [trip, hero, slash_album] = albums_at(&setup.conn, ["My Trip", "Comics/Hero", "AC/DC"]);
    for (typed, album) in
        [(" My  Trip", trip), ("Comics / Hero", hero), ("comics/  hero ", hero), ("AC / DC", slash_album)]
    {
        assert_eq!(setup.add(typed, &inside_pictures), album, "{typed}");
    }
    // Two albums that are typed in the same way: the user has to say which.
    create_album_in(&setup.conn, "AC/DC", None).unwrap().unwrap();
    assert_eq!(
        find_album_by_name(&setup.conn, "AC/DC").unwrap(),
        AlbumMatch::Several(vec!["AC › DC".into(), "AC/DC".into()])
    );
    // Said before the user is asked where to save one that won't last.
    let temporary_folders = [setup.outside_folder.canonicalize().unwrap()];
    let plan = |album: &str| AddToAlbumPlan {
        album: album.into(),
        files: vec![setup.outside_folder.join("shot.png")],
    };
    assert!(matches!(
        add_pictures(&setup.conn, &plan("AC/DC"), &temporary_folders),
        Err(Error::AmbiguousName(..))
    ));
    assert!(matches!(
        add_pictures(&setup.conn, &plan("My Trip"), &temporary_folders),
        Ok(AddToAlbumResult::Temporary(_))
    ));
}

/// A picture that stands in for a missing one in one album, and was put in the other itself: with one of
/// them deleted, both the picture and the missing one stay.
#[test]
fn a_stand_in_and_its_original_survive_a_deletion() {
    for stands_in_outer in [true, false] {
        let setup = setup("sub-album-stand-in");
        let [comics, hero] = albums_at(&setup.conn, ["Comics", "Comics/Hero"]);
        let both_paths = [setup.library_folder.join("a.png"), setup.outside_folder.join("shot.png")];
        setup.add("Comics", &both_paths[..1]);
        setup.add("Comics/Hero", &both_paths[..1]);
        let picture_id = |path: &PathBuf| -> i64 {
            setup
                .conn
                .query_row("SELECT id FROM pictures WHERE path = ?1", [path.to_string_lossy()], |row| {
                    row.get(0)
                })
                .unwrap()
        };
        setup.add("Other", &both_paths[1..]);
        let stand_in_album = if stands_in_outer { comics } else { hero };
        setup
            .conn
            .execute(
                "UPDATE album_pictures SET stands_in_for = ?1 WHERE album = ?2 AND picture = ?3",
                [picture_id(&both_paths[1]), stand_in_album, picture_id(&both_paths[0])],
            )
            .unwrap();
        delete_album(&setup.conn, hero).unwrap();
        assert_eq!(setup.paths(View::Album(comics)), both_paths);
        assert!(
            album_memberships(&setup.conn, comics, &both_paths)
                .unwrap()
                .iter()
                .all(|membership| membership.stands_in_for.is_none())
        );
    }
}

/// A copy stands in for one missing picture in an album, and for another in the one around it.
#[test]
fn a_copy_that_stands_in_for_two_survives_a_deletion() {
    let setup = setup("sub-album-two-stand-ins");
    let [comics, hero] = albums_at(&setup.conn, ["Comics", "Comics/Hero"]);
    let files = [
        setup.library_folder.join("a.png"),
        setup.outside_folder.join("other.png"),
        setup.outside_folder.join("shot.png"),
    ];
    setup.add("Comics", &files[..1]);
    setup.add("Comics/Hero", &files[..1]);
    setup.add("Elsewhere", &files[1..]);
    let stand_in_sql = "UPDATE album_pictures SET stands_in_for = (SELECT id FROM pictures WHERE path = ?1) WHERE album = ?2";
    for (missing, album) in [(&files[1], comics), (&files[2], hero)] {
        setup.conn.execute(stand_in_sql, rusqlite::params![missing.to_string_lossy(), album]).unwrap();
    }
    delete_album(&setup.conn, hero).unwrap();
    let memberships = album_memberships(&setup.conn, comics, &files).unwrap();
    let stands_in = |path: &PathBuf| {
        memberships
            .iter()
            .find(|membership| membership.path == *path)
            .map(|membership| membership.stands_in_for.is_some())
    };
    assert_eq!(
        (stands_in(&files[0]), stands_in(&files[2])),
        (Some(true), Some(false)),
        "it stands in for one, the other is in it"
    );
}

/// Version 9 makes the albums' tables anew: all that is in them stays, and what another program left
/// behind doesn't stop it.
#[test]
fn an_upgrade_to_sub_albums_loses_nothing() {
    let temp_dir = TempDir::new("album-version-9");
    let library_file = temp_dir.path().join("library.db");
    let old_conn = Connection::open(&library_file).unwrap();
    TABLES.upgrade_to(&old_conn, 0, 8).unwrap();
    old_conn
        .execute_batch(
            "PRAGMA foreign_keys = OFF;
         INSERT INTO pictures (id, path, folder, size, mtime, fingerprint, missing_since)
             VALUES (1, '/x/a.png', '/x', 1, 1, 'f', NULL), (2, '/x/b.png', '/x', 1, 1, 'g', 5);
         INSERT INTO albums (id, name, created) VALUES (3, 'Trip', 7), (9, 'Åre', NULL), (10, 'åre', 8);
         INSERT INTO album_pictures (album, picture, position, stands_in_for)
             VALUES (3, 1, 4, 2), (3, 2, 1, NULL), (10, 1, 2, 77), (3, 88, 3, NULL), (99, 1, 1, NULL);",
        )
        .unwrap();
    drop(old_conn);
    let conn = open(&library_file).unwrap();
    let read_texts = |sql: &str| -> Vec<String> {
        let mut statement = conn.prepare(sql).unwrap();
        statement.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(
        read_texts("SELECT concat_ws('|', id, name, created, parent) FROM albums ORDER BY id"),
        ["3|Trip|7", "9|Åre", "10|åre|8"]
    );
    assert_eq!(
        read_texts(
            "SELECT concat_ws('|', album, picture, position, stands_in_for) FROM album_pictures ORDER BY 1"
        ),
        ["10|1|2", "3|1|4|2", "3|2|1"]
    );
    assert!(read_texts("SELECT \"table\" FROM pragma_foreign_key_check").is_empty());
    // New ids go on after the last one.
    assert_eq!(create_album_in(&conn, "New", Some(3)).unwrap(), Some(11));
    delete_album(&conn, 3).unwrap();
    assert_eq!(read_texts("SELECT name FROM albums ORDER BY id"), ["Åre", "åre"]);
    assert_eq!(count_album_pictures(&conn, 3), 0);
}

fn count_album_pictures(conn: &Connection, album: i64) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM album_pictures WHERE album = ?1", [album], |row| row.get(0)).unwrap()
}
