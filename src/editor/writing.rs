//! Writing on the picture: a small field beside the text, which shows on the picture as it is typed.

use super::*;

/// The text being written.
pub(super) struct TextBeingWritten {
    /// Its place among the items; None: a new one.
    index: Option<usize>,
    item: Item,
    pub popover: gtk::Popover,
}

#[cfg(test)]
impl TextBeingWritten {
    pub fn item(&self) -> &Item {
        &self.item
    }
}

impl Editor {
    /// Writes in the chosen text. False: none is chosen.
    pub(super) fn write_in_chosen_text(self: &Rc<Self>) -> bool {
        let Some((index, text_item @ Item::Text { .. })) = self.chosen_item() else { return false };
        self.open_text_field(Some(index), text_item);
        true
    }

    /// Opens the field for a text: the one at `index` among the items, or a new one.
    pub(super) fn open_text_field(self: &Rc<Self>, index: Option<usize>, item: Item) {
        let Item::Text { text, .. } = &item else { return };
        if self.text_being_written.borrow().is_some() {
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
        let scrolled_window = gtk::ScrolledWindow::builder()
            .child(&field)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .max_content_width(480)
            .max_content_height(240)
            .css_classes(["card"])
            .build();
        let hint =
            gtk::Label::builder().label(t!("edit.write_hint")).css_classes(["dim-label", "caption"]).build();
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
        content.append(&scrolled_window);
        content.append(&hint);
        let popover = gtk::Popover::builder().child(&content).position(gtk::PositionType::Bottom).build();
        popover.set_parent(&self.widgets.canvas_overlay);

        // Return ends the text, Shift+Return makes a new line. An input method gets the key first, as it
        // may need it.
        let key_controller = gtk::EventControllerKey::new();
        key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (weak, weak_field) = (Rc::downgrade(self), field.downgrade());
        key_controller.connect_key_pressed(move |controller, key, _, modifiers| {
            let (Some(editor), Some(field)) = (weak.upgrade(), weak_field.upgrade()) else {
                return glib::Propagation::Proceed;
            };
            if !matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
                || modifiers.contains(gdk::ModifierType::SHIFT_MASK)
            {
                return glib::Propagation::Proceed;
            }
            let is_taken_by_input_method =
                controller.current_event().is_some_and(|event| field.im_context_filter_keypress(&event));
            if !is_taken_by_input_method {
                editor.finish_text();
            }
            glib::Propagation::Stop
        });
        field.add_controller(key_controller);

        let weak = Rc::downgrade(self);
        field.buffer().connect_changed(move |buffer| {
            if let Some(editor) = weak.upgrade() {
                editor.update_written_text(
                    buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).as_str(),
                );
            }
        });
        let weak = Rc::downgrade(self);
        popover.connect_closed(move |closed_popover| {
            let Some(editor) = weak.upgrade() else { return };
            let is_own_popover = editor
                .text_being_written
                .borrow()
                .as_ref()
                .is_some_and(|text_being_written| text_being_written.popover == *closed_popover);
            if is_own_popover {
                editor.finish_text();
            }
        });
        *self.text_being_written.borrow_mut() =
            Some(TextBeingWritten { index, item, popover: popover.clone() });
        self.show_text_being_written();
        self.update_controls();
        popover.popup();
        field.grab_focus();
    }

    fn update_written_text(&self, new_text: &str) {
        if let Some(Item::Text { text, .. }) = self
            .text_being_written
            .borrow_mut()
            .as_mut()
            .map(|text_being_written| &mut text_being_written.item)
        {
            *text = new_text.to_string();
        }
        self.show_text_being_written();
    }

    /// Shows the text so far on the picture, and places the text field beside it.
    fn show_text_being_written(&self) {
        let borrowed = self.text_being_written.borrow();
        let Some(text_being_written) = borrowed.as_ref() else { return };
        self.preview_item(text_being_written.index, &text_being_written.item);
        let (Item::Text { baseline_start, font_size, .. }, Some((left, top, scale))) =
            (&text_being_written.item, self.widgets.canvas.placement())
        else {
            return;
        };
        let empty_text_rect =
            Rect { x: baseline_start.x, y: baseline_start.y - font_size, w: 1.0, h: *font_size };
        let text_rect =
            text_being_written.item.bounds().filter(|bounds| bounds.w > 0.0).unwrap_or(empty_text_rect);
        let to_widget = |position: f64, picture_start: f64| (picture_start + position * scale) as i32;
        let (x, y) = (to_widget(text_rect.x, left), to_widget(text_rect.y, top));
        text_being_written.popover.set_pointing_to(Some(&gdk::Rectangle::new(
            x,
            y,
            (to_widget(text_rect.x + text_rect.w, left) - x).max(1),
            (to_widget(text_rect.y + text_rect.h, top) - y + 6).max(1),
        )));
    }

    /// Closes the text field and puts the text on the picture, as one step. A text that is left empty is
    /// removed.
    pub(super) fn finish_text(self: &Rc<Self>) {
        let Some(TextBeingWritten { index, item, popover }) = self.text_being_written.take() else { return };
        // Not while it is closing.
        glib::idle_add_local_once(move || popover.unparent());
        let is_blank = matches!(&item, Item::Text { text, .. } if text.trim().is_empty());
        if is_blank {
            self.choose_item(index);
            self.delete_chosen();
        } else if index.is_some() {
            self.choose_item(index);
            self.replace_chosen_item(item, false);
        } else {
            self.add_and_choose_item(item);
        }
        self.end_preview();
        self.update_controls();
        self.widgets.canvas.grab_focus();
    }
}
