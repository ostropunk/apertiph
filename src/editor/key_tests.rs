//! The edit page by the keys alone (see `grid::key_tests`).

use super::*;
use crate::grid::key_tests::{KeyTest, with_keyboard};

impl KeyTest {
    /// Opens the edit page with the picture at `index`.
    async fn open_editor(&self, index: usize) -> &Rc<Editor> {
        self.choose(index).await;
        self.press("e").await;
        self.editor()
    }

    fn editor(&self) -> &Rc<Editor> {
        let editor = &self.window.editor;
        assert!(
            editor.is_page_showing() && editor.current_edits().is_some(),
            "the picture is open for editing"
        );
        editor
    }
}

/// A key held down does what it does once, and closes one thing at a time.
#[test]
fn keys_edit_held_down_do_once() {
    with_keyboard(async |key_test| {
        // From the viewer: Escape held leaves the edit page, not the viewer too.
        key_test.choose(3).await;
        key_test.press("Return").await;
        key_test.press("e").await;
        key_test.editor();
        key_test.hold("Escape").await;
        assert!(!key_test.window.editor.is_page_showing() && key_test.window.viewer.is_page_showing());
        key_test.press("Escape").await;
        assert!(!key_test.window.viewer.is_page_showing());

        let item_count = |editor: &Rc<Editor>| editor.current_edits().unwrap().items.len();
        let editor = key_test.open_editor(3).await;
        key_test.press("h").await;
        key_test.hold("Return").await;
        assert_eq!(item_count(editor), 1);
        key_test.press("Return").await;
        key_test.press("Return").await;
        assert_eq!(item_count(editor), 3);
        key_test.send_keys("-P ctrl -P z -s 1500 -p z -p ctrl").await;
        assert_eq!(item_count(editor), 2, "one step back");
        // Moving goes on, and is one step.
        key_test.press("space").await;
        let item_before = editor.chosen_item().unwrap();
        key_test.send_keys("-P Left -s 1200 -p Left").await;
        let left_edge = |(_, item): (usize, Item)| item.bounds().unwrap().x;
        assert!(left_edge(editor.chosen_item().unwrap()) < left_edge(item_before.clone()) - 3.0);
        key_test.send_keys("-P ctrl -k z -p ctrl").await;
        assert_eq!(editor.current_edits().unwrap().items[item_before.0], item_before.1);
        // Held down with an item chosen, Escape only unchooses it.
        key_test.press("space").await;
        key_test.hold("Escape").await;
        assert!(editor.chosen_index.get().is_none() && key_test.visible_question().is_none());
        // Held down again, it asks about the edits once, and doesn't answer the question.
        key_test.hold("Escape").await;
        assert!(key_test.visible_question().is_some() && editor.is_page_showing(), "asked, and not answered");
    });
}

/// While a text is written, a key held down repeats: it writes or deletes. Return held down ends the
/// text, and doesn't open it again.
#[test]
fn keys_edit_held_down_write() {
    with_keyboard(async |key_test| {
        let editor = key_test.open_editor(3).await;
        key_test.press("t").await;
        key_test.press("Return").await;
        let written_text = || match editor
            .text_being_written
            .borrow()
            .as_ref()
            .map(|text_being_written| text_being_written.item())
        {
            Some(Item::Text { text, .. }) => text.clone(),
            _ => panic!("a text is being written"),
        };
        key_test.send_keys("-P a -s 1000 -p a").await;
        let written_length = written_text().len();
        assert!(written_length > 3);
        key_test.send_keys("-P space -s 1000 -p space").await;
        assert!(written_text().ends_with("   "), "{:?}", written_text());
        key_test.hold("BackSpace").await;
        assert!(written_text().len() < written_length);
        key_test.press("b").await;
        // Ends the text, and doesn't open it again.
        key_test.hold("Return").await;
        assert!(editor.text_being_written.borrow().is_none());
        assert_eq!(editor.current_edits().unwrap().items.len(), 1);
    });
}

/// With the focus on a message's button, the edit page's keys work as with it on the picture.
#[test]
fn keys_edit_work_from_a_message() {
    with_keyboard(async |key_test| {
        let editor = key_test.open_editor(3).await;
        editor.organiser.offer_to_repair_names(vec![key_test.paths[4].clone()]);
        glib::timeout_future(Duration::from_millis(500)).await;
        let is_repair_button = |widget: &gtk::Widget| {
            widget
                .downcast_ref::<gtk::Button>()
                .is_some_and(|button| button.label() == Some(t!("files.repair").into()))
        };
        let repair_button =
            crate::testutil::find_widget(key_test.window.adw_window.upcast_ref(), &is_repair_button)
                .expect("the message");
        assert!(repair_button.grab_focus());
        key_test.press("a").await;
        assert_eq!(editor.tool_options.get().tool, Tool::Arrow);
        assert!(editor.widgets.canvas.has_focus());
    });
}

