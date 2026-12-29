//! The info panel (`i`): file, picture and what the library knows about it.

use super::*;

impl Viewer {
    /// Fills the panel if it is open. (When it opens, `refresh_info` does it.)
    pub(super) fn update_info_panel(&self, info: Option<&PictureInfo>) {
        if self.info_split_view.shows_sidebar() {
            self.fill_info_panel(info);
        }
    }

    fn fill_info_panel(&self, info: Option<&PictureInfo>) {
        while let Some(child) = self.info_box.first_child() {
            self.info_box.remove(&child);
        }
        if let (Some(path), Some(_)) = (self.current_path(), info) {
            let marks_group = adw::PreferencesGroup::builder().title(t!("info.in_library")).build();
            match library::marks_of(&self.conn, &path).ok().flatten() {
                Some(marks) => {
                    if marks.is_outside {
                        marks_group.set_description(Some(&t!("info.outside")));
                    }
                    let row = |name: String, value: String| {
                        adw::ActionRow::builder()
                            .title(&name)
                            .subtitle(glib::markup_escape_text(&value))
                            .subtitle_selectable(true)
                            .css_classes(["property"])
                            .build()
                    };
                    let list_text = |items: &[String]| {
                        if items.is_empty() { t!("info.none") } else { items.join(&t!("info.list_comma")) }
                    };
                    let rating_text =
                        if marks.rating == 0 { t!("info.none") } else { tn!("menu.stars", marks.rating) };
                    marks_group.add(&row(t!("menu.rating"), rating_text));
                    let favourite_text = if marks.is_favourite { t!("info.yes") } else { t!("info.no") };
                    marks_group.add(&row(t!("menu.favourite"), favourite_text));
                    marks_group.add(&row(t!("tags.tags"), list_text(&marks.tags)));
                    marks_group.add(&row(t!("albums.albums"), list_text(&marks.albums)));
                }
                None => marks_group.set_description(Some(&t!("info.not_in_library"))),
            }
            self.info_box.append(&marks_group);
        }
        let info_group = adw::PreferencesGroup::builder().title(t!("viewer.information")).build();
        match info {
            Some(info) => {
                for (name, value) in &info.fields {
                    let row = adw::ActionRow::builder()
                        .title(t!(&format!("info.field.{name}")))
                        .subtitle(glib::markup_escape_text(value))
                        .subtitle_selectable(true)
                        .css_classes(["property"])
                        .build();
                    info_group.add(&row);
                }
            }
            None => info_group.set_description(Some(&t!("info.nothing_open"))),
        }
        self.info_box.append(&info_group);
    }

    /// Fills the info panel again: it has opened, or marks may have changed.
    pub(super) fn refresh_info(&self) {
        let Some(path) = self.current_path() else { return self.update_info_panel(None) };
        let info = match self.cache.borrow().get(&path) {
            Some(CacheEntry::Ready(picture)) => picture.info.clone(),
            Some(CacheEntry::Failed(_, info)) => info.clone(),
            None => return,
        };
        self.update_info_panel(Some(&info));
    }
}
