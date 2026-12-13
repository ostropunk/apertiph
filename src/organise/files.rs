//! The file actions, only when asked: rename, copy or move to a folder, move to the trash.

use super::*;
use undo::Step;

impl Organiser {
    pub(super) fn rename_dialog(self: &Rc<Self>, path: &Path) {
        let path = path.to_path_buf();
        let weak = Rc::downgrade(self);
        let old = name_of(&path);
        self.ask_name(&format!("Rename “{old}”"), "Rename", &old, move |name| {
            let Some(o) = weak.upgrade() else { return };
            if name.contains('/') || name == "." || name == ".." {
                o.tell("A name can't hold “/”");
                return;
            }
            let to = path.with_file_name(&name);
            if to == path {
                return;
            }
            if to.exists() {
                o.tell(&format!("“{name}” is there already"));
                return;
            }
            match std::fs::rename(&path, &to) {
                Ok(()) => {
                    let _ = library::moved(&o.conn, &path, &to);
                    o.tell_done(&format!("Renamed to “{name}”"), Step::Moved(vec![(path.clone(), to.clone())]));
                    o.changed(Change::Files { moved: vec![(path.clone(), to)], removed: vec![] });
                }
                Err(e) => o.tell(&format!("Couldn't rename it: {e}")),
            }
        });
    }

    pub(super) fn copy_or_move(self: &Rc<Self>, targets: Vec<PathBuf>, moving: bool) {
        let what = count(targets.len());
        let dialog = gtk::FileDialog::builder()
            .title(if moving { format!("Move {what} to…") } else { format!("Copy {what} to…") })
            .accept_label(if moving { "Move Here" } else { "Copy Here" })
            .modal(true)
            .build();
        if let Some(dir) = targets[0].parent() {
            dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(o) = weak.upgrade() else { return };
            let Some(dest) = dialog.select_folder_future(Some(&o.window)).await.ok().and_then(|f| f.path())
            else {
                return;
            };
            let jobs = targets.clone();
            let d = dest.clone();
            let results = gio::spawn_blocking(move || {
                jobs.into_iter()
                    .map(|from| {
                        let to = d.join(from.file_name().unwrap_or_default());
                        let r = if to.exists() {
                            Err(format!("“{}” is there already", name_of(&to)))
                        } else if moving {
                            std::fs::rename(&from, &to)
                                .or_else(|_| {
                                    std::fs::copy(&from, &to).and_then(|_| std::fs::remove_file(&from))
                                })
                                .map_err(|e| e.to_string())
                        } else {
                            std::fs::copy(&from, &to).map(|_| ()).map_err(|e| e.to_string())
                        };
                        (from, to, r)
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let roots = library::roots(&o.conn).unwrap_or_default();
            let mut moved = vec![];
            let mut copies = vec![];
            let mut errors = vec![];
            for (from, to, r) in results {
                match r {
                    Ok(()) if moving => {
                        if roots.iter().any(|r| to.starts_with(r)) {
                            let _ = library::moved(&o.conn, &from, &to);
                        } else {
                            // Out of the library: its marks are kept a while, in case it comes back.
                            let _ = library::mark_missing(&o.conn, std::slice::from_ref(&from));
                        }
                        moved.push((from, to));
                    }
                    Ok(()) => copies.push(to),
                    Err(e) => errors.push(e),
                }
            }
            let folder = name_of(&dest);
            let done = moved.len() + copies.len();
            let text = match errors.first() {
                Some(e) => format!("{} of {} done; {e}", done, done + errors.len()),
                None => format!("{} {} “{folder}”", count(done), if moving { "moved to" } else { "copied to" }),
            };
            match done {
                0 => o.tell(&text),
                _ if moving => o.tell_done(&text, Step::Moved(moved.clone())),
                _ => o.tell_done(&text, Step::Copied(copies)),
            }
            if moving {
                o.changed(Change::Files { moved, removed: vec![] });
            }
        });
    }

    pub(super) fn confirm_trash(self: &Rc<Self>, targets: Vec<PathBuf>) {
        let heading = if targets.len() == 1 {
            format!("Move “{}” to the trash?", name_of(&targets[0]))
        } else {
            format!("Move {} to the trash?", count(targets.len()))
        };
        let body = if targets.len() == 1 {
            "You can get it back from the trash."
        } else {
            "You can get them back from the trash."
        };
        let dialog = adw::AlertDialog::new(Some(&heading), Some(body));
        dialog.add_responses(&[("cancel", "Cancel"), ("trash", "Move to Trash")]);
        dialog.set_response_appearance("trash", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("trash"));
        dialog.set_close_response("cancel");
        let weak = Rc::downgrade(self);
        dialog.connect_response(None, move |_, r| {
            let Some(o) = weak.upgrade().filter(|_| r == "trash") else { return };
            let targets = targets.clone();
            glib::spawn_future_local(async move {
                let mut removed = vec![];
                let mut error = None;
                for p in targets {
                    match gio::File::for_path(&p).trash_future(glib::Priority::DEFAULT).await {
                        Ok(()) => removed.push(p),
                        Err(e) => error = Some(e.to_string()),
                    }
                }
                let _ = library::mark_missing(&o.conn, &removed);
                let text = match &error {
                    Some(e) => format!("{} in the trash; {e}", count(removed.len())),
                    None => format!("{} in the trash", count(removed.len())),
                };
                if removed.is_empty() {
                    o.tell(&text);
                } else {
                    o.tell_done(&text, Step::Trashed(removed.clone()));
                }
                o.changed(Change::Files { moved: vec![], removed });
            });
        });
        dialog.present(Some(&self.window));
    }
}
