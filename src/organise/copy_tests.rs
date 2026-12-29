//! Tests that pictures sent with Send To… or exported have their edits. They need a window (see
//! `testutil::in_a_window`).

use std::time::Duration;

use super::*;
use crate::editor::window_tests::open_editor;
use crate::testutil::{TempDir, in_a_window};
use apertiph_core::edits::{Colour, Cover, Edits, Item, PixelRect, Rect};
use apertiph_core::library::SavedEdits;

const COVER_COLOUR: image::Rgb<u8> = image::Rgb([0, 0, 0]);

/// Saves edits for the picture: cropped to 60 × 40 at (30, 20), with the first ten columns of that covered.
async fn save_test_edits(organiser: &Rc<Organiser>, path: &Path) {
    let mut edits = Edits::new((300, 200));
    edits.crop = Some(PixelRect { x: 30, y: 20, w: 60, h: 40 });
    let area = Rect { x: 0.0, y: 0.0, w: 40.0, h: 200.0 };
    edits.items = vec![Item::HiddenArea { area, cover: Cover::Solid(Colour::BLACK) }];
    let saved_edits = SavedEdits { svg: edits.to_svg(None), fingerprint: library::fingerprint_now(path) };
    organiser.save_edits(path, Some(saved_edits), |is_saved| assert!(is_saved));
    organiser.wait_until_idle().await;
}

#[track_caller]
fn assert_edited(copy: &Path, scale: u32) {
    let image = image::open(copy).unwrap().into_rgb8();
    assert_eq!(image.dimensions(), (60 * scale, 40 * scale), "{}", copy.display());
    assert!(
        (0..8).all(|x| image.get_pixel(x, 10).0.iter().all(|channel| *channel < 12)),
        "{}",
        copy.display()
    );
    assert_ne!(*image.get_pixel(20, 10), COVER_COLOUR);
}

async fn wait_until(condition: impl Fn() -> bool) {
    for _ in 0..200 {
        if condition() {
            return;
        }
        glib::timeout_future(Duration::from_millis(50)).await;
    }
    panic!("it doesn't come");
}

/// The files that the share command was given last. Removes the list, so that the next call can be seen.
fn take_sent_files(sent_list: &Path) -> Vec<PathBuf> {
    let uris = std::fs::read_to_string(sent_list).unwrap_or_default();
    let _ = std::fs::remove_file(sent_list);
    uris.lines().map(|uri| glib::filename_from_uri(uri).unwrap().0).collect()
}

/// Sets a share command that writes the URIs it is given to a file. Returns the path of that file.
fn set_test_share_command(folder: &Path) -> PathBuf {
    let sent_list = folder.join("sent");
    let config_folder = glib::user_config_dir().join("apertiph");
    std::fs::create_dir_all(&config_folder).unwrap();
    let settings_text = format!(
        "share-command = [\"sh\", \"-c\", \"printf %s \\\"$1\\\" >{0}.new && mv {0}.new {0}\", \"-\", \"{{uris}}\"]",
        sent_list.display()
    );
    std::fs::write(config_folder.join("settings.toml"), settings_text).unwrap();
    sent_list
}

