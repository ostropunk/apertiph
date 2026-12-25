//! "Send To…": pictures handed to a share hub, which asks where they go (the phone, the
//! clipboard …). Which hub: the setting `share-command` (settings.rs); by default the ostrobar
//! bar's Share, when it's installed (`ostrobar share sendFrom snaps picture URIS LABEL`; "snaps"
//! keeps Snaps' own receiver there out of what it offers). Without one the action is off.

use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::time::{Duration, SystemTime};

use super::*;
use crate::{edits, settings};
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

/// The command with `{uris}` and `{label}` filled in (each a whole word, or a part of one).
pub fn filled(command: &[String], paths: &[PathBuf], label: &str) -> Vec<String> {
    let uris = uris(paths);
    command.iter().map(|w| w.replace("{uris}", &uris).replace("{label}", label)).collect()
}

/// Copies sent earlier are kept this long: the hub may still ask where they go.
const SENT_KEPT_FOR: Duration = Duration::from_secs(24 * 60 * 60);

fn sent_folder() -> PathBuf {
    glib::user_cache_dir().join("snaps").join("sent")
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

fn remove_old(folder: &Path) {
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
        self.when_none_turned(targets.clone(), {
            let weak = Rc::downgrade(self);
            move || {
                if let Some(o) = weak.upgrade() {
                    o.send_with_edits(command, targets, label);
                }
            }
        });
    }

    /// Those with quick edits as copies that have them: never as their files are, which show what
    /// is hidden or cropped away.
    fn send_with_edits(self: &Rc<Self>, command: Vec<String>, targets: Vec<PathBuf>, label: String) {
        let pictures: Vec<WithEdits> = targets.into_iter().map(|p| self.with_edits(p)).collect();
        if pictures.iter().all(|p| matches!(p.edits, Ok(None))) {
            let files: Vec<PathBuf> = pictures.into_iter().map(|p| p.path).collect();
            return self.run_share_command(&command, &files, &label);
        }
        self.tell(&t!("send.preparing"));
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let files = gio::spawn_blocking(move || files_to_send(pictures, &sent_folder()))
                .await
                .unwrap_or_else(|_| Err(t!("error.stumbled")));
            let Some(o) = weak.upgrade() else { return };
            match files {
                Ok(files) => o.run_share_command(&command, &files, &label),
                Err(e) => o.tell(&t!("send.couldnt", error = e)),
            }
        });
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

    #[test]
    fn uris_one_a_line() {
        let got = uris(&[PathBuf::from("/a/b c.png"), PathBuf::from("/x/#1%.jpg")]);
        assert_eq!(got, "file:///a/b%20c.png\nfile:///x/%231%25.jpg");
    }

    #[test]
    fn command_filled() {
        let cmd = ["hub", "--files={uris}", "{label}"].map(String::from);
        let got = filled(&cmd, &[PathBuf::from("/a.png")], "a.png");
        assert_eq!(got, ["hub", "--files=file:///a.png", "a.png"]);
    }
}
