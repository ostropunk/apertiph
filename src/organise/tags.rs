//! The tags dialog: tags on the chosen pictures, added and taken off.

use super::*;

impl Organiser {
    /// Tagging `targets` with `name`: those without it get it (None: all have it already).
    fn tag_step(&self, targets: &[PathBuf], name: &str) -> Option<undo::Step> {
        let name = library::clean_name(name)?;
        let had = library::with_tag(&self.conn, targets, &name).unwrap_or_default();
        let paths: Vec<PathBuf> = targets.iter().filter(|p| !had.contains(p)).cloned().collect();
        (!paths.is_empty()).then_some(undo::Step::Tagged { name, paths })
    }

    pub(super) fn tags_dialog(self: &Rc<Self>, targets: Vec<PathBuf>) {
        let title = if targets.len() == 1 {
            t!("tags.title_one", name = name_of(&targets[0]))
        } else {
            t!("tags.title_many", pictures = count(targets.len()))
        };
        let dialog = adw::Dialog::builder().title(&title).content_width(420).build();
        let entry = adw::EntryRow::builder().title(t!("tags.new_tag")).show_apply_button(true).build();
        let on = adw::PreferencesGroup::builder().title(t!("tags.tags")).build();
        let other = adw::PreferencesGroup::builder()
            .title(t!("tags.other"))
            .description(t!("tags.other_note"))
            .build();
        let page = adw::PreferencesPage::new();
        let add_group = adw::PreferencesGroup::new();
        add_group.add(&entry);
        page.add(&add_group);
        page.add(&on);
        page.add(&other);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&page));
        dialog.set_child(Some(&toolbar));

        // Lists rebuilt after every change.
        let rows: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::default();
        let fill: Refill = Rc::default();
        let (weak, f2, targets2) = (Rc::downgrade(self), fill.clone(), targets.clone());
        *fill.borrow_mut() = Some(Box::new(move || {
            let Some(o) = weak.upgrade() else { return };
            for r in rows.borrow_mut().drain(..) {
                if let Some(g) =
                    r.ancestor(adw::PreferencesGroup::static_type()).and_downcast::<adw::PreferencesGroup>()
                {
                    g.remove(&r);
                }
            }
            let mine = library::tags_of(&o.conn, &targets2).unwrap_or_default();
            let n = targets2.len();
            for (tag, k) in &mine {
                let row = adw::ActionRow::builder().title(glib::markup_escape_text(tag)).build();
                if *k < n {
                    row.set_subtitle(&format!("On {k} of {n}"));
                }
                let b = gtk::Button::builder()
                    .icon_name("list-remove-symbolic")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build();
                b.set_tooltip_text(Some(&t!("tags.remove", name = tag)));
                b.update_property(&[gtk::accessible::Property::Label(&t!("tags.remove_spoken", name = tag))]);
                let (w, f, t, tag) = (Rc::downgrade(&o), f2.clone(), targets2.clone(), tag.clone());
                b.connect_clicked(move |_| {
                    let Some(o) = w.upgrade() else { return };
                    let had = library::with_tag(&o.conn, &t, &tag).unwrap_or_default();
                    let step =
                        (!had.is_empty()).then(|| undo::Step::Untagged { name: tag.clone(), paths: had });
                    let r = library::remove_tag(&o.conn, &t, &tag);
                    o.report(r, &t, step, |_| t!("tags.removed", name = tag));
                    if let Some(f) = f.borrow().as_ref() {
                        f();
                    }
                });
                row.add_suffix(&b);
                on.add(&row);
                rows.borrow_mut().push(row);
            }
            on.set_description(mine.is_empty().then(|| t!("common.none_yet")).as_deref());
            let others: Vec<library::Named> = library::tags(&o.conn)
                .unwrap_or_default()
                .into_iter()
                .filter(|t| !mine.iter().any(|(m, k)| m == &t.name && *k == n))
                .take(40)
                .collect();
            other.set_visible(!others.is_empty());
            for t in others {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&t.name))
                    .activatable(true)
                    .build();
                let b = gtk::Button::builder()
                    .icon_name("list-add-symbolic")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build();
                b.set_tooltip_text(Some(&t!("tags.add", name = t.name)));
                b.update_property(&[gtk::accessible::Property::Label(&t!("tags.add_spoken", name = t.name))]);
                row.add_suffix(&b);
                row.set_activatable_widget(Some(&b));
                let (w, f, tg, name) = (Rc::downgrade(&o), f2.clone(), targets2.clone(), t.name.clone());
                b.connect_clicked(move |_| {
                    let Some(o) = w.upgrade() else { return };
                    let step = o.tag_step(&tg, &name);
                    let r = library::add_tag(&o.conn, &tg, &name);
                    o.report(r, &tg, step, |k| t!("tags.tagged", name = name, pictures = count(k)));
                    if let Some(f) = f.borrow().as_ref() {
                        f();
                    }
                });
                other.add(&row);
                rows.borrow_mut().push(row);
            }
        }));
        if let Some(f) = fill.borrow().as_ref() {
            f();
        }
        let (weak, f) = (Rc::downgrade(self), fill.clone());
        entry.connect_apply(move |e| {
            let Some(o) = weak.upgrade() else { return };
            let text = e.text().to_string();
            if library::clean_name(&text).is_none() {
                return;
            }
            let step = o.tag_step(&targets, &text);
            let r = library::add_tag(&o.conn, &targets, &text);
            o.report(r, &targets, step, |k| {
                t!("tags.tagged", name = library::clean_name(&text).unwrap_or_default(), pictures = count(k))
            });
            e.set_text("");
            if let Some(f) = f.borrow().as_ref() {
                f();
            }
        });
        dialog.present(Some(&self.window));
        entry.grab_focus();
    }
}
