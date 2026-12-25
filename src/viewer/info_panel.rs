//! The info panel (`i`): file, picture and what the library knows about it.

use super::*;

impl Viewer {
    /// What the panel says, if it is open (when it opens: `refresh_info`).
    pub(super) fn set_info(&self, info: Option<&Info>) {
        if self.split.shows_sidebar() {
            self.fill_panel(info);
        }
    }

    fn fill_panel(&self, info: Option<&Info>) {
        while let Some(c) = self.info_box.first_child() {
            self.info_box.remove(&c);
        }
        if let (Some(path), Some(_)) = (self.current(), info) {
            let marks_group = adw::PreferencesGroup::builder().title(t!("info.in_library")).build();
            match library::marks(&self.conn, &path).ok().flatten() {
                Some(m) => {
                    if m.outside {
                        marks_group.set_description(Some(&t!("info.outside")));
                    }
                    let row = |k: String, v: String| {
                        adw::ActionRow::builder()
                            .title(&k)
                            .subtitle(glib::markup_escape_text(&v))
                            .subtitle_selectable(true)
                            .css_classes(["property"])
                            .build()
                    };
                    let list = |l: &[String]| {
                        if l.is_empty() { t!("info.none") } else { l.join(&t!("info.list_comma")) }
                    };
                    let rating = if m.rating == 0 { t!("info.none") } else { tn!("menu.stars", m.rating) };
                    marks_group.add(&row(t!("menu.rating"), rating));
                    let fav = if m.favourite { t!("info.yes") } else { t!("info.no") };
                    marks_group.add(&row(t!("menu.favourite"), fav));
                    marks_group.add(&row(t!("tags.tags"), list(&m.tags)));
                    marks_group.add(&row(t!("albums.albums"), list(&m.albums)));
                }
                None => marks_group.set_description(Some(&t!("info.not_in_library"))),
            }
            self.info_box.append(&marks_group);
        }
        let group = adw::PreferencesGroup::builder().title(t!("viewer.information")).build();
        match info {
            Some(info) => {
                for (k, v) in &info.fields {
                    let row = adw::ActionRow::builder()
                        .title(t!(&format!("info.field.{k}")))
                        .subtitle(glib::markup_escape_text(v))
                        .subtitle_selectable(true)
                        .css_classes(["property"])
                        .build();
                    group.add(&row);
                }
            }
            None => group.set_description(Some(&t!("info.nothing_open"))),
        }
        self.info_box.append(&group);
    }

    /// The info panel again (it opened, or marks may have changed).
    pub(super) fn refresh_info(&self) {
        let Some(path) = self.current() else { return self.set_info(None) };
        let info = match self.cache.borrow().get(&path) {
            Some(Entry::Ready(l)) => l.info.clone(),
            Some(Entry::Failed(_, info)) => info.clone(),
            None => return,
        };
        self.set_info(Some(&info));
    }
}
