//! Albums: the "Add to Album" dialog, the question about pictures from outside the library,
//! and asking for an album's name.

use super::*;

impl Organiser {
    /// Asks which album `plan.files` go into (its `album` is left out); the rest of the plan
    /// (copy or move, into where) as it is. `done` gets what came of it, a cancel too.
    pub fn album_dialog(self: &Rc<Self>, plan: Plan, done: Option<BringDone>) {
        // `done` is used once: by the album picked, or by closing the dialog.
        let done = Rc::new(RefCell::new(done));
        let dialog = adw::Dialog::builder()
            .title(tn!("albums.add_title", plan.files.len()))
            .content_width(420)
            .build();
        let entry = adw::EntryRow::builder().title(t!("albums.new_album")).show_apply_button(true).build();
        let page = adw::PreferencesPage::new();
        let new_group = adw::PreferencesGroup::new();
        new_group.add(&entry);
        page.add(&new_group);
        let list = adw::PreferencesGroup::builder().title(t!("albums.albums")).build();
        let albums = library::albums(&self.conn).unwrap_or_default();
        if albums.is_empty() {
            list.set_description(Some(&t!("albums.none_yet")));
        }
        for a in albums {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&a.name))
                .subtitle(count(a.count))
                .activatable(true)
                .build();
            // A button in the row, pressed by the row too: a row alone gives a screen reader nothing
            // to press.
            let add = ui::row_button(
                "list-add-symbolic",
                &t!("albums.add_to", name = a.name),
                &t!("albums.add_to_spoken", name = a.name),
            );
            ui::row_presses(&row, &add);
            let (weak, d, plan, done) = (Rc::downgrade(self), dialog.clone(), plan.clone(), done.clone());
            add.connect_clicked(move |_| {
                let Some(o) = weak.upgrade() else { return };
                let done = done.borrow_mut().take();
                d.close();
                o.bring_in(Plan { album: a.name.clone(), ..plan.clone() }, done);
            });
            list.add(&row);
        }
        page.add(&list);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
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
            match library::album_named(&o.conn, &name) {
                _ if library::clean_name(&name).is_none() => o.tell(&t!("albums.needs_name")),
                Ok(Some(_)) => o.tell(&t!("albums.name_taken")),
                Ok(None) => {
                    let done = done.borrow_mut().take();
                    d.close();
                    o.bring_in(Plan { album: name, ..plan.clone() }, done);
                }
                Err(e) => o.tell(&t!("albums.couldnt_make", error = e)),
            }
        });
        dialog.present(Some(&self.window));
        entry.grab_focus();
    }

    /// Pictures from outside the library: copy or move them into a library folder (which can be
    /// changed), or add their folders.
    pub(super) fn ask_how(
        self: &Rc<Self>,
        plan: Plan,
        outside: Vec<PathBuf>,
        folder: Option<PathBuf>,
        done: Option<BringDone>,
    ) {
        let heading = if outside.len() == 1 {
            t!("albums.outside_one", name = name_of(&outside[0]))
        } else {
            tn!("albums.outside_many", outside.len())
        };
        let album = library::clean_name(&plan.album).unwrap_or_default();
        let body = tn!("albums.outside_body", outside.len(), album = album);
        let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
        let folder = Rc::new(RefCell::new(folder));
        let row = adw::ActionRow::builder().title(t!("albums.into")).build();
        let shown = |f: &Option<PathBuf>| match f {
            Some(f) => f.display().to_string(),
            None => t!("albums.no_library_folder"),
        };
        row.set_subtitle(&glib::markup_escape_text(&shown(&folder.borrow())));
        let change = gtk::Button::builder().label(t!("albums.change")).valign(gtk::Align::Center).build();
        change.update_property(&[gtk::accessible::Property::Label(&t!("albums.change_folder"))]);
        row.add_suffix(&change);
        let list = gtk::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk::SelectionMode::None)
            .build();
        list.append(&row);
        dialog.set_extra_child(Some(&list));
        let dirs = outside.iter().filter_map(|f| f.parent()).collect::<std::collections::HashSet<_>>().len();
        dialog.add_responses(&[
            ("cancel", &t!("common.cancel")),
            ("add-folder", &tn!("albums.add_folders", dirs)),
            ("move", &t!("albums.move")),
            ("copy", &t!("albums.copy")),
        ]);
        let default = match plan.how {
            Some(How::Move) => "move",
            Some(How::AddFolder) => "add-folder",
            _ => "copy",
        };
        // the button Return takes is the one that looks it
        dialog.set_response_appearance(default, adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some(default));
        dialog.set_close_response("cancel");
        let enable = {
            let d = dialog.clone();
            move |on: bool| {
                d.set_response_enabled("copy", on);
                d.set_response_enabled("move", on);
            }
        };
        enable(folder.borrow().is_some());
        {
            let (weak, folder, row, enable) =
                (Rc::downgrade(self), folder.clone(), row.clone(), enable.clone());
            change.connect_clicked(move |b| {
                let Some(o) = weak.upgrade() else { return };
                let picker = gtk::FileDialog::builder()
                    .title(t!("albums.copy_or_move_into"))
                    .accept_label(t!("common.choose"))
                    .modal(true)
                    .build();
                if let Some(f) = folder.borrow().as_ref() {
                    picker.set_initial_folder(Some(&gio::File::for_path(f)));
                }
                let (folder, row, enable) = (folder.clone(), row.clone(), enable.clone());
                let parent =
                    b.root().and_downcast::<gtk::Window>().unwrap_or_else(|| o.window.clone().upcast());
                glib::spawn_future_local(async move {
                    let Some(dest) =
                        picker.select_folder_future(Some(&parent)).await.ok().and_then(|f| f.path())
                    else {
                        return;
                    };
                    let roots = library::roots(&o.conn).unwrap_or_default();
                    if library::path_in(&roots, &dest).is_none() {
                        o.tell(&t!("albums.folder_outside", name = name_of(&dest)));
                        return;
                    }
                    row.set_subtitle(&glib::markup_escape_text(&dest.display().to_string()));
                    *folder.borrow_mut() = Some(dest);
                    enable(true);
                });
            });
        }
        // `done` is used once, by whichever response comes.
        let done = Rc::new(RefCell::new(done));
        let weak = Rc::downgrade(self);
        dialog.connect_response(None, move |_, r| {
            let Some(o) = weak.upgrade() else { return };
            let done = done.borrow_mut().take();
            let how = match r {
                "copy" => How::Copy,
                "move" => How::Move,
                "add-folder" => How::AddFolder,
                _ => {
                    if let Some(d) = done {
                        d(Err(t!("albums.cancelled")));
                    }
                    return;
                }
            };
            let to = if how == How::AddFolder { None } else { folder.borrow().clone() };
            o.bring_in(Plan { how: Some(how), to, ..plan.clone() }, done);
        });
        dialog.present(Some(&self.window));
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
                    let Some(id) = library::create_album(c, &album)? else { return Ok(None) };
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
