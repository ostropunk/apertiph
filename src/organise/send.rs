//! "Send To…": pictures handed to a share hub, which asks where they go (the phone, the
//! clipboard …). Which hub: the setting `share-command` (settings.rs); by default the ostrobar
//! bar's Share, when it's installed (`ostrobar share sendFrom snaps picture URIS LABEL`; "snaps"
//! keeps Snaps' own receiver there out of what it offers). Without one the action is off.

use super::*;

use crate::settings;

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

impl Organiser {
    pub(super) fn send_to(self: &Rc<Self>, targets: Vec<PathBuf>) {
        let Some(command) = settings::share_command() else {
            self.tell("Nothing to send with: set share-command in settings.toml");
            return;
        };
        let label = if targets.len() == 1 { name_of(&targets[0]) } else { count(targets.len()) };
        let argv = filled(&command, &targets, &label);
        let argv: Vec<&std::ffi::OsStr> = argv.iter().map(|w| w.as_ref()).collect();
        let process = match gio::Subprocess::newv(&argv, gio::SubprocessFlags::NONE) {
            Ok(p) => p,
            Err(e) => return self.tell(&format!("Couldn't send: {e}")),
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let ok = process.wait_check_future().await.is_ok();
            let Some(o) = weak.upgrade() else { return };
            o.tell(if ok {
                "Sent on: where to is asked there"
            } else {
                "Couldn't send: the share command failed"
            });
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
