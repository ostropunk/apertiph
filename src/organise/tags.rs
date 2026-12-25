//! The tags dialog: tags on the chosen pictures, added and taken off.

use super::*;

/// The tags on other pictures offered at most; how many more there are is said.
const OTHERS_SHOWN: usize = 40;

/// Shows the dialog's tags as they are now.
fn refill(fill: &Refill) {
    if let Some(f) = fill.borrow().as_ref() {
        f();
    }
}

impl Organiser {
    /// Tags `targets` with `name`, then runs `after`.
    fn tag(self: &Rc<Self>, targets: Vec<PathBuf>, name: &str, after: impl FnOnce() + 'static) {
        let Some(name) = library::clean_name(name) else { return };
        let (paths, tag) = (targets.clone(), name.clone());
        let change = move |c: &Connection| {
            // Undo takes it from those that didn't have it (None: all did).
            let had = library::with_tag(c, &paths, &tag)?;
            let new: Vec<PathBuf> = paths.iter().filter(|p| !had.contains(p)).cloned().collect();
            let n = library::add_tag(c, &paths, &tag)?;
            Ok((n, (!new.is_empty()).then_some(undo::Step::Tagged { name: tag, paths: new })))
        };
        let shown = targets.clone();
        self.write_marks(targets, change, move |o, r| {
            let id = o.report(r, |k| t!("tags.tagged", name = name, pictures = which(&shown, k)));
            after();
            id
        });
    }

    fn untag(self: &Rc<Self>, targets: Vec<PathBuf>, name: &str, after: impl FnOnce() + 'static) {
        let (paths, tag, name) = (targets.clone(), name.to_string(), name.to_string());
        let change = move |c: &Connection| {
            let had = library::with_tag(c, &paths, &tag)?;
            let n = library::remove_tag(c, &paths, &tag)?;
            Ok((n, (!had.is_empty()).then_some(undo::Step::Untagged { name: tag, paths: had })))
        };
        self.write_marks(targets, change, move |o, r| {
            let id = o.report(r, |_| t!("tags.removed", name = name));
            after();
            id
        });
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
        toolbar.add_top_bar(&ui::dialog_header(&title));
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
                    row.set_subtitle(&t!("tags.on_some", some = k, all = n));
                }
                let b = ui::row_button(
                    "list-remove-symbolic",
                    &t!("tags.remove", name = tag),
                    &t!("tags.remove_spoken", name = tag),
                );
                let (w, f, t, tag) = (Rc::downgrade(&o), f2.clone(), targets2.clone(), tag.clone());
                b.connect_clicked(move |_| {
                    let Some(o) = w.upgrade() else { return };
                    let f = f.clone();
                    o.untag(t.clone(), &tag, move || refill(&f));
                });
                row.add_suffix(&b);
                on.add(&row);
                rows.borrow_mut().push(row);
            }
            on.set_description(mine.is_empty().then(|| t!("common.none_yet")).as_deref());
            let mut others: Vec<library::Named> = library::tags(&o.conn)
                .unwrap_or_default()
                .into_iter()
                .filter(|t| !mine.iter().any(|(m, k)| m == &t.name && *k == n))
                .collect();
            let more = others.len().saturating_sub(OTHERS_SHOWN);
            others.truncate(OTHERS_SHOWN);
            other.set_visible(!others.is_empty());
            for t in others {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&t.name))
                    .activatable(true)
                    .build();
                let b = ui::row_button(
                    "list-add-symbolic",
                    &t!("tags.add", name = t.name),
                    &t!("tags.add_spoken", name = t.name),
                );
                ui::row_presses(&row, &b);
                let (w, f, tg, name) = (Rc::downgrade(&o), f2.clone(), targets2.clone(), t.name.clone());
                b.connect_clicked(move |_| {
                    let Some(o) = w.upgrade() else { return };
                    let f = f.clone();
                    o.tag(tg.clone(), &name, move || refill(&f));
                });
                other.add(&row);
                rows.borrow_mut().push(row);
            }
            if more > 0 {
                let row = adw::ActionRow::builder().title(tn!("tags.more", more)).build();
                other.add(&row);
                rows.borrow_mut().push(row);
            }
        }));
        refill(&fill);
        let (weak, f) = (Rc::downgrade(self), fill.clone());
        entry.connect_apply(move |e| {
            let Some(o) = weak.upgrade() else { return };
            let text = e.text().to_string();
            if library::clean_name(&text).is_none() {
                return;
            }
            let f = f.clone();
            o.tag(targets.clone(), &text, move || refill(&f));
            e.set_text("");
        });
        dialog.present(Some(&self.window));
        entry.grab_focus();
    }
}
