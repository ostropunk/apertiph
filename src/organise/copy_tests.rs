//! What leaves Apertiph by Send To… and Export… has the picture's edits, in a window of its own (see
//! `testutil::in_a_window`).

use std::time::Duration;

use super::*;
use crate::editor::window_tests::open;
use crate::testutil::{TempDir, in_a_window};
use apertiph_core::edits::{Area, Colour, Cover, Edits, Item, Rect};
use apertiph_core::library::SavedEdits;

const COVERED: image::Rgb<u8> = image::Rgb([0, 0, 0]);

/// Cropped to 60 × 40 at (30, 20), with the first ten columns of that covered.
async fn keep_edits(o: &Rc<Organiser>, path: &Path) {
    let mut edits = Edits::new((300, 200));
    edits.crop = Some(Area { x: 30, y: 20, w: 60, h: 40 });
    let area = Rect { x: 0.0, y: 0.0, w: 40.0, h: 200.0 };
    edits.items = vec![Item::Hide { area, cover: Cover::Solid(Colour::BLACK) }];
    let saved = SavedEdits { svg: edits.to_svg(None), fingerprint: library::fingerprint_now(path) };
    o.keep_edits(path, Some(saved), |is_kept| assert!(is_kept));
    o.all_done().await;
}

#[track_caller]
fn assert_edited(copy: &Path, scale: u32) {
    let picture = image::open(copy).unwrap().into_rgb8();
    assert_eq!(picture.dimensions(), (60 * scale, 40 * scale), "{}", copy.display());
    assert!((0..8).all(|x| picture.get_pixel(x, 10).0.iter().all(|v| *v < 12)), "{}", copy.display());
    assert_ne!(*picture.get_pixel(20, 10), COVERED);
}

async fn until(is_so: impl Fn() -> bool) {
    for _ in 0..200 {
        if is_so() {
            return;
        }
        glib::timeout_future(Duration::from_millis(50)).await;
    }
    panic!("it doesn't come");
}

/// What the share command was given last: files, one a line.
fn sent(list: &Path) -> Vec<PathBuf> {
    let uris = std::fs::read_to_string(list).unwrap_or_default();
    let _ = std::fs::remove_file(list);
    uris.lines().map(|uri| glib::filename_from_uri(uri).unwrap().0).collect()
}

/// A share command that writes what it is given in a file, which this gives the path of.
fn share_into(folder: &Path) -> PathBuf {
    let list = folder.join("sent");
    let config = glib::user_config_dir().join("apertiph");
    std::fs::create_dir_all(&config).unwrap();
    let command = format!(
        "share-command = [\"sh\", \"-c\", \"printf %s \\\"$1\\\" >{0}.new && mv {0}.new {0}\", \"-\", \"{{uris}}\"]",
        list.display()
    );
    std::fs::write(config.join("settings.toml"), command).unwrap();
    list
}

#[test]
fn window_organise_send_and_export_with_the_edits() {
    let folder = TempDir::new("send");
    let folder_path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let (pictures, out) = (folder_path.join("in"), folder_path.join("out"));
        std::fs::create_dir_all(&pictures).unwrap();
        let (editor, path) = open(app, &pictures, (300, 200)).await;
        let o = &editor.organiser;
        let list = share_into(&folder_path);
        let other = pictures.join("other.bmp");
        image::RgbImage::new(300, 200).save(&other).unwrap();
        library::scan(&mut library::open(&library::default_path()).unwrap(), true).unwrap();
        let original = std::fs::read(&path).unwrap();

        // Without edits, the files themselves.
        o.send_to(vec![path.clone(), other.clone()]);
        until(|| list.exists()).await;
        assert_eq!(sent(&list), [path.clone(), other.clone()]);

        keep_edits(o, &path).await;
        o.send_to(vec![path.clone(), other.clone()]);
        until(|| list.exists()).await;
        let files = sent(&list);
        assert_eq!(files[1], other);
        assert_ne!(files[0], path);
        assert_eq!(files[0].file_name(), path.file_name());
        assert_edited(&files[0], 1);
        // For nobody else on the computer.
        use std::os::unix::fs::PermissionsExt;
        let private = files[0].ancestors().nth(3).unwrap();
        assert_eq!(std::fs::metadata(private).unwrap().permissions().mode() & 0o777, 0o700);

        // Export: as large, and at most 1280; a format that can't be written as another.
        keep_edits(o, &other).await;
        let made = |name: &str| out.join(name);
        o.export_all(
            vec![
                (path.clone(), made("a.png")),
                (path.clone(), made("b.jpg")),
                (other.clone(), made("c.png")),
            ],
            0,
            out.clone(),
        );
        o.export_all(vec![(path.clone(), made("small.jpg"))], 30, out.clone());
        until(|| ["a.png", "b.jpg", "c.png", "small.jpg"].iter().all(|n| made(n).exists())).await;
        glib::timeout_future(Duration::from_millis(300)).await;
        assert_edited(&made("a.png"), 1);
        assert_edited(&made("b.jpg"), 1);
        assert_eq!(image::image_dimensions(made("c.png")).unwrap(), (60, 40));
        assert_eq!(image::image_dimensions(made("small.jpg")).unwrap(), (30, 20));
        assert!(std::fs::read(&path).unwrap() == original);

        // Its file is another now: nothing leaves, not the others either.
        image::RgbImage::from_pixel(300, 200, image::Rgb([9, 9, 9])).save(&path).unwrap();
        o.send_to(vec![other.clone(), path.clone()]);
        o.export_all(vec![(path.clone(), made("d.png"))], 0, out.clone());
        glib::timeout_future(Duration::from_millis(1500)).await;
        assert!(!list.exists() && !made("d.png").exists());
    });
}

/// Edits are on their way into the library (Undo of their removal, say) when the picture is sent: it goes
/// with them.
#[test]
fn window_organise_send_waits_for_edits_being_written() {
    let folder = TempDir::new("send-edits");
    let folder_path = folder.path().canonicalize().unwrap();
    in_a_window(async move |app| {
        let pictures = folder_path.join("in");
        std::fs::create_dir_all(&pictures).unwrap();
        let (editor, path) = open(app, &pictures, (300, 200)).await;
        let o = &editor.organiser;
        let list = share_into(&folder_path);
        keep_edits(o, &path).await;
        let hidden = library::edits(&o.conn, &path).unwrap();
        o.keep_edits(&path, None, |is_kept| assert!(is_kept));
        o.all_done().await;
        // Something else writes to the library just now.
        let other = library::open(&library::default_path()).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        o.set_edits(&path, hidden, |_, _| None);
        o.send_to(vec![path.clone()]);
        glib::timeout_future(Duration::from_millis(500)).await;
        other.execute_batch("COMMIT").unwrap();
        until(|| list.exists()).await;
        assert_edited(&sent(&list)[0], 1);
    });
}
