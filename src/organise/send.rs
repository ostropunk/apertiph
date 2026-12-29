//! "Send To…": pictures handed to a share hub, which asks where they go (the phone, the
//! clipboard …). Which hub: the setting `share-command` (settings.rs); by default the ostrobar
//! bar's Share, when it's installed (`ostrobar share send picture PATHS LABEL`). Without one the action is off.

use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::time::{Duration, SystemTime};

use super::*;
use apertiph_core::{edits, settings};
use editing::WithEdits;

/// The pictures as a hub takes them: file: URIs, one a line.
pub fn uris(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .filter_map(|p| glib::filename_to_uri(p, None).ok())
        .map(String::from)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The command with `{paths}` (one a line), `{uris}` and `{label}` filled in (each a whole word, or a part of one).
pub fn filled(command: &[String], paths: &[PathBuf], label: &str) -> Vec<String> {
    let uris = uris(paths);
    let full: Vec<_> = paths.iter().map(|p| p.to_string_lossy()).collect();
    let full = full.join("\n");
    let fill = |w: &String| w.replace("{uris}", &uris).replace("{paths}", &full).replace("{label}", label);
    command.iter().map(fill).collect()
}

/// Copies sent earlier are kept this long: the hub may still ask where they go.
const SENT_KEPT_FOR: Duration = Duration::from_secs(24 * 60 * 60);

fn sent_folder() -> PathBuf {
    glib::user_cache_dir().join("apertiph").join("sent")
}

/// The files to send: a copy in `folder` for each picture with edits, else its own. One that can't
/// be made: none is sent.
fn files_to_send(pictures: Vec<WithEdits>, folder: &Path) -> Result<Vec<PathBuf>, String> {
    let make_private = |dir: &Path| DirBuilder::new().recursive(true).mode(0o700).create(dir);
    make_private(folder).map_err(|e| e.to_string())?;
    remove_old(folder);
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    let this_time = folder.join(now.as_nanos().to_string());
    let file_of = |(i, picture): (usize, WithEdits)| {
        let Some(finished) = picture.finished()? else { return Ok(picture.path) };
        // Each in a folder of its own: two may have the same name.
        let to = this_time.join(i.to_string()).join(name_of(&picture.path));
        let to = to.with_extension(edits::copy_ending(&picture.path));
        make_private(to.parent().unwrap_or(folder)).map_err(|e| e.to_string())?;
        edits::save_new(&finished, &to).map(|()| to)
    };
    let files: Result<Vec<PathBuf>, String> = pictures.into_iter().enumerate().map(file_of).collect();
    if files.is_err() {
        let _ = std::fs::remove_dir_all(&this_time);
    }
    files
}

/// Removes the copies sent long ago. Not where a link leads: what lies there may be something else.
fn remove_old(folder: &Path) {
    if std::fs::symlink_metadata(folder).is_ok_and(|m| m.is_symlink()) {
        return;
    }
    let is_old = |entry: &std::fs::DirEntry| {
        let made = entry.metadata().and_then(|m| m.modified()).ok();
        made.and_then(|m| m.elapsed().ok()).is_some_and(|age| age > SENT_KEPT_FOR)
    };
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten().filter(is_old) {
        let _ = std::fs::remove_dir_all(entry.path());
    }
}

impl Organiser {
    pub(super) fn send_to(self: &Rc<Self>, targets: Vec<PathBuf>) {
        let Some(command) = settings::share_command() else {
            self.tell(&t!("send.no_command"));
            return;
        };
        let label = if targets.len() == 1 { name_of(&targets[0]) } else { count(targets.len()) };
        self.run_once_turned(targets.clone(), move |o| o.send_with_edits(command, targets, label));
    }

    /// Those with quick edits as copies that have them: never as their files are, which show what
    /// is hidden or cropped away.
    async fn send_with_edits(self: Rc<Self>, command: Vec<String>, targets: Vec<PathBuf>, label: String) {
        let pictures: Vec<WithEdits> = targets.into_iter().map(|p| self.with_edits(p)).collect();
        if pictures.iter().all(|p| matches!(p.edits, Ok(None))) {
            let files: Vec<PathBuf> = pictures.into_iter().map(|p| p.path).collect();
            return self.run_share_command(&command, &files, &label);
        }
        self.tell(&t!("send.preparing"));
        let files = gio::spawn_blocking(move || files_to_send(pictures, &sent_folder()))
            .await
            .unwrap_or_else(|_| Err(t!("error.stumbled")));
        match files {
            Ok(files) => self.run_share_command(&command, &files, &label),
            Err(e) => self.tell(&t!("send.couldnt", error = e)),
        }
    }

    fn run_share_command(self: &Rc<Self>, command: &[String], files: &[PathBuf], label: &str) {
        let argv = filled(command, files, label);
        let argv: Vec<&std::ffi::OsStr> = argv.iter().map(|w| w.as_ref()).collect();
        let process = match gio::Subprocess::newv(&argv, gio::SubprocessFlags::NONE) {
            Ok(p) => p,
            Err(e) => return self.tell(&t!("send.couldnt", error = e)),
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let ok = process.wait_check_future().await.is_ok();
            let Some(o) = weak.upgrade() else { return };
            o.tell(&if ok { t!("send.sent") } else { t!("send.failed") });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn paths_one_a_line() {
        let cmd = ["hub", "{paths}"].map(String::from);
        let got = filled(&cmd, &[PathBuf::from("/a/b c.png"), PathBuf::from("/x/#1%.jpg")], "");
        assert_eq!(got, ["hub", "/a/b c.png\n/x/#1%.jpg"]);
    }

    #[test]
    fn uris_one_a_line() {
        let got = uris(&[PathBuf::from("/a/b c.png"), PathBuf::from("/x/#1%.jpg")]);
        assert_eq!(got, "file:///a/b%20c.png\nfile:///x/%231%25.jpg");
    }

    fn picture_with(path: &Path, edits: Result<Option<library::SavedEdits>, String>) -> WithEdits {
        image::RgbImage::new(20, 10).save(path).unwrap();
        WithEdits { path: path.to_path_buf(), edits }
    }

    fn cropped(path: &Path) -> WithEdits {
        let picture = picture_with(path, Ok(None));
        let mut edits = edits::Edits::new((20, 10));
        edits.crop = Some(edits::Area { x: 0, y: 0, w: 5, h: 5 });
        let fingerprint = library::fingerprint_now(path);
        let saved = library::SavedEdits { svg: edits.to_svg(None), fingerprint };
        WithEdits { edits: Ok(Some(saved)), ..picture }
    }

    fn names_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(folder).unwrap().flatten().map(|e| name_of(&e.path())).collect();
        names.sort();
        names
    }

    /// If it isn't known what is to be hidden in one of them, nothing is sent, and the copies made
    /// so far are removed.
    #[test]
    fn unreadable_edits_send_nothing() {
        let d = TempDir::new("send-unreadable");
        let sent = d.path().join("sent");
        let (a, b, c) = (d.path().join("a.png"), d.path().join("b.png"), d.path().join("c.png"));
        let pictures = || vec![cropped(&a), picture_with(&b, Ok(None))];
        let files = files_to_send(pictures(), &sent).unwrap();
        assert_eq!(files[1], b, "one without edits goes as its file is");
        assert!(files[0].starts_with(&sent) && image::open(&files[0]).unwrap().width() == 5);
        let before = names_in(&sent);
        assert_eq!(before.len(), 1);

        for edits in [
            Err("locked".to_string()),
            Ok(Some(library::SavedEdits { svg: "<svg".into(), fingerprint: library::fingerprint_now(&b) })),
        ] {
            let mut pictures = pictures();
            pictures.push(picture_with(&c, edits));
            assert!(files_to_send(pictures, &sent).is_err());
            assert_eq!(names_in(&sent), before, "nothing is left of what failed");
        }
    }

    /// Copies of the day before go when something is sent, newer ones stay: the hub may still ask.
    #[test]
    fn only_old_copies_are_removed() {
        let d = TempDir::new("send-old");
        let sent = d.path().join("sent");
        let hour = Duration::from_secs(60 * 60);
        let make = |folder: &Path| {
            for (name, age) in [("old", 25 * hour), ("new", 23 * hour)] {
                let copy = folder.join(name);
                std::fs::create_dir_all(&copy).unwrap();
                std::fs::write(copy.join("a.png"), "a").unwrap();
                let made = std::fs::File::open(&copy).unwrap();
                made.set_modified(SystemTime::now() - age).unwrap();
            }
        };
        make(&sent);
        files_to_send(vec![], &sent).unwrap();
        assert_eq!(names_in(&sent), ["new"]);

        // A link in its place: what it leads to isn't Apertiph's to clean.
        let elsewhere = d.path().join("elsewhere");
        make(&elsewhere);
        let link = d.path().join("link");
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        files_to_send(vec![], &link).unwrap();
        assert_eq!(names_in(&elsewhere), ["new", "old"]);
    }

    #[test]
    fn command_filled() {
        let cmd = ["hub", "--files={uris}", "{label}"].map(String::from);
        let got = filled(&cmd, &[PathBuf::from("/a.png")], "a.png");
        assert_eq!(got, ["hub", "--files=file:///a.png", "a.png"]);
    }
}
