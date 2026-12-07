//! The info panel (`i`): file, picture and what the library knows about it.

use super::*;

impl Viewer {
    pub(super) fn set_info(&self, info: Option<&Info>) {
        while let Some(c) = self.info_box.first_child() {
            self.info_box.remove(&c);
        }
        if let (Some(path), Some(_)) = (self.current(), info) {
            let marks_group = adw::PreferencesGroup::builder().title("In the Library").build();
            match library::marks(&self.conn, &path).ok().flatten() {
                Some(m) => {
                    let row = |k: &str, v: String| {
                        adw::ActionRow::builder()
                            .title(k)
                            .subtitle(glib::markup_escape_text(&v))
                            .subtitle_selectable(true)
                            .css_classes(["property"])
                            .build()
                    };
                    let rating = match m.rating {
                        0 => "None".to_string(),
                        1 => "1 star".to_string(),
                        r => format!("{r} stars"),
                    };
                    marks_group.add(&row("Rating", rating));
                    marks_group.add(&row("Favourite", if m.favourite { "Yes" } else { "No" }.into()));
                    marks_group
                        .add(&row("Tags", if m.tags.is_empty() { "None".into() } else { m.tags.join(", ") }));
                    marks_group.add(&row(
                        "Albums",
                        if m.albums.is_empty() { "None".into() } else { m.albums.join(", ") },
                    ));
                }
                None => marks_group.set_description(Some(
                    "Not in the library: add its folder to rate it, tag it or put it in an album.",
                )),
            }
            self.info_box.append(&marks_group);
        }
        let group = adw::PreferencesGroup::builder().title("Information").build();
        match info {
            Some(info) => {
                for (k, v) in &info.fields {
                    let row = adw::ActionRow::builder()
                        .title(k)
                        .subtitle(glib::markup_escape_text(v))
                        .subtitle_selectable(true)
                        .css_classes(["property"])
                        .build();
                    group.add(&row);
                }
            }
            None => group.set_description(Some("No picture open.")),
        }
        self.info_box.append(&group);
    }

    /// The info panel again (marks may have changed).
    pub(super) fn refresh_info(&self) {
        let Some(path) = self.current() else { return };
        let info = match self.cache.borrow().get(&path) {
            Some(Entry::Ready(l)) => l.info.clone(),
            Some(Entry::Failed(_, info)) => info.clone(),
            None => return,
        };
        self.set_info(Some(&info));
    }
}
