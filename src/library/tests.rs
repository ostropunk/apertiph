//! The library's tests, on folders of generated pictures.

use super::schema::SCHEMA;
use super::*;
use crate::testutil::TempDir;
use image::{ImageFormat, Rgba, RgbaImage};
use rusqlite::{OptionalExtension, params};
use std::collections::HashSet;

fn picture(path: &Path, seed: u8) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    RgbaImage::from_fn(8, 8, |x, y| Rgba([seed, x as u8, y as u8, 255]))
        .save_with_format(path, ImageFormat::Png)
        .unwrap();
}

fn setup(name: &str) -> (TempDir, Connection, PathBuf) {
    let d = TempDir::new(name);
    let conn = open(&d.path().join("lib/library.db")).unwrap();
    let root = d.path().join("Pictures");
    std::fs::create_dir_all(&root).unwrap();
    add_root(&conn, &root).unwrap();
    (d, conn, root)
}

fn names(conn: &Connection, folder: Option<&Path>) -> Vec<String> {
    let mut v: Vec<String> = pictures(conn, folder)
        .unwrap()
        .iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn scan_finds_pictures_in_sub_folders() {
    let (_d, mut conn, root) = setup("lib-scan");
    picture(&root.join("a.png"), 1);
    picture(&root.join("2024/b.png"), 2);
    picture(&root.join("2024/summer/c.png"), 3);
    picture(&root.join(".hidden/d.png"), 4);
    std::fs::write(root.join("notes.txt"), "x").unwrap();
    let r = scan(&mut conn, false).unwrap();
    assert_eq!(r.added, 3);
    assert_eq!(names(&conn, None), ["a.png", "b.png", "c.png"]);
    assert_eq!(names(&conn, Some(&root.join("2024"))), ["b.png"]);
    // Nothing changed: nothing to do.
    assert!(!scan(&mut conn, false).unwrap().changed());
}

#[test]
fn tree_of_folders() {
    let (_d, mut conn, root) = setup("lib-tree");
    picture(&root.join("2024/summer/c.png"), 3);
    picture(&root.join("2024/b.png"), 2);
    picture(&root.join("2023/x/y/e.png"), 5);
    std::fs::create_dir_all(root.join("empty")).unwrap();
    scan(&mut conn, false).unwrap();
    let tree = folder_tree(&conn).unwrap();
    assert_eq!(tree.len(), 1);
    let t = &tree[0];
    assert_eq!(t.total(), 3);
    let kids: Vec<_> = t.children.iter().map(|c| c.path.file_name().unwrap().to_owned()).collect();
    assert_eq!(kids, ["2023", "2024"]);
    assert_eq!(t.children[1].count, 1);
    assert_eq!(t.children[1].children[0].count, 1);
    assert_eq!(t.children[0].children[0].children[0].count, 1); // 2023/x/y
}

#[test]
fn pictures_below_and_previews() {
    let (_d, mut conn, root) = setup("lib-below");
    // The root holds none of its own; 2024 one, 2023 none but x/y two, and x/z three.
    picture(&root.join("2024/a.png"), 1);
    picture(&root.join("2023/x/y/b.png"), 2);
    picture(&root.join("2023/x/y/c.png"), 3);
    for (i, n) in ["d", "e", "f"].iter().enumerate() {
        picture(&root.join(format!("2023/x/z/{n}.png")), 4 + i as u8);
    }
    scan(&mut conn, false).unwrap();
    let sort = Sort { by: SortBy::Name, reverse: false };
    let file = |p: &Path| p.file_stem().unwrap().to_string_lossy().into_owned();
    let node = folder_node(&conn, &root).unwrap().unwrap();
    assert_eq!(node.count, 0);
    let all: Vec<String> =
        pictures_below(&conn, &node, sort).unwrap().iter().map(|p| file(&p.path)).collect();
    // Folder by folder as the sidebar lists them: 2023 (x/y, x/z) before 2024.
    assert_eq!(all, ["b", "c", "d", "e", "f", "a"]);
    let x = folder_node(&conn, &root.join("2023/x")).unwrap().unwrap();
    assert_eq!(x.total(), 5);
    assert!(folder_node(&conn, &root.join("nowhere")).unwrap().is_none());

    // Previews dig down until they find pictures, and fill up from the next folder.
    let names =
        |n: &FolderNode, k| preview(&conn, n, k, sort).unwrap().iter().map(|p| file(p)).collect::<Vec<_>>();
    assert_eq!(names(&node.children[0], 4), ["b", "c", "d", "e"]);
    assert_eq!(names(&node.children[1], 4), ["a"]);
    assert_eq!(names(&x, 1), ["b"]);
}

#[test]
fn removed_then_moved_keeps_the_record() {
    let (_d, mut conn, root) = setup("lib-move");
    picture(&root.join("a/one.png"), 1);
    picture(&root.join("a/two.png"), 2);
    scan(&mut conn, false).unwrap();
    let id: i64 =
        conn.query_row("SELECT id FROM pictures WHERE path LIKE '%one.png'", [], |r| r.get(0)).unwrap();

    // Moved to another folder and renamed.
    std::fs::create_dir_all(root.join("b")).unwrap();
    std::fs::rename(root.join("a/one.png"), root.join("b/first.png")).unwrap();
    let r = scan(&mut conn, true).unwrap();
    assert_eq!((r.moved, r.added), (1, 0));
    let (id2, missing): (i64, Option<i64>) = conn
        .query_row("SELECT id, missing_since FROM pictures WHERE path LIKE '%first.png'", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(id2, id);
    assert_eq!(missing, None);

    // Deleted: remembered as missing, not shown.
    std::fs::remove_file(root.join("a/two.png")).unwrap();
    let r = scan(&mut conn, true).unwrap();
    assert_eq!(r.missing, 1);
    assert_eq!(names(&conn, None), ["first.png"]);
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM pictures", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 2);

    // Back again: the same record.
    let id: i64 =
        conn.query_row("SELECT id FROM pictures WHERE path LIKE '%two.png'", [], |r| r.get(0)).unwrap();
    picture(&root.join("a/two.png"), 2);
    let r = scan(&mut conn, true).unwrap();
    assert_eq!(r.added, 1);
    let id2: i64 =
        conn.query_row("SELECT id FROM pictures WHERE path LIKE '%two.png'", [], |r| r.get(0)).unwrap();
    assert_eq!(id, id2);
    assert_eq!(names(&conn, None), ["first.png", "two.png"]);
}

#[test]
fn missing_for_long_is_dropped() {
    let (_d, mut conn, root) = setup("lib-purge");
    picture(&root.join("a.png"), 1);
    scan(&mut conn, false).unwrap();
    conn.execute("UPDATE pictures SET missing_since = ?1", [now() - KEEP_MISSING_SECS - 10]).unwrap();
    scan(&mut conn, false).unwrap();
    let count =
        |c: &Connection| c.query_row("SELECT COUNT(*) FROM pictures", [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count(&conn), 0);
    // A full scan finds the file again, as new.
    assert_eq!(scan(&mut conn, true).unwrap().added, 1);
    assert_eq!(count(&conn), 1);
}

#[test]
fn changed_in_place_is_updated() {
    let (_d, mut conn, root) = setup("lib-update");
    picture(&root.join("a.png"), 1);
    scan(&mut conn, false).unwrap();
    // A bigger picture under the same name.
    RgbaImage::from_pixel(64, 64, Rgba([9, 9, 9, 255])).save(root.join("a.png")).unwrap();
    let r = scan(&mut conn, true).unwrap();
    assert_eq!(r.updated, 1);
}

#[test]
fn remove_root_forgets_its_pictures() {
    let (d, mut conn, root) = setup("lib-remove");
    picture(&root.join("a.png"), 1);
    let other = d.path().join("Other");
    picture(&other.join("b.png"), 2);
    add_root(&conn, &other).unwrap();
    scan(&mut conn, false).unwrap();
    assert_eq!(names(&conn, None), ["a.png", "b.png"]);
    remove_root(&conn, &other).unwrap();
    assert_eq!(names(&conn, None), ["a.png"]);
    assert_eq!(roots(&conn).unwrap(), std::slice::from_ref(&root));
    // A nested root keeps pictures that its parent root still holds.
    add_root(&conn, &root.join("sub")).unwrap();
    picture(&root.join("sub/c.png"), 3);
    scan(&mut conn, false).unwrap();
    remove_root(&conn, &root.join("sub")).unwrap();
    assert_eq!(names(&conn, None), ["a.png", "c.png"]);
}

#[test]
fn fingerprints() {
    let d = TempDir::new("lib-fp");
    let (a, b) = (d.path().join("a"), d.path().join("b"));
    std::fs::write(&a, vec![7u8; 200_000]).unwrap();
    std::fs::write(&b, vec![7u8; 200_000]).unwrap();
    assert_eq!(fingerprint(&a, 200_000).unwrap(), fingerprint(&b, 200_000).unwrap());
    let mut v = vec![7u8; 200_000];
    v[199_999] = 8; // differs only at the end
    std::fs::write(&b, v).unwrap();
    assert_ne!(fingerprint(&a, 200_000).unwrap(), fingerprint(&b, 200_000).unwrap());
    std::fs::write(&b, b"tiny").unwrap();
    assert_eq!(fingerprint(&b, 4).unwrap().len(), 32);
}

/// Timing, not run by default: `cargo test --release rescan_speed -- --ignored --nocapture`.
#[test]
#[ignore]
fn rescan_speed() {
    let (_d, mut conn, root) = setup("lib-speed");
    picture(&root.join("seed.png"), 1);
    let seed = std::fs::read(root.join("seed.png")).unwrap();
    for f in 0..400 {
        let dir = root.join(format!("{}/{f}", f / 20));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..50 {
            let mut bytes = seed.clone();
            bytes.extend_from_slice(format!("{f}-{i}").as_bytes()); // unique fingerprints
            std::fs::write(dir.join(format!("{i}.png")), bytes).unwrap();
        }
    }
    let t = std::time::Instant::now();
    let r = scan(&mut conn, false).unwrap();
    println!("first scan of {} pictures: {} ms", r.added, t.elapsed().as_millis());
    let t = std::time::Instant::now();
    assert!(!scan(&mut conn, false).unwrap().changed());
    println!("rescan, nothing changed: {} ms", t.elapsed().as_millis());
}

fn three(name: &str) -> (TempDir, Connection, Vec<PathBuf>) {
    let (d, mut conn, root) = setup(name);
    let paths: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| root.join(format!("{n}.png"))).collect();
    for (i, p) in paths.iter().enumerate() {
        picture(p, i as u8);
    }
    scan(&mut conn, false).unwrap();
    (d, conn, paths)
}

fn view_names(conn: &Connection, v: &View) -> Vec<String> {
    sorted_names(conn, v, Sort::default())
}

fn sorted_names(conn: &Connection, v: &View, sort: Sort) -> Vec<String> {
    pictures_in(conn, v, sort)
        .unwrap()
        .iter()
        .map(|p| p.path.file_stem().unwrap().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn an_old_library_is_brought_up_to_date() {
    let d = TempDir::new("lib-migrate");
    let db = d.path().join("old.db");
    {
        let c = Connection::open(&db).unwrap();
        c.execute_batch(SCHEMA).unwrap();
        c.execute_batch("PRAGMA user_version = 1;").unwrap();
        c.execute("INSERT INTO pictures (path, folder, size, mtime, fingerprint) VALUES ('/x/a.png', '/x', 1, 42, 'f')", [])
            .unwrap();
    }
    let c = open(&db).unwrap();
    let (added, rating): (i64, i64) =
        c.query_row("SELECT added, rating FROM pictures", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((added, rating), (42, 0));
    let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(v, 7);
    let folder: Option<String> =
        c.query_row("SELECT folder FROM albums", [], |r| r.get(0)).optional().unwrap();
    assert_eq!(folder, None); // the column is there
    drop(c);
    open(&db).unwrap(); // opening again changes nothing
}

/// Version 4: a picture first seen now, but on the disk since before, was added then.
#[test]
fn added_is_when_the_file_arrived() {
    let d = TempDir::new("lib-arrived");
    let pic = d.path().join("a.png");
    std::fs::write(&pic, b"x").unwrap();
    let arrived = super::arrived_of(&std::fs::metadata(&pic).unwrap());
    assert!(arrived <= now());
    let db = d.path().join("v3.db");
    {
        let c = open(&db).unwrap();
        c.execute(
            "INSERT INTO pictures (path, folder, size, mtime, fingerprint, added) VALUES (?1, '/x', 1, 1, 'f', ?2)",
            rusqlite::params![pic.to_string_lossy(), now() + 1000],
        )
        .unwrap();
        c.execute_batch("PRAGMA user_version = 3;").unwrap();
    }
    let c = open(&db).unwrap();
    let added: i64 = c.query_row("SELECT added FROM pictures", [], |r| r.get(0)).unwrap();
    assert_eq!(added, arrived);
}

#[test]
fn ratings_and_favourites() {
    let (_d, conn, p) = three("lib-rate");
    set_rating(&conn, &p[..2], 4).unwrap();
    set_rating(&conn, &p[1..2], 9).unwrap(); // at most 5
    set_favourite(&conn, &p[2..], true).unwrap();
    let best_first = Sort { by: SortBy::Rating, reverse: false };
    assert_eq!(sorted_names(&conn, &View::Rated(4), best_first), ["b", "a"]);
    assert_eq!(view_names(&conn, &View::Favourites), ["c"]);
    let want = ViewCounts { favourites: 1, recent: 3, rated: [2, 2, 2, 2, 1] };
    assert_eq!(view_counts(&conn).unwrap(), want);
    let pics = pictures_in(&conn, &View::All, Sort::default()).unwrap();
    assert!(pics.iter().any(|x| x.rating == 5 && !x.favourite));
    // Not in the library: skipped.
    assert_eq!(set_rating(&conn, &[PathBuf::from("/nowhere.png")], 3).unwrap(), 0);
}

#[test]
fn tags_come_and_go() {
    let (_d, conn, p) = three("lib-tags");
    add_tag(&conn, &p, "  Summer   holiday ").unwrap();
    add_tag(&conn, &p[..1], "summer HOLIDAY").unwrap(); // the same tag, case aside
    add_tag(&conn, &p[..1], "Cat").unwrap();
    let t = tags(&conn).unwrap();
    assert_eq!(
        t.iter().map(|t| (t.name.as_str(), t.count)).collect::<Vec<_>>(),
        [("Cat", 1), ("Summer holiday", 3)]
    );
    assert_eq!(view_names(&conn, &View::Tag(t[0].id)), ["a"]);
    assert_eq!(tags_of(&conn, &p[..2]).unwrap(), [("Cat".to_string(), 1), ("Summer holiday".to_string(), 2)]);
    remove_tag(&conn, &p[..1], "Cat").unwrap();
    assert_eq!(tags(&conn).unwrap().len(), 1); // nobody carries "Cat": gone
    assert!(add_tag(&conn, &p, "   ").unwrap() == 0);
}

#[test]
fn album_contents() {
    let (_d, conn, p) = three("lib-albums");
    let id = create_album(&conn, "Best of").unwrap().unwrap();
    assert_eq!(create_album(&conn, "best OF").unwrap(), None); // the name is taken
    add_to_album(&conn, id, &[p[2].clone(), p[0].clone()]).unwrap();
    assert_eq!(add_to_album(&conn, id, &[p[0].clone(), p[1].clone()]).unwrap(), 1);
    let by_name = Sort { by: SortBy::Name, reverse: false };
    assert_eq!(sorted_names(&conn, &View::Album(id), by_name), ["a", "b", "c"]);
    remove_from_album(&conn, id, &p[..1]).unwrap();
    assert_eq!(sorted_names(&conn, &View::Album(id), by_name), ["b", "c"]);
    assert_eq!(albums(&conn).unwrap()[0].count, 2);
    let other = create_album(&conn, "Other").unwrap().unwrap();
    assert!(!rename_album(&conn, other, "best of").unwrap());
    assert!(rename_album(&conn, other, "Later").unwrap());
    assert_eq!(marks(&conn, &p[2]).unwrap().unwrap().albums, ["Best of"]);
    delete_album(&conn, id).unwrap();
    assert_eq!(albums(&conn).unwrap().len(), 1);
    assert_eq!(pictures_in(&conn, &View::All, Sort::default()).unwrap().len(), 3); // the pictures stay
}

/// What Undo needs: which pictures went in, their places to put them back in, who had a tag,
/// and a picture back from the trash.
#[test]
fn undo_helpers() {
    let (_d, conn, p) = three("lib-undo");
    let id = create_album(&conn, "Trip").unwrap().unwrap();
    assert_eq!(add_to_album_listed(&conn, id, &[p[0].clone(), p[1].clone()]).unwrap(), &p[..2]);
    assert_eq!(add_to_album_listed(&conn, id, &[p[1].clone(), p[2].clone()]).unwrap(), &p[2..]);
    let places = album_places(&conn, id, &p[..2]).unwrap();
    assert_eq!(places.len(), 2);
    remove_from_album(&conn, id, &p[..2]).unwrap();
    assert_eq!(albums(&conn).unwrap()[0].count, 1);
    put_back_in_album(&conn, id, &places).unwrap();
    assert_eq!(album_places(&conn, id, &p[..2]).unwrap(), places);
    add_tag(&conn, &p[..1], "Cat").unwrap();
    assert_eq!(with_tag(&conn, &p, " Cat ").unwrap(), &p[..1]);
    mark_missing(&conn, &p[..1]).unwrap();
    assert_eq!(pictures_in(&conn, &View::All, Sort::default()).unwrap().len(), 2);
    came_back(&conn, &p[..1]).unwrap();
    assert_eq!(pictures_in(&conn, &View::All, Sort::default()).unwrap().len(), 3);
    assert_eq!(marks(&conn, &p[0]).unwrap().unwrap().tags, ["Cat"]);
}

#[test]
fn marks_follow_a_move_and_survive_the_trash() {
    let (_d, mut conn, p) = three("lib-marks");
    add_tag(&conn, &p[..1], "Cat").unwrap();
    set_rating(&conn, &p[..1], 3).unwrap();
    let to = p[0].with_file_name("renamed.png");
    std::fs::rename(&p[0], &to).unwrap();
    moved(&conn, &p[0], &to).unwrap();
    let m = marks(&conn, &to).unwrap().unwrap();
    assert_eq!((m.rating, m.tags), (3, vec!["Cat".to_string()]));
    assert!(!scan(&mut conn, true).unwrap().changed()); // the scan agrees

    // Into the trash and back.
    let held = std::fs::read(&to).unwrap();
    std::fs::remove_file(&to).unwrap();
    mark_missing(&conn, std::slice::from_ref(&to)).unwrap();
    assert_eq!(pictures_in(&conn, &View::All, Sort::default()).unwrap().len(), 2);
    std::fs::write(&to, held).unwrap();
    scan(&mut conn, true).unwrap();
    assert_eq!(marks(&conn, &to).unwrap().unwrap().tags, ["Cat"]);
}

/// Quick edits belong to the picture: they follow a move and go when it is forgotten.
#[test]
fn edits_follow_their_picture() {
    let (_d, conn, p) = three("lib-edits");
    let some = |svg: &str| SavedEdits { svg: svg.into(), fingerprint: "f".into() };
    assert_eq!(edits(&conn, &p[0]).unwrap(), None);
    assert!(set_edits(&conn, &p[0], Some(&some("<svg/>"))).unwrap());
    assert!(set_edits(&conn, &p[0], Some(&some("<svg></svg>"))).unwrap());
    let to = p[0].with_file_name("z.png");
    moved(&conn, &p[0], &to).unwrap();
    assert_eq!(edits(&conn, &to).unwrap(), Some(some("<svg></svg>")));
    assert_eq!(edits(&conn, &p[1]).unwrap(), None);
    assert!(set_edits(&conn, &to, None).unwrap());
    assert_eq!(edits(&conn, &to).unwrap(), None);
    assert!(!set_edits(&conn, Path::new("/not/there.png"), Some(&some("<svg/>"))).unwrap());
    set_edits(&conn, &p[1], Some(&some("<svg/>"))).unwrap();
    conn.execute("DELETE FROM pictures", []).unwrap();
    let left: i64 = conn.query_row("SELECT COUNT(*) FROM edits", [], |r| r.get(0)).unwrap();
    assert_eq!(left, 0);
}

#[test]
fn dates_by_year_and_month() {
    let (_d, conn, p) = three("lib-dates");
    let at = |y, m| gtk::glib::DateTime::from_local(y, m, 15, 12, 0, 0.0).unwrap().to_unix();
    conn.execute(
        "UPDATE pictures SET taken = ?2 WHERE path = ?1",
        params![p[0].to_string_lossy(), at(2023, 7)],
    )
    .unwrap();
    conn.execute(
        "UPDATE pictures SET taken = ?2 WHERE path = ?1",
        params![p[1].to_string_lossy(), at(2023, 2)],
    )
    .unwrap();
    conn.execute(
        "UPDATE pictures SET taken = ?2 WHERE path = ?1",
        params![p[2].to_string_lossy(), at(2021, 7)],
    )
    .unwrap();
    assert_eq!(dates(&conn).unwrap(), [(2023, vec![(7, 1), (2, 1)]), (2021, vec![(7, 1)])]);
    assert_eq!(view_names(&conn, &View::Year(2023)), ["a", "b"]);
    assert_eq!(view_names(&conn, &View::Month(2021, 7)), ["c"]);
}

#[test]
fn sorting() {
    let (_d, mut conn, root) = setup("lib-sort");
    let at = |y, m| gtk::glib::DateTime::from_local(y, m, 15, 12, 0, 0.0).unwrap().to_unix();
    // name, taken, rating, added
    let pics = [("IMG_10", at(2023, 7), 3, 3), ("img_2", at(2021, 7), 5, 1), ("b", at(2023, 2), 3, 2)];
    for (i, (name, ..)) in pics.iter().enumerate() {
        picture(&root.join(format!("{name}.png")), i as u8);
    }
    scan(&mut conn, false).unwrap();
    for (name, taken, rating, added) in pics {
        conn.execute(
            "UPDATE pictures SET taken = ?2, rating = ?3, added = ?4 WHERE path = ?1",
            params![root.join(format!("{name}.png")).to_string_lossy(), taken, rating, added],
        )
        .unwrap();
    }
    let names = |by, reverse| sorted_names(&conn, &View::All, Sort { by, reverse });
    assert_eq!(names(SortBy::Taken, false), ["IMG_10", "b", "img_2"]);
    assert_eq!(names(SortBy::Taken, true), ["img_2", "b", "IMG_10"]);
    assert_eq!(names(SortBy::Name, false), ["b", "img_2", "IMG_10"]); // 2 before 10, any case
    assert_eq!(names(SortBy::Name, true), ["IMG_10", "img_2", "b"]);
    assert_eq!(names(SortBy::Rating, false), ["img_2", "IMG_10", "b"]); // newest first in a rating
    assert_eq!(names(SortBy::Rating, true), ["b", "IMG_10", "img_2"]);
    assert_eq!(names(SortBy::Added, false), ["IMG_10", "b", "img_2"]);
    assert_eq!(names(SortBy::Added, true), ["img_2", "b", "IMG_10"]);
    // Equal dates: by path, and turned round with the rest.
    conn.execute("UPDATE pictures SET taken = 0", []).unwrap();
    assert_eq!(names(SortBy::Taken, false), ["IMG_10", "b", "img_2"]);
    assert_eq!(names(SortBy::Taken, true), ["img_2", "b", "IMG_10"]);
    for by in SortBy::ALL {
        assert_eq!(SortBy::from_key(by.key()), Some(by));
        // The first few: the start of the whole list, every way round.
        for reverse in [false, true] {
            let sort = Sort { by, reverse };
            let all = pictures_in(&conn, &View::All, sort).unwrap();
            assert_eq!(
                first_pictures_in(&conn, &View::All, sort, Some(2)).unwrap(),
                all[..2],
                "{by:?} {reverse}"
            );
        }
    }
}

#[test]
fn export_and_import_into_another_library() {
    let (d, mut conn, root) = setup("lib-transfer");
    picture(&root.join("a.png"), 1);
    picture(&root.join("b.png"), 2);
    picture(&root.join("c.png"), 3);
    scan(&mut conn, false).unwrap();
    let p = |n: &str| root.join(n);
    set_rating(&conn, &[p("a.png")], 4).unwrap();
    set_favourite(&conn, &[p("b.png")], true).unwrap();
    add_tag(&conn, &[p("a.png"), p("b.png")], "Cat").unwrap();
    let album = create_album(&conn, "Best of").unwrap().unwrap();
    add_to_album(&conn, album, &[p("c.png"), p("a.png")]).unwrap();
    create_album(&conn, "Empty").unwrap();
    let file = d.path().join("marks.toml");
    let out = transfer::export(&conn, &file).unwrap();
    assert_eq!(out, transfer::Exported { pictures: 3, albums: 2 });
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("tags = [\"Cat\"]") && text.contains("name = \"Best of\""), "{text}");

    // Another library over the same folder, where b.png was renamed meanwhile.
    std::fs::rename(p("b.png"), p("b2.png")).unwrap();
    let mut other = open(&d.path().join("other/library.db")).unwrap();
    add_root(&other, &root).unwrap();
    scan(&mut other, false).unwrap();
    let got = transfer::import(&mut other, &file).unwrap();
    assert_eq!(got, transfer::Imported { found: 3, moved: 1, missing: 0, albums_made: 2 });
    let m = |c: &Connection, n: &str| marks(c, &p(n)).unwrap().unwrap();
    assert_eq!(
        m(&other, "a.png"),
        Marks { rating: 4, favourite: false, tags: vec!["Cat".into()], albums: vec!["Best of".into()] }
    );
    assert_eq!(
        m(&other, "b2.png"),
        Marks { rating: 0, favourite: true, tags: vec!["Cat".into()], albums: vec![] }
    );
    // The album's order came along: c, then a.
    let order: Vec<String> = other
        .prepare("SELECT p.path FROM album_pictures ap JOIN pictures p ON p.id = ap.picture JOIN albums al ON al.id = ap.album WHERE al.name = 'Best of' ORDER BY ap.position")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(order, [p("c.png").to_string_lossy(), p("a.png").to_string_lossy()]);
    // Importing again changes nothing more.
    let again = transfer::import(&mut other, &file).unwrap();
    assert_eq!(again.albums_made, 0);
    assert_eq!(m(&other, "a.png").tags, vec!["Cat".to_string()]);

    // Not an export.
    std::fs::write(d.path().join("x.toml"), "hello = 1").unwrap();
    assert!(transfer::import(&mut other, &d.path().join("x.toml")).is_err());
}

/// The fallback when the file can't be opened: an empty library that works.
#[test]
fn library_in_memory_works() {
    let conn = open_in_memory().unwrap();
    assert!(roots(&conn).unwrap().is_empty());
    assert_eq!(create_album(&conn, "Trip").unwrap(), Some(1));
}

/// A picture that can't be read (of another user, on a bad cable) is in the library once it can:
/// its folder, whose date is the same then, is looked into again.
#[test]
fn an_unreadable_picture_is_tried_again() {
    use std::os::unix::fs::PermissionsExt;
    let (_d, mut conn, p) = three("lib-unreadable");
    let new = p[0].with_file_name("new.png");
    picture(&new, 77);
    let set_mode = |mode| std::fs::set_permissions(&new, std::fs::Permissions::from_mode(mode)).unwrap();
    set_mode(0o000);
    if std::fs::File::open(&new).is_ok() {
        return; // root reads everything
    }
    assert_eq!(scan(&mut conn, true).unwrap(), ScanReport::default());
    set_mode(0o644);
    assert_eq!(scan(&mut conn, false).unwrap().added, 1);
    assert!(!scan(&mut conn, false).unwrap().changed());
}

/// A picture saved anew between being read and being written to the library: the next scan has it as
/// it is, though the folder's date says that nothing changed.
#[test]
fn a_picture_that_changes_during_a_scan_is_read_again() {
    let (d, mut conn, p) = three("lib-changing");
    let db = d.path().join("lib/library.db");
    let new = p[0].with_file_name("new.png");
    picture(&new, 90);
    // The scan reads the picture, then waits for the library.
    let lock = lock_for(&db, 900);
    let scanning = {
        let db = db.clone();
        std::thread::spawn(move || scan_with(&open(&db).unwrap(), true, &HashSet::new()).unwrap())
    };
    std::thread::sleep(std::time::Duration::from_millis(500));
    RgbaImage::from_pixel(40, 40, Rgba([1, 2, 3, 255])).save(&new).unwrap();
    lock.join().unwrap();
    assert_eq!(scanning.join().unwrap(), ScanReport::default());
    assert_eq!(scan(&mut conn, false).unwrap().added, 1);
    let known: String = conn
        .query_row("SELECT fingerprint FROM pictures WHERE path = ?1", [new.to_string_lossy()], |r| r.get(0))
        .unwrap();
    assert_eq!(known, fingerprint(&new, std::fs::metadata(&new).unwrap().len()).unwrap());
}

/// Locks the library from another connection for a while.
fn lock_for(db: &Path, ms: u64) -> std::thread::JoinHandle<()> {
    let (locked, wait) = std::sync::mpsc::channel();
    let other = open(db).unwrap();
    let t = std::thread::spawn(move || {
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        locked.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(ms));
        other.execute_batch("COMMIT").unwrap();
    });
    wait.recv().unwrap();
    t
}

/// While something else writes (a scan, an import): every change waits its turn and none fails.
#[test]
fn changes_wait_for_the_lock() {
    let (d, mut conn, p) = three("lib-lock");
    let db = d.path().join("lib/library.db");
    let album = create_album(&conn, "Trip").unwrap().unwrap();
    type Change<'a> = &'a dyn Fn(&Connection) -> rusqlite::Result<()>;
    let changes: [(&str, Change); 7] = [
        ("rating", &|c| set_rating(c, &p, 3).map(drop)),
        ("tag", &|c| add_tag(c, &p, "Cat").map(drop)),
        ("album", &|c| add_to_album(c, album, &p).map(drop)),
        ("back in the album", &|c| put_back_in_album(c, album, &[(p[0].clone(), 1)])),
        ("moved", &|c| moved(c, &p[0], &p[0])),
        ("missing", &|c| mark_missing(c, &p).and_then(|()| came_back(c, &p))),
        ("folder", &|c| remove_root(c, Path::new("/nowhere"))),
    ];
    for (name, change) in changes {
        let lock = lock_for(&db, 150);
        change(&conn).unwrap_or_else(|e| panic!("{name}: {e}"));
        lock.join().unwrap();
    }
    picture(&p[0].with_file_name("new.png"), 40);
    let lock = lock_for(&db, 150);
    assert_eq!(scan(&mut conn, true).unwrap().added, 1);
    lock.join().unwrap();
}

/// Snaps moves a picture that a scan has just looked at and is waiting to write: it isn't there twice.
#[test]
fn a_picture_moved_while_a_scan_waits_is_there_once() {
    let (d, conn, p) = three("lib-moved-meanwhile");
    let db = d.path().join("lib/library.db");
    RgbaImage::from_pixel(30, 30, Rgba([7, 8, 9, 255])).save(&p[0]).unwrap(); // changed
    let (other, to) = (open(&db).unwrap(), p[0].with_file_name("moved.png"));
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let scanning = std::thread::spawn(move || scan_with(&conn, true, &HashSet::new()).unwrap());
    std::thread::sleep(std::time::Duration::from_millis(500));
    std::fs::rename(&p[0], &to).unwrap();
    other.execute("UPDATE pictures SET path = ?2 WHERE path = ?1", params![text(&p[0]), text(&to)]).unwrap();
    other.execute_batch("COMMIT").unwrap();
    assert!(!scanning.join().unwrap().changed());
    let paths: i64 = other.query_row("SELECT COUNT(*) FROM pictures", [], |r| r.get(0)).unwrap();
    assert_eq!(paths, 3);
}

/// What couldn't be written isn't said to be in the library: the next scan has it.
#[test]
fn a_failed_scan_tells_only_what_was_kept() {
    let (_d, conn, p) = three("lib-failed-scan");
    picture(&p[0].with_file_name("new.png"), 41);
    conn.execute_batch(
        "CREATE TRIGGER broken BEFORE UPDATE ON folders BEGIN SELECT RAISE(ABORT, 'broken'); END",
    )
    .unwrap();
    let mut report = ScanReport::default();
    assert!(scan_telling(&conn, true, &HashSet::new(), &mut report).is_err());
    assert_eq!(report, ScanReport::default());
    conn.execute_batch("DROP TRIGGER broken").unwrap();
    assert_eq!(scan_with(&conn, true, &HashSet::new()).unwrap().added, 1);
}
