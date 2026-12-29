//! "Send To…": gives pictures to another program, the share command, which asks where to send them (the
//! phone, the clipboard …). The setting `share-command` says which program (settings.rs). The default is the
//! ostrobar bar's Share, if it is installed (`ostrobar share send picture PATHS LABEL`). Without one the
//! action is off.

use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::time::{Duration, SystemTime};

use super::*;
use apertiph_core::{edits, settings};
use editing::PictureWithEdits;

/// The pictures as `file:` URIs, one per line, for the share command.
pub fn uri_lines(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .filter_map(|path| glib::filename_to_uri(path, None).ok())
        .map(String::from)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The command with `{paths}`, `{uris}` (both one per line) and `{label}` filled in. Each can be a whole word
/// of the command or a part of one.
pub fn fill_command(command: &[String], paths: &[PathBuf], label: &str) -> Vec<String> {
    let uri_lines = uri_lines(paths);
    let path_texts: Vec<_> = paths.iter().map(|path| path.to_string_lossy()).collect();
    let path_lines = path_texts.join("\n");
    let values = [("{uris}", uri_lines.as_str()), ("{paths}", path_lines.as_str()), ("{label}", label)];
    command.iter().map(|word| fill_word(word, &values)).collect()
}

/// `word` with each placeholder replaced by its value. A placeholder inside a value, such as in a picture's own
/// path, stays as it is.
fn fill_word(word: &str, values: &[(&str, &str)]) -> String {
    let [(placeholder, value), other_values @ ..] = values else { return word.to_string() };
    let filled_parts: Vec<String> =
        word.split(placeholder).map(|part| fill_word(part, other_values)).collect();
    filled_parts.join(value)
}

/// How long copies that were sent are kept: the share command may still need them while it asks where to send
/// them.
const SENT_COPIES_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

fn sent_copies_folder() -> PathBuf {
    glib::user_cache_dir().join("apertiph").join("sent")
}

/// The files to send: for a picture with edits, a copy in `folder`; for others, the picture's own file. If
/// one copy can't be made, it gives an error, so that nothing is sent.
fn prepare_files_to_send(pictures: Vec<PictureWithEdits>, folder: &Path) -> Result<Vec<PathBuf>, String> {
    let make_private_folder = |folder: &Path| DirBuilder::new().recursive(true).mode(0o700).create(folder);
    make_private_folder(folder).map_err(|e| e.to_string())?;
    remove_old_copies(folder);
    let time_since_epoch = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    let batch_folder = folder.join(time_since_epoch.as_nanos().to_string());
    let prepare_file = |(i, picture): (usize, PictureWithEdits)| {
        let Some(finished_image) = picture.finished_image()? else { return Ok(picture.path) };
        // Each in a folder of its own: two may have the same name.
        let copy_path = batch_folder.join(i.to_string()).join(name_of(&picture.path));
        let copy_path = copy_path.with_extension(edits::copy_extension(&picture.path));
        make_private_folder(copy_path.parent().unwrap_or(folder)).map_err(|e| e.to_string())?;
        edits::save_new_copy(&finished_image, &copy_path).map(|()| copy_path)
    };
    let files: Result<Vec<PathBuf>, String> = pictures.into_iter().enumerate().map(prepare_file).collect();
    if files.is_err() {
        let _ = std::fs::remove_dir_all(&batch_folder);
    }
    files
}

/// Removes copies older than `SENT_COPIES_MAX_AGE`. Does nothing if `folder` is a link: other files may lie
/// where it leads.
fn remove_old_copies(folder: &Path) {
    if std::fs::symlink_metadata(folder).is_ok_and(|metadata| metadata.is_symlink()) {
        return;
    }
    let is_old = |entry: &std::fs::DirEntry| {
        let made_at = entry.metadata().and_then(|metadata| metadata.modified()).ok();
        made_at.and_then(|time| time.elapsed().ok()).is_some_and(|age| age > SENT_COPIES_MAX_AGE)
    };
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten().filter(is_old) {
        let _ = std::fs::remove_dir_all(entry.path());
    }
}

impl Organiser {
    pub(super) fn send_pictures(self: &Rc<Self>, pictures: Vec<PathBuf>) {
        let Some(command) = settings::share_command() else {
            self.tell_user(&t!("send.no_command"));
            return;
        };
        let label =
            if pictures.len() == 1 { name_of(&pictures[0]) } else { picture_count_text(pictures.len()) };
        self.run_when_none_busy(pictures.clone(), move |organiser| {
            organiser.send_with_edits(command, pictures, label)
        });
    }

    /// Sends pictures with quick edits as copies that have the edits. Their own files are never sent: those
    /// still show what the user has hidden or cropped away.
    async fn send_with_edits(self: Rc<Self>, command: Vec<String>, paths: Vec<PathBuf>, label: String) {
        let pictures: Vec<PictureWithEdits> =
            paths.into_iter().map(|path| self.picture_with_edits(path)).collect();
        if pictures.iter().all(|picture| matches!(picture.edits, Ok(None))) {
            let files: Vec<PathBuf> = pictures.into_iter().map(|picture| picture.path).collect();
            return self.run_share_command(&command, &files, &label);
        }
        self.tell_user(&t!("send.preparing"));
        let files = gio::spawn_blocking(move || prepare_files_to_send(pictures, &sent_copies_folder()))
            .await
            .unwrap_or_else(|_| Err(t!("error.stumbled")));
        match files {
            Ok(files) => self.run_share_command(&command, &files, &label),
            Err(e) => self.tell_user(&t!("send.couldnt", error = e)),
        }
    }

    fn run_share_command(self: &Rc<Self>, command: &[String], files: &[PathBuf], label: &str) {
        let argv = fill_command(command, files, label);
        let argv: Vec<&std::ffi::OsStr> = argv.iter().map(|word| word.as_ref()).collect();
        let process = match gio::Subprocess::newv(&argv, gio::SubprocessFlags::NONE) {
            Ok(process) => process,
            Err(e) => return self.tell_user(&t!("send.couldnt", error = e)),
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let has_succeeded = process.wait_check_future().await.is_ok();
            let Some(organiser) = weak.upgrade() else { return };
            organiser.tell_user(&if has_succeeded { t!("send.sent") } else { t!("send.failed") });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn paths_one_a_line() {
        let command = ["hub", "{paths}"].map(String::from);
        let filled_command =
            fill_command(&command, &[PathBuf::from("/a/b c.png"), PathBuf::from("/x/#1%.jpg")], "");
        assert_eq!(filled_command, ["hub", "/a/b c.png\n/x/#1%.jpg"]);
    }

    #[test]
    fn uris_one_a_line() {
        let lines = uri_lines(&[PathBuf::from("/a/b c.png"), PathBuf::from("/x/#1%.jpg")]);
        assert_eq!(lines, "file:///a/b%20c.png\nfile:///x/%231%25.jpg");
    }

    fn make_test_picture(
        path: &Path,
        edits: Result<Option<library::SavedEdits>, String>,
    ) -> PictureWithEdits {
        image::RgbImage::new(20, 10).save(path).unwrap();
        PictureWithEdits { path: path.to_path_buf(), edits }
    }

    fn cropped_picture(path: &Path) -> PictureWithEdits {
        let plain_picture = make_test_picture(path, Ok(None));
        let mut edits = edits::Edits::new((20, 10));
        edits.crop = Some(edits::PixelRect { x: 0, y: 0, w: 5, h: 5 });
        let fingerprint = library::fingerprint_now(path);
        let saved_edits = library::SavedEdits { svg: edits.to_svg(None), fingerprint };
        PictureWithEdits { edits: Ok(Some(saved_edits)), ..plain_picture }
    }

    fn names_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(folder).unwrap().flatten().map(|entry| name_of(&entry.path())).collect();
        names.sort();
        names
    }

    /// If the edits of one picture can't be read, nothing is sent, and the copies already made are removed.
    #[test]
    fn unreadable_edits_send_nothing() {
        let temp_dir = TempDir::new("send-unreadable");
        let sent_folder = temp_dir.path().join("sent");
        let (cropped_path, plain_path, unreadable_path) =
            (temp_dir.path().join("a.png"), temp_dir.path().join("b.png"), temp_dir.path().join("c.png"));
        let make_pictures = || vec![cropped_picture(&cropped_path), make_test_picture(&plain_path, Ok(None))];
        let files = prepare_files_to_send(make_pictures(), &sent_folder).unwrap();
        assert_eq!(files[1], plain_path, "one without edits goes as its file is");
        assert!(files[0].starts_with(&sent_folder) && image::open(&files[0]).unwrap().width() == 5);
        let names_before = names_in(&sent_folder);
        assert_eq!(names_before.len(), 1);

        for edits in [
            Err("locked".to_string()),
            Ok(Some(library::SavedEdits {
                svg: "<svg".into(),
                fingerprint: library::fingerprint_now(&plain_path),
            })),
        ] {
            let mut pictures = make_pictures();
            pictures.push(make_test_picture(&unreadable_path, edits));
            assert!(prepare_files_to_send(pictures, &sent_folder).is_err());
            assert_eq!(names_in(&sent_folder), names_before, "nothing is left of what failed");
        }
    }

    /// Sending removes copies older than a day. Newer ones stay, as the share command may still need them.
    #[test]
    fn only_old_copies_are_removed() {
        let temp_dir = TempDir::new("send-old");
        let sent_folder = temp_dir.path().join("sent");
        let hour = Duration::from_secs(60 * 60);
        let make_copies = |folder: &Path| {
            for (name, age) in [("old", 25 * hour), ("new", 23 * hour)] {
                let copy_folder = folder.join(name);
                std::fs::create_dir_all(&copy_folder).unwrap();
                std::fs::write(copy_folder.join("a.png"), "a").unwrap();
                let opened_folder = std::fs::File::open(&copy_folder).unwrap();
                opened_folder.set_modified(SystemTime::now() - age).unwrap();
            }
        };
        make_copies(&sent_folder);
        prepare_files_to_send(vec![], &sent_folder).unwrap();
        assert_eq!(names_in(&sent_folder), ["new"]);

        // A link in its place: what it leads to isn't Apertiph's to clean.
        let other_folder = temp_dir.path().join("elsewhere");
        make_copies(&other_folder);
        let link = temp_dir.path().join("link");
        std::os::unix::fs::symlink(&other_folder, &link).unwrap();
        prepare_files_to_send(vec![], &link).unwrap();
        assert_eq!(names_in(&other_folder), ["new", "old"]);
    }

    #[test]
    fn command_filled() {
        let command = ["hub", "--files={uris}", "{label}"].map(String::from);
        let filled_command = fill_command(&command, &[PathBuf::from("/a.png")], "a.png");
        assert_eq!(filled_command, ["hub", "--files=file:///a.png", "a.png"]);
        let odd_path = PathBuf::from("/a/{label} {uris}.png");
        let command = ["{paths}={label}!"].map(String::from);
        assert_eq!(fill_command(&command, &[odd_path], "b"), ["/a/{label} {uris}.png=b!"]);
    }
}
