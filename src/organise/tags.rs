//! The tags dialog: tags on the chosen pictures, added and taken off.

use super::*;

/// The most tags of other pictures that the dialog offers. A row says how many more there are.
const OTHER_TAGS_LIMIT: usize = 40;

/// Fills the dialog's lists again with the tags as they are now.
fn refill_tag_rows(refiller: &TagRowsRefiller) {
    if let Some(refill) = refiller.borrow().as_ref() {
        refill();
    }
}

impl Organiser {
    /// Gives `pictures` the tag `name`, then calls `on_done` (also if it failed).
    /// Does nothing if the name is empty.
    fn add_tag(self: &Rc<Self>, pictures: Vec<PathBuf>, name: &str, on_done: impl FnOnce() + 'static) {
        let Some(name) = library::clean_name(name) else { return };
        let (paths, tag_name) = (pictures.clone(), name.clone());
        let change = move |conn: &Connection| {
            // Undo must take the tag only from pictures that didn't have it before. If all had it, there is
            // nothing to undo.
            let already_tagged = library::pictures_with_tag(conn, &paths, &tag_name)?;
            let newly_tagged: Vec<PathBuf> =
                paths.iter().filter(|path| !already_tagged.contains(path)).cloned().collect();
            let count = library::add_tag(conn, &paths, &tag_name)?;
            Ok((
                count,
                (!newly_tagged.is_empty())
                    .then_some(undo::UndoStep::Tagged { name: tag_name, paths: newly_tagged }),
            ))
        };
        let reported_pictures = pictures.clone();
        self.change_marks(pictures, change, move |organiser, result| {
            let change_id = organiser.report_marks_result(result, |count| {
                t!("tags.tagged", name = name, pictures = describe_pictures(&reported_pictures, count))
            });
            on_done();
            change_id
        });
    }

    fn remove_tag(self: &Rc<Self>, pictures: Vec<PathBuf>, name: &str, on_done: impl FnOnce() + 'static) {
        let (paths, tag_name, name) = (pictures.clone(), name.to_string(), name.to_string());
        let change = move |conn: &Connection| {
            let tagged_pictures = library::pictures_with_tag(conn, &paths, &tag_name)?;
            let count = library::remove_tag(conn, &paths, &tag_name)?;
            Ok((
                count,
                (!tagged_pictures.is_empty())
                    .then_some(undo::UndoStep::Untagged { name: tag_name, paths: tagged_pictures }),
            ))
        };
        self.change_marks(pictures, change, move |organiser, result| {
            let change_id = organiser.report_marks_result(result, |_| t!("tags.removed", name = name));
            on_done();
            change_id
        });
    }

    pub(super) fn open_tags_dialog(self: &Rc<Self>, pictures: Vec<PathBuf>) {
        let title = if pictures.len() == 1 {
            t!("tags.title_one", name = name_of(&pictures[0]))
        } else {
            t!("tags.title_many", pictures = picture_count_text(pictures.len()))
        };
        let dialog = adw::Dialog::builder().title(&title).content_width(420).build();
        let new_tag_row = adw::EntryRow::builder().title(t!("tags.new_tag")).show_apply_button(true).build();
        let tags_group = adw::PreferencesGroup::builder().title(t!("tags.tags")).build();
        let other_tags_group = adw::PreferencesGroup::builder()
            .title(t!("tags.other"))
            .description(t!("tags.other_note"))
            .build();
        let page = adw::PreferencesPage::new();
        let new_tag_group = adw::PreferencesGroup::new();
        new_tag_group.add(&new_tag_row);
        page.add(&new_tag_group);
        page.add(&tags_group);
        page.add(&other_tags_group);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&ui::dialog_header(&title));
        toolbar.set_content(Some(&page));
        dialog.set_child(Some(&toolbar));

