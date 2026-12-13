//! The file actions, only when asked: rename, copy or move to a folder, move to the trash.

use super::*;
use undo::Step;

impl Organiser {
    pub(super) fn rename_dialog(self: &Rc<Self>, path: &Path) {
        let path = path.to_path_buf();
        let weak = Rc::downgrade(self);
        let old = name_of(&path);
        self.ask_name(&t!("files.rename_title", name = old), &t!("files.rename"), &old, move |name| {
            let Some(o) = weak.upgrade() else { return };
            if name.contains('/') || name == "." || name == ".." {
                o.tell(&t!("files.no_slash"));
                return;
            }
            let to = path.with_file_name(&name);
            if to == path {
                return;
            }
            if to.exists() {
                o.tell(&t!("files.there_already", name = name));
                return;
            }
            match std::fs::rename(&path, &to) {
                Ok(()) => {
                    let _ = library::moved(&o.conn, &path, &to);
                    o.tell_done(&t!("files.renamed", name = name), Step::Moved(vec![(path.clone(), to.clone())]));
                    o.changed(Change::Files { moved: vec![(path.clone(), to)], removed: vec![] });
                }
                Err(e) => o.tell(&t!("files.couldnt_rename", error = e)),
            }
        });
    }

    pub(super) fn copy_or_move(self: &Rc<Self>, targets: Vec<PathBuf>, moving: bool) {
        let what = count(targets.len());
        let dialog = gtk::FileDialog::builder()
            .title(if moving { t!("files.move_title", pictures = what) } else { t!("files.copy_title", pictures = what) })
            .accept_label(if moving { t!("files.move_here") } else { t!("files.copy_here") })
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
                            Err(t!("files.there_already", name = name_of(&to)))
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
                Some(e) => t!("files.partly_done", done = done, of = done + errors.len(), error = e),
                None if moving => t!("files.moved_to", pictures = count(done), folder = folder),
                None => t!("files.copied_to", pictures = count(done), folder = folder),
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
            t!("files.trash_one", name = name_of(&targets[0]))
        } else {
            tn!("files.trash_many", targets.len())
        };
        let body = tn!("files.trash_body", targets.len());
        let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
        dialog.add_responses(&[("cancel", &t!("common.cancel")), ("trash", &t!("menu.trash"))]);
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
                    Some(e) => t!("files.trashed_error", pictures = count(removed.len()), error = e),
                    None => t!("files.trashed", pictures = count(removed.len())),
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

    /// Pictures whose names lack their ending were found: a toast offers to repair them.
    pub fn offer_repair(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let text = tn!("files.misnamed", paths.len());
        let toast = adw::Toast::builder()
            .title(glib::markup_escape_text(&text))
            .button_label(t!("files.repair"))
            .timeout(10)
            .build();
        let weak = Rc::downgrade(self);
        toast.connect_button_clicked(move |_| {
            if let Some(o) = weak.upgrade() {
                o.repair_names(paths.clone());
            }
        });
        self.toast(toast);
        self.announce(&text);
    }

    /// Gives pictures the ending their contents call for (`folder::repaired_name`); Undo puts the
    /// old names back.
    pub(super) fn repair_names(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let mut moved = vec![];
        let mut error = None;
        for from in paths {
            let Some(to) = crate::folder::repaired_name(&from) else { continue };
            if to.exists() {
                error = Some(t!("files.there_already", name = name_of(&to)));
                continue;
            }
            match std::fs::rename(&from, &to) {
                Ok(()) => {
                    let _ = library::moved(&self.conn, &from, &to);
                    moved.push((from, to));
                }
                Err(e) => error = Some(e.to_string()),
            }
        }
        let text = match (&error, moved.len()) {
            (Some(e), 0) => t!("files.couldnt_repair", error = e),
            (Some(e), n) => t!("files.partly_done", done = n, of = n + 1, error = e),
            (None, n) => tn!("files.repaired", n),
        };
        if moved.is_empty() {
            self.tell(&text);
        } else {
            self.tell_done(&text, Step::Moved(moved.clone()));
            self.changed(Change::Files { moved, removed: vec![] });
        }
    }
}
