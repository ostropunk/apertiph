//! Writing on the picture: a small field beside the text, which shows on the picture as it is typed.

use super::*;

/// The text being written.
pub(super) struct Writing {
    /// Its place among the items; None: a new one.
    place: Option<usize>,
    item: Item,
    pub popover: gtk::Popover,
}

#[cfg(test)]
impl Writing {
    pub fn item(&self) -> &Item {
        &self.item
    }
}

impl Editor {
    /// Writes in the chosen text. False: none is chosen.
    pub(super) fn write_chosen(self: &Rc<Self>) -> bool {
        let Some((i, text @ Item::Text { .. })) = self.chosen_item() else { return false };
        self.write(Some(i), text);
        true
    }

    /// Opens the field for a text: the one at `place`, or a new one.
    pub(super) fn write(self: &Rc<Self>, place: Option<usize>, item: Item) {
        let Item::Text { text, .. } = &item else { return };
        if self.writing.borrow().is_some() {
            return;
        }
        let field = gtk::TextView::builder()
            .accepts_tab(false)
            .wrap_mode(gtk::WrapMode::None)
            .left_margin(9)
            .right_margin(9)
            .top_margin(9)
            .bottom_margin(9)
            .width_request(240)
            .build();
        field.update_property(&[gtk::accessible::Property::Label(&t!("edit.text"))]);
        field.buffer().set_text(text);
        field.buffer().select_range(&field.buffer().start_iter(), &field.buffer().end_iter());
        let scroll = gtk::ScrolledWindow::builder()
            .child(&field)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .max_content_width(480)
            .max_content_height(240)
            .css_classes(["card"])
            .build();
        let hint =
            gtk::Label::builder().label(t!("edit.write_hint")).css_classes(["dim-label", "caption"]).build();
        let inside = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
        inside.append(&scroll);
        inside.append(&hint);
        let popover = gtk::Popover::builder().child(&inside).position(gtk::PositionType::Bottom).build();
        popover.set_parent(&self.widgets.over);

        // Return is done; Shift+Return a new line. After an input method, which may want it.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (weak, f) = (Rc::downgrade(self), field.downgrade());
        keys.connect_key_pressed(move |keys, key, _, state| {
            let (Some(e), Some(f)) = (weak.upgrade(), f.upgrade()) else { return glib::Propagation::Proceed };
            if !matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
                || state.contains(gdk::ModifierType::SHIFT_MASK)
            {
                return glib::Propagation::Proceed;
            }
            let taken = keys.current_event().is_some_and(|event| f.im_context_filter_keypress(&event));
            if !taken {
                e.finish_writing();
            }
            glib::Propagation::Stop
        });
        field.add_controller(keys);

        let weak = Rc::downgrade(self);
        field.buffer().connect_changed(move |b| {
            if let Some(e) = weak.upgrade() {
                e.written(b.text(&b.start_iter(), &b.end_iter(), false).as_str());
            }
        });
        let weak = Rc::downgrade(self);
        popover.connect_closed(move |closed| {
            let Some(e) = weak.upgrade() else { return };
            let this = e.writing.borrow().as_ref().is_some_and(|w| w.popover == *closed);
            if this {
                e.finish_writing();
            }
        });
        *self.writing.borrow_mut() = Some(Writing { place, item, popover: popover.clone() });
        self.show_writing();
        self.update();
        popover.popup();
        field.grab_focus();
    }

    fn written(&self, new: &str) {
        if let Some(Item::Text { text, .. }) = self.writing.borrow_mut().as_mut().map(|w| &mut w.item) {
            *text = new.to_string();
        }
        self.show_writing();
    }

    /// The text so far on the picture, and the field beside it.
    fn show_writing(&self) {
        let writing = self.writing.borrow();
        let Some(w) = writing.as_ref() else { return };
        self.preview(w.place, &w.item);
        let (Item::Text { at, size, .. }, Some((left, top, scale))) =
            (&w.item, self.widgets.canvas.placement())
        else {
            return;
        };
        let empty = Rect { x: at.x, y: at.y - size, w: 1.0, h: *size };
        let r = w.item.bounds().filter(|b| b.w > 0.0).unwrap_or(empty);
        let place = |v: f64, start: f64| (start + v * scale) as i32;
        let (x, y) = (place(r.x, left), place(r.y, top));
        w.popover.set_pointing_to(Some(&gdk::Rectangle::new(
            x,
            y,
            (place(r.x + r.w, left) - x).max(1),
            (place(r.y + r.h, top) - y + 6).max(1),
        )));
    }

    /// Puts what was written on the picture, one step for all of it. Nothing written: no text.
    pub(super) fn finish_writing(self: &Rc<Self>) {
        let Some(Writing { place, item, popover }) = self.writing.take() else { return };
        // Not while it is closing.
        glib::idle_add_local_once(move || popover.unparent());
        let nothing = matches!(&item, Item::Text { text, .. } if text.trim().is_empty());
        if nothing {
            self.choose(place);
            self.delete();
        } else if place.is_some() {
            self.choose(place);
            self.replace(item, false);
        } else {
            self.add(item);
        }
        self.end_preview();
        self.update();
        self.widgets.canvas.grab_focus();
    }
}
