//! Albums: the "Add to Album" dialog, the question about pictures that won't last where they are,
//! finding the file of one that is missing, and asking for an album's name.

use super::files::{Batch, free_place};
use super::*;

impl Organiser {
    /// Asks which album `files` go into. `done` gets what came of it, a cancel too.
    pub fn album_dialog(self: &Rc<Self>, files: Vec<PathBuf>, done: Option<AddDone>) {
        // `done` is used once: by the album picked, or by closing the dialog.
        let done = Rc::new(RefCell::new(done));
        let title = tn!("albums.add_title", files.len());
        let dialog = adw::Dialog::builder().title(&title).content_width(420).build();
        let entry = adw::EntryRow::builder().title(t!("albums.new_album")).show_apply_button(true).build();
        let page = adw::PreferencesPage::new();
        let new_group = adw::PreferencesGroup::new();
        new_group.add(&entry);
        page.add(&new_group);
        let list = adw::PreferencesGroup::builder().title(t!("albums.albums")).build();
        let albums = library::listed(&library::album_tree(&self.conn).unwrap_or_default(), None);
        if albums.is_empty() {
            list.set_description(Some(&t!("albums.none_yet")));
        }
        for a in albums {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&a.way()))
                .subtitle(count(a.count))
                .activatable(true)
                .build();
            // A button in the row, pressed by the row too: a row alone gives a screen reader nothing
            // to press.
            let add = ui::row_button(
                "list-add-symbolic",
                &t!("albums.add_to", name = a.way()),
                &t!("albums.add_to_spoken", name = a.way()),
            );
            ui::row_presses(&row, &add);
            let album = AlbumChoice::Picked { id: a.id, name: a.names.last().cloned().unwrap_or_default() };
            let (weak, d, files, done) = (Rc::downgrade(self), dialog.clone(), files.clone(), done.clone());
            add.connect_clicked(move |_| {
                let Some(o) = weak.upgrade() else { return };
                let done = done.borrow_mut().take();
                d.close();
                o.add_to_album(Plan { album: album.clone(), files: files.clone() }, done);
            });
            list.add(&row);
        }
        page.add(&list);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&ui::dialog_header(&title));
        toolbar.set_content(Some(&page));
        dialog.set_child(Some(&toolbar));
        {
            let done = done.clone();
            dialog.connect_closed(move |_| {
                if let Some(d) = done.borrow_mut().take() {
                    d(Err(t!("albums.cancelled")));
                }
            });
        }
        let (weak, d) = (Rc::downgrade(self), dialog.clone());
        entry.connect_apply(move |e| {
            let Some(o) = weak.upgrade() else { return };
            let name = e.text().to_string();
            match library::album_at(&o.conn, &name, None) {
                _ if library::clean_name(&name).is_none() => o.tell(&t!("albums.needs_name")),
                Ok(Some(_)) => o.tell(&t!("albums.name_taken")),
                Ok(None) => {
                    let done = done.borrow_mut().take();
                    d.close();
                    o.add_to_album(Plan { album: AlbumChoice::New(name), files: files.clone() }, done);
                }
                Err(e) => o.tell(&t!("albums.couldnt_make", error = e)),
            }
        });
        dialog.present(Some(&self.window));
        entry.grab_focus();
    }

    /// Pictures of `plan` that won't last where they are (`files`): asks for a folder to save them in,
    /// and puts the copies in the album.
    pub(super) fn ask_to_save(self: &Rc<Self>, plan: Plan, files: Vec<PathBuf>, done: Option<AddDone>) {
        let heading = match files.as_slice() {
            [one] => t!("albums.temporary_one", name = name_of(one)),
            _ => tn!("albums.temporary_many", files.len()),
        };
        let album = plan.album.name();
        let body = tn!("albums.temporary_body", files.len(), album = album);
        let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
        dialog.add_responses(&[("cancel", &t!("common.cancel")), ("save", &t!("albums.save"))]);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");
        ui::whole_buttons(&dialog);
        let o = self.clone();
        glib::spawn_future_local(async move {
            let folder = match dialog.choose_future(Some(&o.window)).await.as_str() {
                "save" => o.ask_where_to_save().await,
                _ => None,
            };
            match (folder, done) {
                (Some(folder), done) => o.save_then_add(plan, files, folder, done),
                (None, Some(done)) => done(Err(t!("albums.cancelled"))),
                (None, None) => o.tell(&t!("albums.cancelled")),
            }
        });
    }

    async fn ask_where_to_save(&self) -> Option<PathBuf> {
        let picker = gtk::FileDialog::builder()
            .title(t!("albums.save_title"))
            .accept_label(t!("albums.save_here"))
            .modal(true)
            .build();
        if let Some(f) = library::roots(&self.conn).unwrap_or_default().first() {
            picker.set_initial_folder(Some(&gio::File::for_path(f)));
        }
        picker.select_folder_future(Some(&self.window)).await.ok()?.path()
    }

    /// Copies `files` into `folder` (file management), then does what `plan` says with the copies.
    pub fn save_then_add(
        self: &Rc<Self>,
        plan: Plan,
        files: Vec<PathBuf>,
        folder: PathBuf,
        done: Option<AddDone>,
    ) {
        self.run_to_end(|o| async move {
            let (given, folder_name) = (plan.files.clone(), name_of(&folder));
            let saved = gio::spawn_blocking(move || {
                let mut batch = Batch::default();
                let mut plan_files = vec![];
                for file in given {
                    let Some(from) = file.canonicalize().ok().filter(|f| files.contains(f)) else {
                        plan_files.push(file);
                        continue;
                    };
                    let (to, is_there) = free_place(&folder, &from);
                    if !is_there {
                        batch.place(from, to.clone(), false);
                    }
                    plan_files.push(to);
                }
                (batch, plan_files)
            })
            .await;
            let (batch, files) = saved.unwrap_or_else(|_| (Batch::stumbled(), vec![]));
            if !batch.copies.is_empty() {
                // (Under the album's step on the Undo list.)
                let text = t!("files.copied_to", pictures = count(batch.copies.len()), folder = folder_name);
                o.remember(&text, undo::Step::Placed { moved: vec![], copies: batch.copies.clone() });
            }
            if let Some(e) = batch.errors.first() {
                return match done {
                    Some(done) => done(Err(e.clone())),
                    None => o.tell(e),
                };
            }
            o.add_to_album(Plan { files, ..plan }, done);
        });
    }

    /// Those of `paths` whose files are there, for something done with files. None (and that is said):
    /// there are none.
    pub(super) fn those_there(self: &Rc<Self>, mut paths: Vec<PathBuf>) -> Option<Vec<PathBuf>> {
        let missing = library::missing_of(&self.conn, &paths).unwrap_or_default();
        paths.retain(|p| !missing.contains(p));
        if paths.is_empty() {
            let missing: Vec<PathBuf> = missing.into_iter().collect();
            self.tell_missing(&missing);
            return None;
        }
        Some(paths)
    }

    /// Says that these pictures' files are missing; one can be pointed out.
    pub fn tell_missing(self: &Rc<Self>, paths: &[PathBuf]) {
        let [one] = paths else {
            return self.tell(&tn!("albums.missing_many", paths.len()));
        };
        let text = t!("albums.missing_one", name = name_of(one));
        let toast = toast(&text).button_label(t!("menu.find_file")).timeout(10).build();
        let (weak, path) = (Rc::downgrade(self), one.clone());
        toast.connect_button_clicked(move |_| {
            if let Some(o) = weak.upgrade() {
                o.find_file(&path);
            }
        });
        self.toast(toast);
    }

    /// Lets the user point out where a missing picture's file is now.
    pub(super) fn find_file(self: &Rc<Self>, missing: &Path) {
        let is_missing =
            library::missing_of(&self.conn, &[missing.to_path_buf()]).is_ok_and(|m| !m.is_empty());
        if !is_missing {
            return self.tell(&t!("albums.not_missing", name = name_of(missing)));
        }
        let dialog = gtk::FileDialog::builder()
            .title(t!("albums.find_title", name = name_of(missing)))
            .accept_label(t!("common.choose"))
            .modal(true)
            .build();
        if let Some(dir) = library::path_before(missing).ancestors().skip(1).find(|d| d.is_dir()) {
            dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
        }
        let (weak, missing) = (Rc::downgrade(self), missing.to_path_buf());
        glib::spawn_future_local(async move {
            let Some(o) = weak.upgrade() else { return };
            let chosen = dialog.open_future(Some(&o.window)).await.ok().and_then(|f| f.path());
            if let Some(chosen) = chosen {
                o.point_to(missing, chosen);
            }
        });
    }

    /// The missing picture's file is `chosen`: its places in albums, and its marks, are that one's.
    pub fn point_to(self: &Rc<Self>, missing: PathBuf, chosen: PathBuf) {
        let name = name_of(&missing);
        let change = move |c: &Connection| {
            Ok(match add_to_album::place_of(c, &chosen, &library::temporary_places())? {
                Ok(file) => Ok(library::point_to(c, &missing, &file)?.map(|before| (file, before))),
                Err(e) => Err(e.to_string()),
            })
        };
        self.write(change, move |o, r| {
            let text = match r {
                Ok(Ok(Some((file, before)))) => {
                    let text = t!("albums.found", name = name, file = name_of(&file));
                    o.tell_done(&text, undo::Step::PointedTo(before));
                    o.changed(Change::Outside);
                    return o.changed(Change::Marks);
                }
                Ok(Ok(None)) => t!("add_to_album.unreadable", name = name),
                Ok(Err(e)) => e,
                Err(e) => t!("marks.couldnt_save", error = e),
            };
            o.tell(&text);
        });
    }

    /// Asks for a name, then calls `done` with it (cleaned up). For new and renamed albums.
    pub fn ask_name(&self, heading: &str, button: &str, start: &str, done: impl Fn(String) + 'static) {
        let dialog = adw::AlertDialog::new(Some(heading), None);
        let entry = gtk::Entry::builder().text(start).activates_default(true).build();
        entry.update_property(&[gtk::accessible::Property::Label(&t!("common.name"))]);
        dialog.set_extra_child(Some(&entry));
        dialog.add_responses(&[("cancel", &t!("common.cancel")), ("ok", button)]);
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("ok"));
        dialog.set_close_response("cancel");
        ui::whole_buttons(&dialog);
        let e = entry.clone();
        dialog.connect_response(None, move |_, r| {
            if r == "ok" {
                if let Some(name) = library::clean_name(&e.text()) {
                    done(name);
                }
            }
        });
        dialog.present(Some(&self.window));
        entry.grab_focus();
    }

    /// A new album holding `paths` (a folder's pictures, in the order shown), named by the user
    /// (the folder's name to start with); Undo takes it away again.
    pub fn album_from_folder(self: &Rc<Self>, folder: &Path, paths: Vec<PathBuf>) {
        let start = name_of(folder);
        let weak = Rc::downgrade(self);
        self.ask_name(
            &t!("albums.from_folder_title", name = start),
            &t!("albums.make"),
            &start,
            move |name| {
                let Some(o) = weak.upgrade() else { return };
                let (album, paths) = (name.clone(), paths.clone());
                let change = move |c: &Connection| {
                    let Some(id) = library::create_album_in(c, &album, None)? else { return Ok(None) };
                    Ok(Some((id, library::add_to_album_listed(c, id, &paths)?)))
                };
                o.write(change, move |o, r| match r {
                    Ok(None) => o.tell(&t!("albums.name_taken_short")),
                    Ok(Some((id, added))) => {
                        let text = t!("albums.from_folder_done", name = name, pictures = count(added.len()));
                        o.tell_done(&text, undo::Step::IntoAlbum { album: id, paths: added, made: true });
                        o.changed(Change::Marks);
                    }
                    Err(e) => o.tell(&t!("albums.couldnt_make", error = e)),
                });
            },
        );
    }
}
