//! The library's tests, on folders of generated pictures.

use super::schema::SCHEMA_V1;
use super::*;
use crate::testutil::TempDir;
use image::{ImageFormat, Rgba, RgbaImage};
use rusqlite::params;
use std::collections::HashSet;

fn save_picture(path: &Path, seed: u8) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    RgbaImage::from_fn(8, 8, |x, y| Rgba([seed, x as u8, y as u8, 255]))
        .save_with_format(path, ImageFormat::Png)
        .unwrap();
}

fn setup(name: &str) -> (TempDir, Connection, PathBuf) {
    let temp_dir = TempDir::new(name);
    let conn = open(&temp_dir.path().join("lib/library.db")).unwrap();
    let root = temp_dir.path().join("Pictures");
    std::fs::create_dir_all(&root).unwrap();
    add_root(&conn, &root).unwrap();
    (temp_dir, conn, root)
}

fn picture_names(conn: &Connection, folder: Option<&Path>) -> Vec<String> {
    let mut names: Vec<String> = pictures_in_folder(conn, folder)
        .unwrap()
        .iter()
        .map(|picture| picture.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn scan_finds_pictures_in_sub_folders() {
    let (_temp_dir, mut conn, root) = setup("lib-scan");
    save_picture(&root.join("a.png"), 1);
    save_picture(&root.join("2024/b.png"), 2);
    save_picture(&root.join("2024/summer/c.png"), 3);
    save_picture(&root.join(".hidden/d.png"), 4);
    std::fs::write(root.join("notes.txt"), "x").unwrap();
    let report = scan(&mut conn, false).unwrap();
    assert_eq!(report.added, 3);
    assert_eq!(picture_names(&conn, None), ["a.png", "b.png", "c.png"]);
    assert_eq!(picture_names(&conn, Some(&root.join("2024"))), ["b.png"]);
    // Nothing changed: nothing to do.
    assert!(!scan(&mut conn, false).unwrap().has_changes());
}

#[test]
fn tree_of_folders() {
    let (_temp_dir, mut conn, root) = setup("lib-tree");
    save_picture(&root.join("2024/summer/c.png"), 3);
    save_picture(&root.join("2024/b.png"), 2);
    save_picture(&root.join("2023/x/y/e.png"), 5);
    std::fs::create_dir_all(root.join("empty")).unwrap();
    scan(&mut conn, false).unwrap();
    let tree = folder_tree(&conn).unwrap();
    assert_eq!(tree.len(), 1);
    let root_node = &tree[0];
    assert_eq!(root_node.total_count(), 3);
    let child_names: Vec<_> =
        root_node.children.iter().map(|child| child.path.file_name().unwrap().to_owned()).collect();
    assert_eq!(child_names, ["2023", "2024"]);
    assert_eq!(root_node.children[1].own_count, 1);
    assert_eq!(root_node.children[1].children[0].own_count, 1);
    assert_eq!(root_node.children[0].children[0].children[0].own_count, 1); // 2023/x/y
}

#[test]
fn pictures_below_and_previews() {
    let (_temp_dir, mut conn, root) = setup("lib-below");
    // The root holds none of its own; 2024 one, 2023 none but x/y two, and x/z three.
    save_picture(&root.join("2024/a.png"), 1);
    save_picture(&root.join("2023/x/y/b.png"), 2);
    save_picture(&root.join("2023/x/y/c.png"), 3);
    for (i, name) in ["d", "e", "f"].iter().enumerate() {
        save_picture(&root.join(format!("2023/x/z/{name}.png")), 4 + i as u8);
    }
    scan(&mut conn, false).unwrap();
    let sort = Sort { by: SortBy::Name, is_reversed: false };
    let file_name = |path: &Path| path.file_stem().unwrap().to_string_lossy().into_owned();
    let node = folder_node(&conn, &root).unwrap().unwrap();
    assert_eq!(node.own_count, 0);
    let all_names: Vec<String> =
        pictures_below(&conn, &node, sort).unwrap().iter().map(|picture| file_name(&picture.path)).collect();
    // Folder by folder as the sidebar lists them: 2023 (x/y, x/z) before 2024.
    assert_eq!(all_names, ["b", "c", "d", "e", "f", "a"]);
    let x_node = folder_node(&conn, &root.join("2023/x")).unwrap().unwrap();
    assert_eq!(x_node.total_count(), 5);
    assert!(folder_node(&conn, &root.join("nowhere")).unwrap().is_none());

    // Previews dig down until they find pictures, and fill up from the next folder.
    let preview_names = |node: &FolderNode, limit| {
        preview_pictures(&conn, node, limit, sort)
            .unwrap()
            .iter()
            .map(|path| file_name(path))
            .collect::<Vec<_>>()
    };
    assert_eq!(preview_names(&node.children[0], 4), ["b", "c", "d", "e"]);
    assert_eq!(preview_names(&node.children[1], 4), ["a"]);
    assert_eq!(preview_names(&x_node, 1), ["b"]);
}

#[test]
fn removed_then_moved_keeps_the_record() {
    let (temp_dir, mut conn, root) = setup("lib-move");
    save_picture(&root.join("a/one.png"), 1);
    save_picture(&root.join("a/two.png"), 2);
    scan(&mut conn, false).unwrap();
    let id: i64 =
        conn.query_row("SELECT id FROM pictures WHERE path LIKE '%one.png'", [], |row| row.get(0)).unwrap();

    // Moved to another folder and renamed.
    std::fs::create_dir_all(root.join("b")).unwrap();
    std::fs::rename(root.join("a/one.png"), root.join("b/first.png")).unwrap();
    let report = scan(&mut conn, true).unwrap();
    assert_eq!((report.moved, report.added), (1, 0));
    let (new_id, missing): (i64, Option<i64>) = conn
        .query_row("SELECT id, missing_since FROM pictures WHERE path LIKE '%first.png'", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    assert_eq!(new_id, id);
    assert_eq!(missing, None);

    // Gone: remembered as missing, not shown.
    let place_outside = temp_dir.path().join("two.png");
    std::fs::rename(root.join("a/two.png"), &place_outside).unwrap();
    let report = scan(&mut conn, true).unwrap();
    assert_eq!(report.missing, 1);
    assert_eq!(picture_names(&conn, None), ["first.png"]);
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM pictures", [], |row| row.get(0)).unwrap();
    assert_eq!(count, 2);

    // Back again: the same record.
    let id: i64 =
        conn.query_row("SELECT id FROM pictures WHERE path LIKE '%two.png'", [], |row| row.get(0)).unwrap();
    std::fs::rename(&place_outside, root.join("a/two.png")).unwrap();
    let report = scan(&mut conn, true).unwrap();
    assert_eq!(report.added, 1);
    let new_id: i64 =
        conn.query_row("SELECT id FROM pictures WHERE path LIKE '%two.png'", [], |row| row.get(0)).unwrap();
    assert_eq!(id, new_id);
    assert_eq!(picture_names(&conn, None), ["first.png", "two.png"]);
}

#[test]
fn missing_for_long_is_dropped() {
    let (_temp_dir, mut conn, root) = setup("lib-purge");
    save_picture(&root.join("a.png"), 1);
    scan(&mut conn, false).unwrap();
    conn.execute("UPDATE pictures SET missing_since = ?1", [now() - KEEP_MISSING_SECS - 10]).unwrap();
    scan(&mut conn, false).unwrap();
    let count = |conn: &Connection| {
        conn.query_row("SELECT COUNT(*) FROM pictures", [], |row| row.get::<_, i64>(0)).unwrap()
    };
    assert_eq!(count(&conn), 0);
    // A full scan finds the file again, as new.
    assert_eq!(scan(&mut conn, true).unwrap().added, 1);
    assert_eq!(count(&conn), 1);
}

#[test]
fn changed_in_place_is_updated() {
    let (_temp_dir, mut conn, root) = setup("lib-update");
    save_picture(&root.join("a.png"), 1);
    scan(&mut conn, false).unwrap();
    // A bigger picture under the same name.
    RgbaImage::from_pixel(64, 64, Rgba([9, 9, 9, 255])).save(root.join("a.png")).unwrap();
    let report = scan(&mut conn, true).unwrap();
    assert_eq!(report.updated, 1);
}

#[test]
fn remove_root_forgets_its_pictures() {
    let (temp_dir, mut conn, root) = setup("lib-remove");
    save_picture(&root.join("a.png"), 1);
    let other = temp_dir.path().join("Other");
    save_picture(&other.join("b.png"), 2);
    add_root(&conn, &other).unwrap();
    scan(&mut conn, false).unwrap();
    assert_eq!(picture_names(&conn, None), ["a.png", "b.png"]);
    remove_root(&conn, &other).unwrap();
    assert_eq!(picture_names(&conn, None), ["a.png"]);
    assert_eq!(roots(&conn).unwrap(), std::slice::from_ref(&root));
    // A nested root keeps pictures that its parent root still holds.
    add_root(&conn, &root.join("sub")).unwrap();
    save_picture(&root.join("sub/c.png"), 3);
    scan(&mut conn, false).unwrap();
    remove_root(&conn, &root.join("sub")).unwrap();
    assert_eq!(picture_names(&conn, None), ["a.png", "c.png"]);
}

#[test]
fn fingerprints() {
    let temp_dir = TempDir::new("lib-fp");
    let (a, b) = (temp_dir.path().join("a"), temp_dir.path().join("b"));
    std::fs::write(&a, vec![7u8; 200_000]).unwrap();
    std::fs::write(&b, vec![7u8; 200_000]).unwrap();
    assert_eq!(fingerprint(&a, 200_000).unwrap(), fingerprint(&b, 200_000).unwrap());
    let mut contents = vec![7u8; 200_000];
    contents[199_999] = 8; // differs only at the end
    std::fs::write(&b, contents).unwrap();
    assert_ne!(fingerprint(&a, 200_000).unwrap(), fingerprint(&b, 200_000).unwrap());
    std::fs::write(&b, b"tiny").unwrap();
    assert_eq!(fingerprint(&b, 4).unwrap().len(), 32);
}

/// Timing, not run by default: `cargo test --release rescan_speed -- --ignored --nocapture`.
#[test]
#[ignore]
fn rescan_speed() {
    let (_temp_dir, mut conn, root) = setup("lib-speed");
    save_picture(&root.join("seed.png"), 1);
    let seed = std::fs::read(root.join("seed.png")).unwrap();
    for folder_number in 0..400 {
        let folder = root.join(format!("{}/{folder_number}", folder_number / 20));
        std::fs::create_dir_all(&folder).unwrap();
        for i in 0..50 {
            let mut bytes = seed.clone();
            bytes.extend_from_slice(format!("{folder_number}-{i}").as_bytes()); // unique fingerprints
            std::fs::write(folder.join(format!("{i}.png")), bytes).unwrap();
        }
    }
    let start = std::time::Instant::now();
    let report = scan(&mut conn, false).unwrap();
    println!("first scan of {} pictures: {} ms", report.added, start.elapsed().as_millis());
    let start = std::time::Instant::now();
    assert!(!scan(&mut conn, false).unwrap().has_changes());
    println!("rescan, nothing changed: {} ms", start.elapsed().as_millis());
}

fn setup_three_pictures(name: &str) -> (TempDir, Connection, Vec<PathBuf>) {
    let (temp_dir, mut conn, root) = setup(name);
    let paths: Vec<PathBuf> = ["a", "b", "c"].iter().map(|name| root.join(format!("{name}.png"))).collect();
    for (i, path) in paths.iter().enumerate() {
        save_picture(path, i as u8);
    }
    scan(&mut conn, false).unwrap();
    (temp_dir, conn, paths)
}

fn view_names(conn: &Connection, view: &View) -> Vec<String> {
    sorted_names(conn, view, Sort::default())
}

fn sorted_names(conn: &Connection, view: &View, sort: Sort) -> Vec<String> {
    pictures_in(conn, view, sort)
        .unwrap()
        .iter()
        .map(|picture| picture.path.file_stem().unwrap().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn an_old_library_is_brought_up_to_date() {
    let temp_dir = TempDir::new("lib-migrate");
    let library_file = temp_dir.path().join("old.db");
    {
        let old_conn = Connection::open(&library_file).unwrap();
        old_conn.execute_batch(SCHEMA_V1).unwrap();
        old_conn.execute_batch("PRAGMA user_version = 1;").unwrap();
        old_conn.execute("INSERT INTO pictures (path, folder, size, mtime, fingerprint) VALUES ('/x/a.png', '/x', 1, 42, 'f')", [])
            .unwrap();
    }
    let conn = open(&library_file).unwrap();
    let (added, rating): (i64, i64) = conn
        .query_row("SELECT added, rating FROM pictures", [], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    assert_eq!((added, rating), (42, 0));
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
    assert_eq!(version, 9);
    drop(conn);
    open(&library_file).unwrap(); // opening again changes nothing
}

/// Several open an old library at the same time (the window, and `apertiph add-to-album`): all of them can,
/// everything is still in it, and the one backup is the library as it was.
#[test]
fn two_open_an_old_library_at_once() {
    for version in 0..TABLES.version {
        for round in 0..20 {
            let temp_dir = TempDir::new(&format!("lib-two-{version}-{round}"));
            let library_file = temp_dir.path().join("library.db");
            let old_conn = Connection::open(&library_file).unwrap();
            TABLES.upgrade_to(&old_conn, 0, version).unwrap();
            if version > 0 {
                old_conn
                    .execute_batch(
                        "INSERT INTO pictures (path, folder, size, mtime, fingerprint)
                     VALUES ('/x/a.png', '/x', 1, 42, 'f')",
                    )
                    .unwrap();
            }
            if version > 1 {
                old_conn.execute_batch("INSERT INTO albums (name) VALUES ('Trip')").unwrap();
            }
            drop(old_conn);
            let start_barrier = std::sync::Barrier::new(3);
            std::thread::scope(|scope| {
                let openers = [(); 3].map(|()| {
                    scope.spawn(|| {
                        start_barrier.wait();
                        open(&library_file).map(drop)
                    })
                });
                for opener in openers {
                    assert_eq!(opener.join().unwrap(), Ok(()), "version {version}, round {round}");
                }
            });
            let conn = open(&library_file).unwrap();
            backup::check(&conn).unwrap();
            assert!(TABLES.schema_age(&conn) == Ok(tiph::library::SchemaAge::Current));
            let count = |sql: &str| conn.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
            assert_eq!(count("SELECT COUNT(*) FROM pictures"), i64::from(version > 0));
            assert_eq!(count("SELECT COUNT(*) FROM albums"), i64::from(version > 1));
            let backups = backup::list(&library_file);
            assert_eq!(backups.len(), usize::from(version > 0), "{backups:?}");
            for backup in backups {
                let backup_version =
                    Connection::open(&backup.path)
                        .unwrap()
                        .query_row("PRAGMA user_version", [], |row| row.get(0));
                assert_eq!(backup_version, Ok(version));
            }
        }
    }
}

/// Each time it goes wrong, the library stays as it was, and so does its first backup.
#[test]
fn an_upgrade_that_fails_changes_nothing() {
    let temp_dir = TempDir::new("lib-upgrade-fails");
    let library_file = temp_dir.path().join("library.db");
    let old_conn = Connection::open(&library_file).unwrap();
    TABLES.upgrade_to(&old_conn, 0, 4).unwrap();
    // The last step can't be done.
    old_conn.execute_batch("ALTER TABLE pictures ADD COLUMN trashed; UPDATE folders SET mtime = 7").unwrap();
    let first_backups = {
        open(&library_file).unwrap_err();
        backup::list(&library_file)
    };
    for i in 0..6 {
        // (Something is changed in between by the Apertiph that made it.)
        old_conn.execute("INSERT INTO albums (name) VALUES (?1)", [i]).unwrap();
        for _ in 0..2 {
            open(&library_file).unwrap_err();
        }
    }
    let version: i64 = old_conn.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
    assert_eq!((version, first_backups.len()), (4, 1));
    let backups = backup::list(&library_file);
    // The first and the last three. (Each backup's name has its second, and here they are made faster than
    // that, so most get a time in the future. If a second began meanwhile, one more stays: the newest that
    // isn't in the future.)
    assert!(backups.contains(&first_backups[0]) && (4..=5).contains(&backups.len()), "{backups:?}");
    let albums_in = |backup: &backup::Backup| {
        Connection::open(&backup.path).unwrap().query_row("SELECT COUNT(*) FROM albums", [], |row| row.get(0))
    };
    let albums: Vec<i64> = backups[..3].iter().map(|backup| albums_in(backup).unwrap()).collect();
    assert_eq!(albums, [6, 5, 4]);
}

/// One from a newer Apertiph isn't written to: what this one doesn't know would be lost.
#[test]
fn a_library_of_a_newer_apertiph_is_left_alone() {
    let temp_dir = TempDir::new("lib-newer");
    let library_file = temp_dir.path().join("library.db");
    drop(open(&library_file).unwrap());
    Connection::open(&library_file).unwrap().pragma_update(None, "user_version", TABLES.version + 1).unwrap();
    let bytes_before = std::fs::read(&library_file).unwrap();
    for error in [open(&library_file).unwrap_err(), TABLES.open_to_read(&library_file).unwrap_err()] {
        assert!(!backup::is_damage(&error));
        assert_eq!(error.to_string(), t!("library.newer"));
    }
    assert!(std::fs::read(&library_file).unwrap() == bytes_before && backup::list(&library_file).is_empty());
}

/// Version 4: for a file that was on the disk before Apertiph first saw it, `added` is when it came there.
#[test]
fn added_is_when_the_file_arrived() {
    let temp_dir = TempDir::new("lib-arrived");
    let picture = temp_dir.path().join("a.png");
    std::fs::write(&picture, b"x").unwrap();
    let arrived = super::arrival_secs(&std::fs::metadata(&picture).unwrap());
    assert!(arrived <= now());
    let library_file = temp_dir.path().join("v3.db");
    {
        let conn = open(&library_file).unwrap();
        conn.execute(
            "INSERT INTO pictures (path, folder, size, mtime, fingerprint, added) VALUES (?1, '/x', 1, 1, 'f', ?2)",
            rusqlite::params![picture.to_string_lossy(), now() + 1000],
        )
        .unwrap();
        conn.execute_batch(
            "DROP INDEX pictures_outside; DROP INDEX album_pictures_picture; DROP INDEX album_pictures_position;
             DROP INDEX album_pictures_stands_in_for; ALTER TABLE album_pictures DROP COLUMN stands_in_for;
             ALTER TABLE pictures DROP COLUMN outside;
             ALTER TABLE pictures DROP COLUMN trashed;
             DROP INDEX albums_place; ALTER TABLE albums DROP COLUMN parent;
             ALTER TABLE albums ADD COLUMN folder TEXT;
             PRAGMA user_version = 3;",
        )
        .unwrap();
    }
    let conn = open(&library_file).unwrap();
    let added: i64 = conn.query_row("SELECT added FROM pictures", [], |row| row.get(0)).unwrap();
    assert_eq!(added, arrived);
}

#[test]
fn ratings_and_favourites() {
    let (_temp_dir, conn, paths) = setup_three_pictures("lib-rate");
    set_rating(&conn, &paths[..2], 4).unwrap();
    set_rating(&conn, &paths[1..2], 9).unwrap(); // at most 5
    set_favourite(&conn, &paths[2..], true).unwrap();
    let best_first = Sort { by: SortBy::Rating, is_reversed: false };
    assert_eq!(sorted_names(&conn, &View::Rated(4), best_first), ["b", "a"]);
    assert_eq!(view_names(&conn, &View::Favourites), ["c"]);
    let expected = ViewCounts { favourites: 1, recent: 3, rated: [2, 2, 2, 2, 1], all_pictures: 3 };
    assert_eq!(view_counts(&conn).unwrap(), expected);
    let pictures = pictures_in(&conn, &View::AllPictures, Sort::default()).unwrap();
    assert!(pictures.iter().any(|picture| picture.rating == 5 && !picture.is_favourite));
    // Not in the library: skipped.
    assert_eq!(set_rating(&conn, &[PathBuf::from("/nowhere.png")], 3).unwrap(), 0);
}

#[test]
fn tags_come_and_go() {
    let (_temp_dir, conn, paths) = setup_three_pictures("lib-tags");
    add_tag(&conn, &paths, "  Summer   holiday ").unwrap();
    add_tag(&conn, &paths[..1], "summer HOLIDAY").unwrap(); // the same tag, case aside
    add_tag(&conn, &paths[..1], "Cat").unwrap();
    let tags = all_tags(&conn).unwrap();
    assert_eq!(
        tags.iter().map(|tag| (tag.name.as_str(), tag.count)).collect::<Vec<_>>(),
        [("Cat", 1), ("Summer holiday", 3)]
    );
    assert_eq!(view_names(&conn, &View::Tag(tags[0].id)), ["a"]);
    assert_eq!(
        tags_of(&conn, &paths[..2]).unwrap(),
        [("Cat".to_string(), 1), ("Summer holiday".to_string(), 2)]
    );
    remove_tag(&conn, &paths[..1], "Cat").unwrap();
    assert_eq!(all_tags(&conn).unwrap().len(), 1); // nobody carries "Cat": gone
    assert!(add_tag(&conn, &paths, "   ").unwrap() == 0);
}

#[test]
fn album_contents() {
    let (_temp_dir, conn, paths) = setup_three_pictures("lib-albums");
    let album = create_album(&conn, "Best of").unwrap().unwrap();
    assert_eq!(create_album(&conn, "best OF").unwrap(), None); // the name is taken
    add_to_album(&conn, album, &[paths[2].clone(), paths[0].clone()]).unwrap();
    assert_eq!(add_to_album(&conn, album, &[paths[0].clone(), paths[1].clone()]).unwrap(), 1);
    let by_name = Sort { by: SortBy::Name, is_reversed: false };
    assert_eq!(sorted_names(&conn, &View::Album(album), by_name), ["a", "b", "c"]);
    remove_from_album(&conn, album, &paths[..1]).unwrap();
    assert_eq!(sorted_names(&conn, &View::Album(album), by_name), ["b", "c"]);
    assert_eq!(all_albums(&conn).unwrap()[0].count, 2);
    let other_album = create_album(&conn, "Other").unwrap().unwrap();
    assert!(!rename_album(&conn, other_album, "best of").unwrap());
    assert!(rename_album(&conn, other_album, "Later").unwrap());
    assert_eq!(marks_of(&conn, &paths[2]).unwrap().unwrap().albums, ["Best of"]);
    delete_album(&conn, album).unwrap();
    assert_eq!(all_albums(&conn).unwrap().len(), 1);
    assert_eq!(pictures_in(&conn, &View::AllPictures, Sort::default()).unwrap().len(), 3); // the pictures stay
}

/// What Undo needs: which pictures went in, their places to put them back in, who had a tag,
/// and a picture back from the trash.
#[test]
fn undo_helpers() {
    let (_temp_dir, conn, paths) = setup_three_pictures("lib-undo");
    let album = create_album(&conn, "Trip").unwrap().unwrap();
    assert_eq!(
        add_to_album_and_list_added(&conn, album, &[paths[0].clone(), paths[1].clone()]).unwrap(),
        &paths[..2]
    );
    assert_eq!(
        add_to_album_and_list_added(&conn, album, &[paths[1].clone(), paths[2].clone()]).unwrap(),
        &paths[2..]
    );
    let memberships = album_memberships(&conn, album, &paths[..2]).unwrap();
    assert_eq!(memberships.len(), 2);
    remove_from_album(&conn, album, &paths[..2]).unwrap();
    assert_eq!(all_albums(&conn).unwrap()[0].count, 1);
    put_back_in_albums(&conn, album, &memberships).unwrap();
    assert_eq!(album_memberships(&conn, album, &paths[..2]).unwrap(), memberships);
    add_tag(&conn, &paths[..1], "Cat").unwrap();
    assert_eq!(pictures_with_tag(&conn, &paths, " Cat ").unwrap(), &paths[..1]);
    mark_missing(&conn, &paths[..1]).unwrap();
    assert_eq!(pictures_in(&conn, &View::AllPictures, Sort::default()).unwrap().len(), 2);
    mark_present(&conn, &paths[..1]).unwrap();
    assert_eq!(pictures_in(&conn, &View::AllPictures, Sort::default()).unwrap().len(), 3);
    assert_eq!(marks_of(&conn, &paths[0]).unwrap().unwrap().tags, ["Cat"]);
}

#[test]
fn marks_follow_a_move_and_survive_the_trash() {
    let (_temp_dir, mut conn, paths) = setup_three_pictures("lib-marks");
    add_tag(&conn, &paths[..1], "Cat").unwrap();
    set_rating(&conn, &paths[..1], 3).unwrap();
    let new_path = paths[0].with_file_name("renamed.png");
    std::fs::rename(&paths[0], &new_path).unwrap();
    record_move(&conn, &paths[0], &new_path).unwrap();
    let marks = marks_of(&conn, &new_path).unwrap().unwrap();
    assert_eq!((marks.rating, marks.tags), (3, vec!["Cat".to_string()]));
    assert!(!scan(&mut conn, true).unwrap().has_changes()); // the scan agrees

    // Into the trash and back.
    let contents = std::fs::read(&new_path).unwrap();
    std::fs::remove_file(&new_path).unwrap();
    mark_missing(&conn, std::slice::from_ref(&new_path)).unwrap();
    assert_eq!(pictures_in(&conn, &View::AllPictures, Sort::default()).unwrap().len(), 2);
    std::fs::write(&new_path, contents).unwrap();
    scan(&mut conn, true).unwrap();
    assert_eq!(marks_of(&conn, &new_path).unwrap().unwrap().tags, ["Cat"]);
}

/// Quick edits belong to the picture: they follow a move and go when it is forgotten.
#[test]
fn edits_follow_their_picture() {
    let (_temp_dir, conn, paths) = setup_three_pictures("lib-edits");
    let edits_with = |svg: &str| SavedEdits { svg: svg.into(), fingerprint: "f".into() };
    assert_eq!(edits_of(&conn, &paths[0]).unwrap(), None);
    assert!(set_edits(&conn, &paths[0], Some(&edits_with("<svg/>"))).unwrap());
    assert!(set_edits(&conn, &paths[0], Some(&edits_with("<svg></svg>"))).unwrap());
    let new_path = paths[0].with_file_name("z.png");
    record_move(&conn, &paths[0], &new_path).unwrap();
    assert_eq!(edits_of(&conn, &new_path).unwrap(), Some(edits_with("<svg></svg>")));
    assert_eq!(edits_of(&conn, &paths[1]).unwrap(), None);
    assert!(set_edits(&conn, &new_path, None).unwrap());
    assert_eq!(edits_of(&conn, &new_path).unwrap(), None);
    assert!(!set_edits(&conn, Path::new("/not/there.png"), Some(&edits_with("<svg/>"))).unwrap());
    set_edits(&conn, &paths[1], Some(&edits_with("<svg/>"))).unwrap();
    conn.execute("DELETE FROM pictures", []).unwrap();
    let edits_left: i64 = conn.query_row("SELECT COUNT(*) FROM edits", [], |row| row.get(0)).unwrap();
    assert_eq!(edits_left, 0);
}

#[test]
fn dates_by_year_and_month() {
    let (_temp_dir, conn, paths) = setup_three_pictures("lib-dates");
    let unix_time = |year, month| glib::DateTime::from_local(year, month, 15, 12, 0, 0.0).unwrap().to_unix();
    conn.execute(
        "UPDATE pictures SET taken = ?2 WHERE path = ?1",
        params![paths[0].to_string_lossy(), unix_time(2023, 7)],
    )
    .unwrap();
    conn.execute(
        "UPDATE pictures SET taken = ?2 WHERE path = ?1",
        params![paths[1].to_string_lossy(), unix_time(2023, 2)],
    )
    .unwrap();
    conn.execute(
        "UPDATE pictures SET taken = ?2 WHERE path = ?1",
        params![paths[2].to_string_lossy(), unix_time(2021, 7)],
    )
    .unwrap();
    assert_eq!(years_and_months(&conn).unwrap(), [(2023, vec![(7, 1), (2, 1)]), (2021, vec![(7, 1)])]);
    assert_eq!(view_names(&conn, &View::Year(2023)), ["a", "b"]);
    assert_eq!(view_names(&conn, &View::Month(2021, 7)), ["c"]);
}

#[test]
fn sorting() {
    let (_temp_dir, mut conn, root) = setup("lib-sort");
    let unix_time = |year, month| glib::DateTime::from_local(year, month, 15, 12, 0, 0.0).unwrap().to_unix();
    // name, taken, rating, added
    let pictures = [
        ("IMG_10", unix_time(2023, 7), 3, 3),
        ("img_2", unix_time(2021, 7), 5, 1),
        ("b", unix_time(2023, 2), 3, 2),
    ];
    for (i, (name, ..)) in pictures.iter().enumerate() {
        save_picture(&root.join(format!("{name}.png")), i as u8);
    }
    scan(&mut conn, false).unwrap();
    for (name, taken, rating, added) in pictures {
        conn.execute(
            "UPDATE pictures SET taken = ?2, rating = ?3, added = ?4 WHERE path = ?1",
            params![root.join(format!("{name}.png")).to_string_lossy(), taken, rating, added],
        )
        .unwrap();
    }
    let names_sorted = |by, is_reversed| sorted_names(&conn, &View::AllPictures, Sort { by, is_reversed });
    assert_eq!(names_sorted(SortBy::Taken, false), ["IMG_10", "b", "img_2"]);
    assert_eq!(names_sorted(SortBy::Taken, true), ["img_2", "b", "IMG_10"]);
    assert_eq!(names_sorted(SortBy::Name, false), ["b", "img_2", "IMG_10"]); // 2 before 10, any case
    assert_eq!(names_sorted(SortBy::Name, true), ["IMG_10", "img_2", "b"]);
    assert_eq!(names_sorted(SortBy::Rating, false), ["img_2", "IMG_10", "b"]); // newest first in a rating
    assert_eq!(names_sorted(SortBy::Rating, true), ["b", "IMG_10", "img_2"]);
    assert_eq!(names_sorted(SortBy::Added, false), ["IMG_10", "b", "img_2"]);
    assert_eq!(names_sorted(SortBy::Added, true), ["img_2", "b", "IMG_10"]);
    // Equal dates: by path, and turned round with the rest.
    conn.execute("UPDATE pictures SET taken = 0", []).unwrap();
    assert_eq!(names_sorted(SortBy::Taken, false), ["IMG_10", "b", "img_2"]);
    assert_eq!(names_sorted(SortBy::Taken, true), ["img_2", "b", "IMG_10"]);
    for by in SortBy::ALL {
        assert_eq!(SortBy::from_key(by.key()), Some(by));
        // The first few: the start of the whole list, every way round.
        for is_reversed in [false, true] {
            let sort = Sort { by, is_reversed };
            let all_pictures = pictures_in(&conn, &View::AllPictures, sort).unwrap();
            assert_eq!(
                first_pictures_in(&conn, &View::AllPictures, sort, Some(2)).unwrap(),
                all_pictures[..2],
                "{by:?} {is_reversed}"
            );
        }
    }
}

#[test]
fn export_and_import_into_another_library() {
    let (temp_dir, mut conn, root) = setup("lib-transfer");
    save_picture(&root.join("a.png"), 1);
    save_picture(&root.join("b.png"), 2);
    save_picture(&root.join("c.png"), 3);
    scan(&mut conn, false).unwrap();
    let path_to = |name: &str| root.join(name);
    set_rating(&conn, &[path_to("a.png")], 4).unwrap();
    set_favourite(&conn, &[path_to("b.png")], true).unwrap();
    add_tag(&conn, &[path_to("a.png"), path_to("b.png")], "Cat").unwrap();
    let album = create_album(&conn, "Best of").unwrap().unwrap();
    add_to_album(&conn, album, &[path_to("c.png"), path_to("a.png")]).unwrap();
    create_album(&conn, "Empty").unwrap();
    let file = temp_dir.path().join("marks.toml");
    let exported = transfer::export(&conn, &file).unwrap();
    assert_eq!(exported, transfer::ExportCounts { pictures: 3, albums: 2 });
    let text = std::fs::read_to_string(&file).unwrap();
    for name in ["apertiph_export = ", "exported = ", "[[picture]]", "[[album]]"] {
        assert!(text.contains(name), "exports made before must be read: {name}");
    }
    assert!(text.contains("tags = [\"Cat\"]") && text.contains("name = \"Best of\""), "{text}");

    // Another library over the same folder, where b.png was renamed meanwhile.
    std::fs::rename(path_to("b.png"), path_to("b2.png")).unwrap();
    let mut other_conn = open(&temp_dir.path().join("other/library.db")).unwrap();
    add_root(&other_conn, &root).unwrap();
    scan(&mut other_conn, false).unwrap();
    let imported = transfer::import(&mut other_conn, &file).unwrap();
    assert_eq!(
        imported,
        transfer::ImportCounts { found: 3, moved: 1, missing: 0, albums_made: 2, kept_edits: 0 }
    );
    let marks_in = |conn: &Connection, name: &str| marks_of(conn, &path_to(name)).unwrap().unwrap();
    assert_eq!(
        marks_in(&other_conn, "a.png"),
        Marks {
            rating: 4,
            is_favourite: false,
            tags: vec!["Cat".into()],
            albums: vec!["Best of".into()],
            is_outside: false
        }
    );
    assert_eq!(
        marks_in(&other_conn, "b2.png"),
        Marks { rating: 0, is_favourite: true, tags: vec!["Cat".into()], albums: vec![], is_outside: false }
    );
    // The album's order came along: c, then a.
    let order: Vec<String> = other_conn
        .prepare("SELECT p.path FROM album_pictures ap JOIN pictures p ON p.id = ap.picture JOIN albums al ON al.id = ap.album WHERE al.name = 'Best of' ORDER BY ap.position")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(|path| path.unwrap())
        .collect();
    assert_eq!(order, [path_to("c.png").to_string_lossy(), path_to("a.png").to_string_lossy()]);
    // Importing again changes nothing more.
    let imported_again = transfer::import(&mut other_conn, &file).unwrap();
    assert_eq!(imported_again.albums_made, 0);
    assert_eq!(marks_in(&other_conn, "a.png").tags, vec!["Cat".to_string()]);

    // Not an export.
    std::fs::write(temp_dir.path().join("x.toml"), "hello = 1").unwrap();
    assert!(transfer::import(&mut other_conn, &temp_dir.path().join("x.toml")).is_err());
}

/// What Apertiph falls back to when the library file can't be opened: an empty library in memory.
#[test]
fn library_in_memory_works() {
    let conn = TABLES.open_in_memory().unwrap();
    assert!(roots(&conn).unwrap().is_empty());
    assert_eq!(create_album(&conn, "Trip").unwrap(), Some(1));
}

/// Trash b, then rename a to b: a keeps its marks, and b its own, should it come back.
#[test]
fn a_new_name_brings_no_marks_of_the_picture_that_had_it() {
    let (_temp_dir, mut conn, paths) = setup_three_pictures("lib-name-taken");
    set_rating(&conn, &paths[..1], 2).unwrap();
    set_rating(&conn, &paths[1..2], 5).unwrap();
    add_tag(&conn, &paths[1..2], "Cat").unwrap();
    let trashed_contents = std::fs::read(&paths[1]).unwrap();
    std::fs::remove_file(&paths[1]).unwrap();
    mark_missing(&conn, &paths[1..2]).unwrap();
    std::fs::rename(&paths[0], &paths[1]).unwrap();
    record_move(&conn, &paths[0], &paths[1]).unwrap();
    scan(&mut conn, true).unwrap();
    let marks = marks_of(&conn, &paths[1]).unwrap().unwrap();
    assert_eq!((marks.rating, marks.tags.len()), (2, 0));
    // The trashed one, back under another name.
    let back_path = paths[1].with_file_name("back.png");
    std::fs::write(&back_path, trashed_contents).unwrap();
    scan(&mut conn, true).unwrap();
    let marks = marks_of(&conn, &back_path).unwrap().unwrap();
    assert_eq!((marks.rating, marks.tags), (5, vec!["Cat".to_string()]));
}

/// A download with the name of a picture trashed before has no marks; one that a program saved
/// by deleting it first keeps them.
#[test]
fn only_the_same_picture_gets_its_marks_back() {
    let (_temp_dir, mut conn, paths) = setup_three_pictures("lib-same-name");
    set_rating(&conn, &paths, 5).unwrap();
    std::fs::remove_file(&paths[0]).unwrap();
    std::fs::remove_file(&paths[1]).unwrap();
    scan(&mut conn, true).unwrap();
    conn.execute(
        "UPDATE pictures SET missing_since = missing_since - 3600 WHERE path = ?1",
        [paths[0].to_string_lossy()],
    )
    .unwrap();
    for path in &paths[..2] {
        RgbaImage::from_pixel(30, 30, Rgba([9, 9, 9, 255])).save(path).unwrap();
    }
    scan(&mut conn, true).unwrap();
    let rating_of = |path: &Path| marks_of(&conn, path).unwrap().unwrap().rating;
    assert_eq!((rating_of(&paths[0]), rating_of(&paths[1]), rating_of(&paths[2])), (0, 5, 5));
}

/// A new picture with the name of one that Apertiph has just put in the trash has none of its marks.
#[test]
fn a_picture_trashed_in_apertiph_isnt_rewritten() {
    let (_temp_dir, mut conn, paths) = setup_three_pictures("lib-trashed-name");
    set_rating(&conn, &paths[..1], 5).unwrap();
    std::fs::remove_file(&paths[0]).unwrap();
    mark_missing(&conn, &paths[..1]).unwrap();
    save_picture(&paths[0], 50);
    scan(&mut conn, true).unwrap();
    assert_eq!(marks_of(&conn, &paths[0]).unwrap().unwrap(), Marks::default());
}

/// Outside Apertiph, a marked picture gets the name of another marked one, just deleted: it keeps its
/// own marks. One without marks is taken for the other, saved again by way of a second file.
#[test]
fn a_marked_picture_keeps_its_marks_under_anothers_name() {
    for (rating, expected) in [(2, 2), (0, 5)] {
        let (_temp_dir, mut conn, paths) = setup_three_pictures("lib-others-name");
        set_rating(&conn, &paths[..1], rating).unwrap();
        set_rating(&conn, &paths[1..2], 5).unwrap();
        std::fs::remove_file(&paths[1]).unwrap();
        scan(&mut conn, true).unwrap();
        std::fs::rename(&paths[0], &paths[1]).unwrap();
        scan(&mut conn, true).unwrap();
        assert_eq!(marks_of(&conn, &paths[1]).unwrap().unwrap().rating, expected);
    }
}

/// Of two pictures the same, both gone, the one with marks is found again, though the other went
/// last.
#[test]
fn a_record_with_marks_goes_before_one_without() {
    for marked_first in [true, false] {
        let (_temp_dir, mut conn, paths) = setup_three_pictures("lib-marked-first");
        let contents = std::fs::read(&paths[0]).unwrap();
        std::fs::write(&paths[1], &contents).unwrap();
        scan(&mut conn, true).unwrap();
        let (marked, unmarked) = if marked_first { (&paths[0], &paths[1]) } else { (&paths[1], &paths[0]) };
        set_favourite(&conn, std::slice::from_ref(marked), true).unwrap();
        for path_to_remove in [marked, unmarked] {
            conn.execute("UPDATE pictures SET missing_since = missing_since - 100", []).unwrap();
            std::fs::remove_file(path_to_remove).unwrap();
            scan(&mut conn, true).unwrap();
        }
        let found_path = paths[0].with_file_name("found.png");
        std::fs::write(&found_path, &contents).unwrap();
        scan(&mut conn, true).unwrap();
        assert!(marks_of(&conn, &found_path).unwrap().unwrap().is_favourite, "{marked_first}");
    }
}

/// A copy of a picture whose disk is away gets its marks, and so does the picture when it is back:
/// a folder of the library unplugged (empty, not there, or a link that leads nowhere), or taken out of it.
#[test]
fn a_copy_leaves_the_marks_of_a_picture_that_is_away() {
    for case in ["empty", "gone", "sub-folder", "link", "taken out"] {
        let (temp_dir, mut conn, root) = setup("lib-copy-while-away");
        let (disk, away) = (root.join("disk"), temp_dir.path().join("away"));
        let original = disk.join("2024/a.png");
        save_picture(&original, 1);
        save_picture(&root.join("other.png"), 2);
        if ["gone", "link"].contains(&case) {
            add_root(&conn, &disk).unwrap(); // (a scan follows links only for the library's folders)
        }
        if case == "link" {
            std::fs::rename(&disk, temp_dir.path().join("mounted")).unwrap();
            std::os::unix::fs::symlink(temp_dir.path().join("mounted"), &disk).unwrap();
        }
        scan(&mut conn, true).unwrap();
        let originals = std::slice::from_ref(&original);
        set_rating(&conn, originals, 4).unwrap();
        set_favourite(&conn, originals, true).unwrap();
        add_tag(&conn, originals, "Cat").unwrap();
        // (Out of the library, one in an album stays an entry: it isn't away.)
        if case != "taken out" {
            let album = create_album(&conn, "Trip").unwrap().unwrap();
            add_to_album(&conn, album, originals).unwrap();
        }
        let marks_before = marks_of(&conn, &original).unwrap().unwrap();
        let bytes = std::fs::read(&original).unwrap();
        let elsewhere = temp_dir.path().join("Elsewhere");
        match case {
            "empty" => {
                std::fs::rename(&disk, &away).unwrap();
                std::fs::create_dir(&disk).unwrap();
            }
            "gone" | "sub-folder" => std::fs::rename(&disk, &away).unwrap(),
            "link" => std::fs::rename(temp_dir.path().join("mounted"), &away).unwrap(),
            _ => {
                std::fs::create_dir(&elsewhere).unwrap();
                add_root(&conn, &elsewhere).unwrap();
                remove_root(&conn, &root).unwrap();
                remove_root(&conn, &disk).unwrap();
            }
        }
        scan(&mut conn, true).unwrap();
        let copy = if case == "taken out" { elsewhere.join("copy.png") } else { root.join("copy.png") };
        std::fs::write(&copy, bytes).unwrap();
        scan(&mut conn, true).unwrap();
        assert_eq!(marks_of(&conn, &copy).unwrap().unwrap(), marks_before, "the copy: {case}");
        match case {
            "empty" => {
                std::fs::remove_dir(&disk).unwrap();
                std::fs::rename(&away, &disk).unwrap();
            }
            "gone" | "sub-folder" => std::fs::rename(&away, &disk).unwrap(),
            "link" => std::fs::rename(&away, temp_dir.path().join("mounted")).unwrap(),
            _ => add_root(&conn, &root).unwrap(),
        }
        scan(&mut conn, true).unwrap();
        assert!(is_in_library(&conn, &original).unwrap() && is_in_library(&conn, &copy).unwrap(), "{case}");
        assert_eq!(marks_of(&conn, &original).unwrap().unwrap(), marks_before, "the original: {case}");
    }
}

/// A folder renamed outside Apertiph, twice: its pictures have the marks they had last, also two that
/// are the same.
#[test]
fn a_renamed_folder_keeps_the_last_marks() {
    let (_temp_dir, mut conn, root) = setup("lib-folder-renamed");
    let folders = ["one", "two", "three"].map(|name| root.join(name));
    save_picture(&root.join("other.png"), 9);
    for name in ["a.png", "twin.png"] {
        save_picture(&folders[0].join(name), 1);
    }
    scan(&mut conn, true).unwrap();
    let ratings = |conn: &Connection, folder: &Path| {
        ["a.png", "twin.png"].map(|name| marks_of(conn, &folder.join(name)).unwrap().unwrap().rating)
    };
    set_rating(&conn, &[folders[0].join("a.png")], 4).unwrap();
    std::fs::rename(&folders[0], &folders[1]).unwrap();
    scan(&mut conn, true).unwrap();
    assert_eq!(ratings(&conn, &folders[1]), [4, 0]);
    set_rating(&conn, &[folders[1].join("a.png")], 0).unwrap();
    set_rating(&conn, &[folders[1].join("twin.png")], 2).unwrap();
    std::fs::rename(&folders[1], &folders[2]).unwrap();
    scan(&mut conn, true).unwrap();
    assert_eq!(ratings(&conn, &folders[2]), [0, 2]);
}

/// A picture that can't be read (of another user, on a bad cable) is in the library once it can:
/// its folder, whose date is the same then, is looked into again.
#[test]
fn an_unreadable_picture_is_tried_again() {
    use std::os::unix::fs::PermissionsExt;
    let (_temp_dir, mut conn, paths) = setup_three_pictures("lib-unreadable");
    let new_picture = paths[0].with_file_name("new.png");
    save_picture(&new_picture, 77);
    let set_mode =
        |mode| std::fs::set_permissions(&new_picture, std::fs::Permissions::from_mode(mode)).unwrap();
    set_mode(0o000);
    if std::fs::File::open(&new_picture).is_ok() {
        return; // root reads everything
    }
    assert_eq!(scan(&mut conn, true).unwrap(), ScanReport::default());
    set_mode(0o644);
    assert_eq!(scan(&mut conn, false).unwrap().added, 1);
    assert!(!scan(&mut conn, false).unwrap().has_changes());
}

/// A picture saved anew between being read and being written to the library: the next scan has it as
/// it is, though the folder's date says that nothing changed.
#[test]
fn a_picture_that_changes_during_a_scan_is_read_again() {
    let (temp_dir, mut conn, paths) = setup_three_pictures("lib-changing");
    let library_file = temp_dir.path().join("lib/library.db");
    let new_picture = paths[0].with_file_name("new.png");
    save_picture(&new_picture, 90);
    // The scan reads the picture, then waits for the library.
    let lock = hold_lock_for(&library_file, 900);
    let scan_thread = {
        let library_file = library_file.clone();
        std::thread::spawn(move || scan_with(&open(&library_file).unwrap(), true, &HashSet::new()).unwrap())
    };
    std::thread::sleep(std::time::Duration::from_millis(500));
    RgbaImage::from_pixel(40, 40, Rgba([1, 2, 3, 255])).save(&new_picture).unwrap();
    lock.join().unwrap();
    assert_eq!(scan_thread.join().unwrap(), ScanReport::default());
    assert_eq!(scan(&mut conn, false).unwrap().added, 1);
    let known_fingerprint: String = conn
        .query_row(
            "SELECT fingerprint FROM pictures WHERE path = ?1",
            [new_picture.to_string_lossy()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        known_fingerprint,
        fingerprint(&new_picture, std::fs::metadata(&new_picture).unwrap().len()).unwrap()
    );
}

/// Unplugged for longer than anything is kept: with the disk back, the pictures show again with
/// all that only the library knows. The same for a folder taken out of the library and added again.
#[test]
fn an_unplugged_disk_costs_nothing() {
    let (temp_dir, mut conn, root) = setup("lib-unplugged");
    // Each has only one kind of mark: any one is enough to be kept.
    let paths =
        ["rated.png", "2024/favourite.png", "2024/tagged.png", "2024/album.png"].map(|name| root.join(name));
    for (i, path) in paths.iter().enumerate() {
        save_picture(path, i as u8);
    }
    scan(&mut conn, false).unwrap();
    let album = create_album(&conn, "Trip").unwrap().unwrap();
    set_rating(&conn, &paths[..1], 4).unwrap();
    set_favourite(&conn, &paths[1..2], true).unwrap();
    add_tag(&conn, &paths[2..3], "Cat").unwrap();
    add_to_album(&conn, album, &paths[3..]).unwrap();
    let marks_before: Vec<_> = paths.iter().map(|path| marks_of(&conn, path).unwrap()).collect();
    let let_months_pass = |conn: &mut Connection, still_shown: &[&str]| {
        scan(conn, true).unwrap(); // (all of it happens within a second here)
        assert_eq!(picture_names(conn, None), still_shown, "not shown while they are away");
        conn.execute("UPDATE pictures SET missing_since = missing_since - ?1", [KEEP_MISSING_SECS * 12])
            .unwrap();
        scan(conn, true).unwrap();
    };
    let check_all_are_back = |conn: &mut Connection| {
        scan(conn, true).unwrap();
        assert_eq!(picture_names(conn, None), ["album.png", "favourite.png", "rated.png", "tagged.png"]);
        assert_eq!(paths.iter().map(|path| marks_of(conn, path).unwrap()).collect::<Vec<_>>(), marks_before);
        assert_eq!(folder_tree(conn).unwrap()[0].total_count(), 4);
    };
    let away = temp_dir.path().join("away");
    // The folder is gone with its disk; then it is there, but empty (where a disk is mounted).
    for is_empty in [false, true] {
        std::fs::rename(&root, &away).unwrap();
        if is_empty {
            std::fs::create_dir(&root).unwrap();
        }
        let_months_pass(&mut conn, &[]);
        if is_empty {
            std::fs::remove_dir(&root).unwrap();
        }
        std::fs::rename(&away, &root).unwrap();
        check_all_are_back(&mut conn);
    }
    remove_root(&conn, &root).unwrap();
    // The one in an album lies outside the library's folders now.
    let_months_pass(&mut conn, &["album.png"]);
    add_root(&conn, &root).unwrap();
    check_all_are_back(&mut conn);
}

/// Locks the library from another connection for a while.
fn hold_lock_for(library_file: &Path, ms: u64) -> std::thread::JoinHandle<()> {
    let (locked_sender, locked_receiver) = std::sync::mpsc::channel();
    let other_conn = open(library_file).unwrap();
    let thread = std::thread::spawn(move || {
        other_conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        locked_sender.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(ms));
        other_conn.execute_batch("COMMIT").unwrap();
    });
    locked_receiver.recv().unwrap();
    thread
}

/// While something else writes (a scan, an import): every change waits its turn and none fails,
/// and the window can open the library and read from it at once.
#[test]
fn changes_wait_for_the_lock_and_reading_never_does() {
    let (temp_dir, mut conn, paths) = setup_three_pictures("lib-lock");
    let library_file = temp_dir.path().join("lib/library.db");
    let album = create_album(&conn, "Trip").unwrap().unwrap();
    type Change<'a> = &'a dyn Fn(&Connection) -> rusqlite::Result<()>;
    let changes: [(&str, Change); 7] = [
        ("rating", &|conn| set_rating(conn, &paths, 3).map(drop)),
        ("tag", &|conn| add_tag(conn, &paths, "Cat").map(drop)),
        ("album", &|conn| add_to_album(conn, album, &paths).map(drop)),
        ("back in the album", &|conn| {
            put_back_in_albums(
                conn,
                album,
                &[AlbumMembership { album, path: paths[0].clone(), position: 1, stands_in_for: None }],
            )
        }),
        ("moved", &|conn| record_move(conn, &paths[0], &paths[0])),
        ("missing", &|conn| mark_missing(conn, &paths).and_then(|()| mark_present(conn, &paths))),
        ("folder", &|conn| remove_root(conn, Path::new("/nowhere"))),
    ];
    for (name, change) in changes {
        let lock = hold_lock_for(&library_file, 150);
        change(&conn).unwrap_or_else(|e| panic!("{name}: {e}"));
        lock.join().unwrap();
    }
    save_picture(&paths[0].with_file_name("new.png"), 40);
    let lock = hold_lock_for(&library_file, 150);
    assert_eq!(scan(&mut conn, true).unwrap().added, 1);
    lock.join().unwrap();

    let lock = hold_lock_for(&library_file, 1500);
    let start = std::time::Instant::now();
    let window_conn = TABLES.open_to_read(&library_file).unwrap();
    assert_eq!(pictures_in(&window_conn, &View::AllPictures, Sort::default()).unwrap().len(), 4);
    assert!(set_rating(&window_conn, &paths, 1).is_err(), "the window's connection only reads");
    assert!(start.elapsed().as_millis() < 1000, "{} ms", start.elapsed().as_millis());
    lock.join().unwrap();
}

#[test]
fn the_writer_makes_changes_in_order() {
    let (temp_dir, conn, paths) = setup_three_pictures("lib-writer");
    let writer = Writer::start(&TABLES, temp_dir.path().join("lib/library.db"));
    glib::MainContext::new().block_on(async {
        for rating in [1, 5, 2] {
            let paths = paths.clone();
            assert_eq!(writer.run(move |conn| set_rating(conn, &paths, rating)).await.unwrap(), 3);
        }
    });
    assert_eq!(marks_of(&conn, &paths[0]).unwrap().unwrap().rating, 2);
    // A library that can't be opened: the change fails, and the next one tries again.
    let library_file = temp_dir.path().join("other");
    std::fs::create_dir(&library_file).unwrap();
    let writer = Writer::start(&TABLES, library_file.clone());
    let make_album = |name| writer.run(move |conn| create_album(conn, name));
    glib::MainContext::new().block_on(async {
        assert!(make_album("A").await.is_err());
        std::fs::remove_dir(&library_file).unwrap();
        assert_eq!(make_album("B").await.unwrap(), Some(1));
    });
}

/// Apertiph renames a picture while a scan is going on, and the scan sees the new name first.
#[test]
fn a_scan_that_sees_a_rename_first_keeps_the_marks() {
    let (_temp_dir, mut conn, paths) = setup_three_pictures("lib-rename-race");
    set_rating(&conn, &paths[..1], 4).unwrap();
    let new_path = paths[0].with_file_name("z.png");
    std::fs::rename(&paths[0], &new_path).unwrap();
    scan(&mut conn, true).unwrap();
    record_move(&conn, &paths[0], &new_path).unwrap();
    assert_eq!(marks_of(&conn, &new_path).unwrap().unwrap().rating, 4);
    assert!(is_in_library(&conn, &new_path).unwrap());
}

/// A library as version 6 made it, from a file in `tests/`: it is upgraded without losing anything, and a
/// scan of its folders then changes nothing in it.
#[test]
fn a_library_of_version_6_loses_nothing() {
    let temp_dir = TempDir::new("lib-version-6");
    let library_file = temp_dir.path().join("library.db");
    let temp_dir_text = temp_dir.path().to_string_lossy();
    Connection::open(&library_file)
        .unwrap()
        .execute_batch(&include_str!("../../../tests/library-version-6.sql").replace("@DIR@", &temp_dir_text))
        .unwrap();
    let root = temp_dir.path().join("Pictures");
    for (name, seed) in [("a.png", 1), ("2024/b.png", 2), ("c.png", 4)] {
        save_picture(&root.join(name), seed);
    }
    // Everything in it, as text.
    let all_rows = |conn: &Connection| -> Vec<String> {
        let tables =
            ["albums", "album_pictures", "folders", "pictures", "picture_tags", "places", "roots", "tags"];
        let rows = tables.iter().flat_map(|table| {
            let mut statement = conn
                .prepare(&format!("SELECT * FROM {table} ORDER BY 1, 2"))
                .or_else(|_| conn.prepare(&format!("SELECT * FROM {table}")))
                .unwrap();
            let column_count = statement.column_count();
            let read_row = |row: &rusqlite::Row| {
                (0..column_count)
                    .map(|i| row.get::<_, rusqlite::types::Value>(i).map(|value| format!("{value:?}")))
                    .collect::<Result<Vec<_>, _>>()
            };
            statement
                .query_map([], read_row)
                .unwrap()
                .map(|row| format!("{table}: {}", row.unwrap().join(", ")))
                .collect::<Vec<_>>()
        });
        rows.collect()
    };
    // The dates the library knows them by.
    let file_date = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_798_160_433);
    for name in ["a.png", "2024/b.png", "c.png", "2024", "."] {
        std::fs::File::open(root.join(name)).unwrap().set_modified(file_date).unwrap();
    }
    let rows_before = all_rows(&Connection::open(&library_file).unwrap());
    assert!(rows_before.len() > 15);
    let conn = open(&library_file).unwrap();
    // The library as it was is kept.
    let backups = backup::list(&library_file);
    assert!(backups.len() == 1 && backups[0].why == backup::Why::BeforeUpgrade, "{backups:?}");
    let backup_conn = Connection::open(&backups[0].path).unwrap();
    assert_eq!(all_rows(&backup_conn), rows_before);
    assert_eq!(backup_conn.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).unwrap(), 6);
    // All of it is there, but for the folder that an album's pictures were copied to.
    let folder_column = format!(", Text(\"{temp_dir_text}/Pictures\")");
    let new_columns = ", Integer(0), Integer(0)"; // not outside, not in the trash
    let expected_rows: Vec<String> = rows_before
        .iter()
        .map(|row| match row.split_once(':').unwrap().0 {
            "albums" => format!("{}, Null", row.strip_suffix(&folder_column).unwrap()), // in no other
            "pictures" => format!("{row}{new_columns}"),
            "album_pictures" => format!("{row}, Null"), // it stands in for none
            _ => row.clone(),
        })
        .collect();
    assert_eq!(all_rows(&conn), expected_rows);
    // The one that was gone shows in its album, as missing.
    let trip = album_named(&conn, "Trip").unwrap().unwrap();
    let shown = pictures_in(&conn, &View::Album(trip.id), Sort::default()).unwrap();
    assert_eq!((trip.count, shown.iter().filter(|picture| picture.is_missing).count()), (3, 1));
    for is_full in [false, true] {
        assert_eq!(scan_with(&conn, is_full, &HashSet::new()).unwrap(), ScanReport::default());
    }
    assert_eq!(all_rows(&conn), expected_rows);
    // And its marks are where they were.
    let marks = marks_of(&conn, &root.join("a.png")).unwrap().unwrap();
    assert_eq!(
        (marks.rating, marks.tags, marks.albums),
        (4, vec!["Summer".to_string()], vec!["Trip".to_string()])
    );
    save_picture(&root.join("2024/back.png"), 3); // the one that was gone
    scan_with(&conn, true, &HashSet::new()).unwrap();
    assert_eq!(marks_of(&conn, &root.join("2024/back.png")).unwrap().unwrap().rating, 4);
}

/// Apertiph moves a picture that a scan has just looked at and is waiting to write: it isn't there twice.
#[test]
fn a_picture_moved_while_a_scan_waits_is_there_once() {
    let (temp_dir, conn, paths) = setup_three_pictures("lib-moved-meanwhile");
    let library_file = temp_dir.path().join("lib/library.db");
    RgbaImage::from_pixel(30, 30, Rgba([7, 8, 9, 255])).save(&paths[0]).unwrap(); // changed
    let (other_conn, new_path) = (open(&library_file).unwrap(), paths[0].with_file_name("moved.png"));
    other_conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    let scan_thread = std::thread::spawn(move || scan_with(&conn, true, &HashSet::new()).unwrap());
    std::thread::sleep(std::time::Duration::from_millis(500));
    std::fs::rename(&paths[0], &new_path).unwrap();
    other_conn
        .execute(
            "UPDATE pictures SET path = ?2 WHERE path = ?1",
            params![path_as_text(&paths[0]), path_as_text(&new_path)],
        )
        .unwrap();
    other_conn.execute_batch("COMMIT").unwrap();
    assert!(!scan_thread.join().unwrap().has_changes());
    let picture_count: i64 =
        other_conn.query_row("SELECT COUNT(*) FROM pictures", [], |row| row.get(0)).unwrap();
    assert_eq!(picture_count, 3);
}

/// What couldn't be written isn't said to be in the library: the next scan has it.
#[test]
fn a_failed_scan_tells_only_what_was_kept() {
    let (_temp_dir, conn, paths) = setup_three_pictures("lib-failed-scan");
    save_picture(&paths[0].with_file_name("new.png"), 41);
    conn.execute_batch(
        "CREATE TRIGGER broken BEFORE UPDATE ON folders BEGIN SELECT RAISE(ABORT, 'broken'); END",
    )
    .unwrap();
    let mut report = ScanReport::default();
    assert!(scan_into_report(&conn, true, &HashSet::new(), &mut report).is_err());
    assert_eq!(report, ScanReport::default());
    conn.execute_batch("DROP TRIGGER broken").unwrap();
    assert_eq!(scan_with(&conn, true, &HashSet::new()).unwrap().added, 1);
}

/// A picture that isn't in the library can't be tagged, and leaves no tag without pictures behind.
#[test]
fn a_tag_that_no_picture_got_isnt_kept() {
    let conn = TABLES.open_in_memory().unwrap();
    assert_eq!(add_tag(&conn, &["/nowhere.png".into()], "Cat").unwrap(), 0);
    assert_eq!(all_tags(&conn).unwrap(), []);
}