#[test]
fn window_organise_send_and_export_with_the_edits() {
    let temp_dir = TempDir::new("send");
    let folder = temp_dir.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let (pictures_folder, export_folder) = (folder.join("in"), folder.join("out"));
        std::fs::create_dir_all(&pictures_folder).unwrap();
        let (editor, path) = open_editor(app, &pictures_folder, (300, 200)).await;
        let organiser = &editor.organiser;
        let sent_list = set_test_share_command(&folder);
        let other_picture = pictures_folder.join("other.bmp");
        image::RgbImage::new(300, 200).save(&other_picture).unwrap();
        library::scan(&mut library::open(&library::default_path()).unwrap(), true).unwrap();
        let original_bytes = std::fs::read(&path).unwrap();

        // Without edits, the files themselves.
        organiser.send_pictures(vec![path.clone(), other_picture.clone()]);
        wait_until(|| sent_list.exists()).await;
        assert_eq!(take_sent_files(&sent_list), [path.clone(), other_picture.clone()]);

        save_test_edits(organiser, &path).await;
        organiser.send_pictures(vec![path.clone(), other_picture.clone()]);
        wait_until(|| sent_list.exists()).await;
        let sent_files = take_sent_files(&sent_list);
        assert_eq!(sent_files[1], other_picture);
        assert_ne!(sent_files[0], path);
        assert_eq!(sent_files[0].file_name(), path.file_name());
        assert_edited(&sent_files[0], 1);
        // Other users of the computer can't read the copies.
        use std::os::unix::fs::PermissionsExt;
        let private_folder = sent_files[0].ancestors().nth(3).unwrap();
        assert_eq!(std::fs::metadata(private_folder).unwrap().permissions().mode() & 0o777, 0o700);

        // Export at full size and made smaller (30). Also a BMP with edits, which is written as PNG.
        save_test_edits(organiser, &other_picture).await;
        let export_path = |name: &str| export_folder.join(name);
        organiser.export_pictures(
            vec![
                (path.clone(), export_path("a.png")),
                (path.clone(), export_path("b.jpg")),
                (other_picture.clone(), export_path("c.png")),
            ],
            0,
            export_folder.clone(),
        );
        organiser.export_pictures(vec![(path.clone(), export_path("small.jpg"))], 30, export_folder.clone());
        wait_until(|| ["a.png", "b.jpg", "c.png", "small.jpg"].iter().all(|name| export_path(name).exists()))
            .await;
        glib::timeout_future(Duration::from_millis(300)).await;
        assert_edited(&export_path("a.png"), 1);
        assert_edited(&export_path("b.jpg"), 1);
        assert_eq!(image::image_dimensions(export_path("c.png")).unwrap(), (60, 40));
        assert_eq!(image::image_dimensions(export_path("small.jpg")).unwrap(), (30, 20));
        assert!(std::fs::read(&path).unwrap() == original_bytes);

        // The file now holds another picture, so the edits don't fit it: nothing is sent, not even the other
        // picture.
        image::RgbImage::from_pixel(300, 200, image::Rgb([9, 9, 9])).save(&path).unwrap();
        organiser.send_pictures(vec![other_picture.clone(), path.clone()]);
        organiser.export_pictures(vec![(path.clone(), export_path("d.png"))], 0, export_folder.clone());
        glib::timeout_future(Duration::from_millis(1500)).await;
        assert!(!sent_list.exists() && !export_path("d.png").exists());
    });
}

/// The picture is sent while its edits are still being written to the library (after Undo, for example). It
/// is sent with those edits.
#[test]
fn window_organise_send_waits_for_edits_being_written() {
    let temp_dir = TempDir::new("send-edits");
    let folder = temp_dir.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let pictures_folder = folder.join("in");
        std::fs::create_dir_all(&pictures_folder).unwrap();
        let (editor, path) = open_editor(app, &pictures_folder, (300, 200)).await;
        let organiser = &editor.organiser;
        let sent_list = set_test_share_command(&folder);
        save_test_edits(organiser, &path).await;
        let saved_edits = library::edits_of(&organiser.conn, &path).unwrap();
        organiser.save_edits(&path, None, |is_saved| assert!(is_saved));
        organiser.wait_until_idle().await;
        // Something else writes to the library just now.
        let other_conn = library::open(&library::default_path()).unwrap();
        other_conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        organiser.save_edits_without_toast(&path, saved_edits, |_, _| None);
        organiser.send_pictures(vec![path.clone()]);
        glib::timeout_future(Duration::from_millis(500)).await;
        other_conn.execute_batch("COMMIT").unwrap();
        wait_until(|| sent_list.exists()).await;
        assert_edited(&take_sent_files(&sent_list)[0], 1);
    });
}