        // Lists rebuilt after every change.
        let tag_rows: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::default();
        let refiller: TagRowsRefiller = Rc::default();
        let (weak, refiller_for_rows, pictures_for_rows) =
            (Rc::downgrade(self), refiller.clone(), pictures.clone());
        *refiller.borrow_mut() = Some(Box::new(move || {
            let Some(organiser) = weak.upgrade() else { return };
            for row in tag_rows.borrow_mut().drain(..) {
                if let Some(group) =
                    row.ancestor(adw::PreferencesGroup::static_type()).and_downcast::<adw::PreferencesGroup>()
                {
                    group.remove(&row);
                }
            }
            let tags_on_pictures = library::tags_of(&organiser.conn, &pictures_for_rows).unwrap_or_default();
            let picture_count = pictures_for_rows.len();
            for (tag, tagged_count) in &tags_on_pictures {
                let row = adw::ActionRow::builder().title(glib::markup_escape_text(tag)).build();
                if *tagged_count < picture_count {
                    row.set_subtitle(&t!("tags.on_some", some = tagged_count, all = picture_count));
                }
                let remove_button = ui::row_button(
                    "list-remove-symbolic",
                    &t!("tags.remove", name = tag),
                    &t!("tags.remove_spoken", name = tag),
                );
                let (weak, refiller, pictures, tag) = (
                    Rc::downgrade(&organiser),
                    refiller_for_rows.clone(),
                    pictures_for_rows.clone(),
                    tag.clone(),
                );
                remove_button.connect_clicked(move |_| {
                    let Some(organiser) = weak.upgrade() else { return };
                    let refiller = refiller.clone();
                    organiser.remove_tag(pictures.clone(), &tag, move || refill_tag_rows(&refiller));
                });
                row.add_suffix(&remove_button);
                tags_group.add(&row);
                tag_rows.borrow_mut().push(row);
            }
            tags_group.set_description(tags_on_pictures.is_empty().then(|| t!("common.none_yet")).as_deref());
            let mut other_tags: Vec<library::TagOrAlbum> = library::all_tags(&organiser.conn)
                .unwrap_or_default()
                .into_iter()
                .filter(|tag| {
                    !tags_on_pictures
                        .iter()
                        .any(|(name, tagged_count)| name == &tag.name && *tagged_count == picture_count)
                })
                .collect();
            let hidden_count = other_tags.len().saturating_sub(OTHER_TAGS_LIMIT);
            other_tags.truncate(OTHER_TAGS_LIMIT);
            other_tags_group.set_visible(!other_tags.is_empty());
            for tag in other_tags {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&tag.name))
                    .activatable(true)
                    .build();
                let add_button = ui::row_button(
                    "list-add-symbolic",
                    &t!("tags.add", name = tag.name),
                    &t!("tags.add_spoken", name = tag.name),
                );
                ui::add_row_button(&row, &add_button);
                let (weak, refiller, pictures, name) = (
                    Rc::downgrade(&organiser),
                    refiller_for_rows.clone(),
                    pictures_for_rows.clone(),
                    tag.name.clone(),
                );
                add_button.connect_clicked(move |_| {
                    let Some(organiser) = weak.upgrade() else { return };
                    let refiller = refiller.clone();
                    organiser.add_tag(pictures.clone(), &name, move || refill_tag_rows(&refiller));
                });
                other_tags_group.add(&row);
                tag_rows.borrow_mut().push(row);
            }
            if hidden_count > 0 {
                let row = adw::ActionRow::builder().title(tn!("tags.more", hidden_count)).build();
                other_tags_group.add(&row);
                tag_rows.borrow_mut().push(row);
            }
        }));
        refill_tag_rows(&refiller);
        let (weak, refiller_for_entry) = (Rc::downgrade(self), refiller.clone());
        new_tag_row.connect_apply(move |row| {
            let Some(organiser) = weak.upgrade() else { return };
            let text = row.text().to_string();
            if library::clean_name(&text).is_none() {
                return;
            }
            let refiller = refiller_for_entry.clone();
            organiser.add_tag(pictures.clone(), &text, move || refill_tag_rows(&refiller));
            row.set_text("");
        });
        dialog.present(Some(&self.window));
        new_tag_row.grab_focus();
    }
}