/// The whole crop by the keys: sized, moved, in a shape, undone, kept, and there again later. The
/// file stays as it was.
#[test]
fn keys_edit_crop() {
    with_keyboard(async |key_test| {
        let file_bytes = || std::fs::read(&key_test.paths[3]).unwrap();
        let original_bytes = file_bytes();
        let editor = key_test.open_editor(3).await;
        // (The pictures are 30 × 20: an arrow goes one pixel.)
        let assert_cropped_to = |x, y, w, h| {
            let crop = editor.current_edits().unwrap().crop;
            assert_eq!(crop, Some(PixelRect { x, y, w, h }));
            // A screen reader was told, once.
            let announcements = crate::ui::ANNOUNCED.take();
            assert_eq!(announcements, [t!("edit.spoken_crop", width = w, height = h, x = x, y = y)]);
        };
        key_test.press("c").await;
        assert_eq!(editor.spoken_description(), t!("edit.spoken_not_cropped", width = 30, height = 20));
        crate::ui::ANNOUNCED.take();
        key_test.send_keys("-P shift -k Left -k Left -k Up -p shift").await;
        assert_cropped_to(0, 0, 28, 19);
        key_test.send_keys("-k Right -k Down -k Down").await;
        assert_cropped_to(1, 1, 28, 19);
        // A shape: Tab goes to its button, Space presses it.
        let square_tooltip = t!("edit.crop_sides", width = 1, height = 1);
        let is_square_button =
            |widget: gtk::Widget| widget.tooltip_text().as_deref() == Some(square_tooltip.as_str());
        for _ in 0..30 {
            if key_test.focused_widget().is_some_and(is_square_button) {
                break;
            }
            key_test.send_keys("-k Tab").await;
        }
        assert!(key_test.focused_widget().is_some_and(is_square_button), "Tab reaches the shapes");
        key_test.press("space").await;
        assert_cropped_to(5, 1, 19, 19);
        key_test.send_keys("-P ctrl -k z -p ctrl").await;
        assert_cropped_to(1, 1, 28, 19);
        key_test.send_keys("-P ctrl -k y -p ctrl").await;
        assert_cropped_to(5, 1, 19, 19);
        key_test.press("c").await;
        assert!(editor.widgets.canvas.has_focus());
        // In its shape, both sides follow; held, it is one step.
        key_test.send_keys("-P shift -P Left -s 1200 -p Left -p shift").await;
        let PixelRect { x: 5, y: 1, w, h } = editor.current_edits().unwrap().visible_area() else {
            panic!("moved")
        };
        assert!(w == h && w < 15, "{w} {h}");
        assert!(crate::ui::ANNOUNCED.take().len() < 4, "not at each step");
        key_test.send_keys("-P ctrl -k z -p ctrl").await;
        assert_cropped_to(5, 1, 19, 19);
        key_test.send_keys("-P ctrl -k Return -p ctrl").await;
        assert!(!editor.is_page_showing() && file_bytes() == original_bytes);

        // Later: turned with its file, taken away, and put back by Return.
        key_test.press("r").await;
        let editor = key_test.open_editor(3).await;
        key_test.press("c").await;
        assert_eq!(editor.current_edits().unwrap().crop, Some(PixelRect { x: 0, y: 5, w: 19, h: 19 }));
        key_test.press("Delete").await;
        assert_eq!(editor.current_edits().unwrap().crop, None);
        // Free: the shape chosen before isn't this one's.
        key_test.press("Return").await;
        assert_eq!(editor.current_edits().unwrap().crop, Some(PixelRect { x: 5, y: 7, w: 10, h: 15 }));
        // The crop stays, but once an item is chosen, the keys are for the item.
        key_test.press("h").await;
        key_test.press("Return").await;
        key_test.press("c").await;
        key_test.press("space").await;
        assert!(editor.chosen_index.get().is_some() && editor.active_crop().is_none());
        key_test.press("Delete").await;
        assert_eq!(
            (editor.current_edits().unwrap().items.len(), editor.current_edits().unwrap().crop.is_some()),
            (0, true)
        );
    });
}
