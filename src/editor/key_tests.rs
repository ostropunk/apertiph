//! The edit page by the keys alone (see `grid::key_tests`).

use super::*;
use crate::grid::key_tests::{AtTheKeys, at_the_keys};

impl AtTheKeys {
    /// The edit page, with picture `i` open.
    async fn edit(&self, i: usize) -> &Rc<Editor> {
        self.choose(i).await;
        self.press("e").await;
        self.editor()
    }

    fn editor(&self) -> &Rc<Editor> {
        let editor = &self.window.editor;
        assert!(editor.showing() && editor.now().is_some(), "the picture is open for editing");
        editor
    }
}

/// A key held down does what it does once, and closes one thing at a time.
#[test]
fn keys_edit_held_down_do_once() {
    at_the_keys(async |k| {
        // From the viewer: Escape held leaves the edit page, not the viewer too.
        k.choose(3).await;
        k.press("Return").await;
        k.press("e").await;
        k.editor();
        k.hold("Escape").await;
        assert!(!k.window.editor.showing() && k.window.viewer.showing());
        k.press("Escape").await;
        assert!(!k.window.viewer.showing());

        let count = |e: &Rc<Editor>| e.now().unwrap().items.len();
        let e = k.edit(3).await;
        k.press("h").await;
        k.hold("Return").await;
        assert_eq!(count(e), 1);
        k.press("Return").await;
        k.press("Return").await;
        assert_eq!(count(e), 3);
        k.keys("-P ctrl -P z -s 1500 -p z -p ctrl").await;
        assert_eq!(count(e), 2, "one step back");
        // Moving goes on, and is one step.
        k.press("space").await;
        let before = e.chosen_item().unwrap();
        k.keys("-P Left -s 1200 -p Left").await;
        let left = |(_, item): (usize, Item)| item.bounds().unwrap().x;
        assert!(left(e.chosen_item().unwrap()) < left(before.clone()) - 3.0);
        k.keys("-P ctrl -k z -p ctrl").await;
        assert_eq!(e.now().unwrap().items[before.0], before.1);
        // Held with something chosen, Escape only leaves the choice.
        k.press("space").await;
        k.hold("Escape").await;
        assert!(e.chosen.get().is_none() && k.question().is_none());
        // Its answer is asked for once too.
        k.hold("Escape").await;
        assert!(k.question().is_some() && e.showing(), "asked, and not answered");
    });
}

/// In a text a key held down writes and rubs out, and doesn't end it.
#[test]
fn keys_edit_held_down_write() {
    at_the_keys(async |k| {
        let e = k.edit(3).await;
        k.press("t").await;
        k.press("Return").await;
        let text = || match e.writing.borrow().as_ref().map(|w| w.item()) {
            Some(Item::Text { text, .. }) => text.clone(),
            _ => panic!("a text is being written"),
        };
        k.keys("-P a -s 1000 -p a").await;
        let written = text().len();
        assert!(written > 3);
        k.keys("-P space -s 1000 -p space").await;
        assert!(text().ends_with("   "), "{:?}", text());
        k.hold("BackSpace").await;
        assert!(text().len() < written);
        k.press("b").await;
        // Ends the text, and doesn't open it again.
        k.hold("Return").await;
        assert!(e.writing.borrow().is_none());
        assert_eq!(e.now().unwrap().items.len(), 1);
    });
}

/// With the focus on a message's button, the edit page's keys work as with it on the picture.
#[test]
fn keys_edit_work_from_a_message() {
    at_the_keys(async |k| {
        let e = k.edit(3).await;
        e.organiser.offer_repair(vec![k.paths[4].clone()]);
        glib::timeout_future(Duration::from_millis(500)).await;
        let is_repair = |w: &gtk::Widget| {
            w.downcast_ref::<gtk::Button>().is_some_and(|b| b.label() == Some(t!("files.repair").into()))
        };
        let button = crate::testutil::find(k.window.window.upcast_ref(), &is_repair).expect("the message");
        assert!(button.grab_focus());
        k.press("a").await;
        assert_eq!(e.style.get().tool, Tool::Arrow);
        assert!(e.widgets.canvas.has_focus());
    });
}

/// The whole crop by the keys: sized, moved, in a shape, undone, kept, and there again later. The
/// file stays as it was.
#[test]
fn keys_edit_crop() {
    at_the_keys(async |k| {
        let bytes = || std::fs::read(&k.paths[3]).unwrap();
        let before = bytes();
        let e = k.edit(3).await;
        // (The pictures are 30 × 20: an arrow goes one pixel.)
        let is_cropped_to = |x, y, w, h| {
            let crop = e.now().unwrap().crop;
            assert_eq!(crop, Some(Area { x, y, w, h }));
            // A screen reader was told, once.
            let told = crate::ui::ANNOUNCED.take();
            assert_eq!(told, [t!("edit.spoken_crop", width = w, height = h, x = x, y = y)]);
        };
        k.press("c").await;
        assert_eq!(e.spoken(), t!("edit.spoken_not_cropped", width = 30, height = 20));
        crate::ui::ANNOUNCED.take();
        k.keys("-P shift -k Left -k Left -k Up -p shift").await;
        is_cropped_to(0, 0, 28, 19);
        k.keys("-k Right -k Down -k Down").await;
        is_cropped_to(1, 1, 28, 19);
        // A shape: Tab goes to its button, Space presses it.
        let label = t!("edit.crop_sides", width = 1, height = 1);
        let is_it = |w: gtk::Widget| w.tooltip_text().as_deref() == Some(label.as_str());
        for _ in 0..30 {
            if k.focus().is_some_and(is_it) {
                break;
            }
            k.keys("-k Tab").await;
        }
        assert!(k.focus().is_some_and(is_it), "Tab reaches the shapes");
        k.press("space").await;
        is_cropped_to(5, 1, 19, 19);
        k.keys("-P ctrl -k z -p ctrl").await;
        is_cropped_to(1, 1, 28, 19);
        k.keys("-P ctrl -k y -p ctrl").await;
        is_cropped_to(5, 1, 19, 19);
        k.press("c").await;
        assert!(e.widgets.canvas.has_focus());
        // In its shape, both sides follow; held, it is one step.
        k.keys("-P shift -P Left -s 1200 -p Left -p shift").await;
        let Area { x: 5, y: 1, w, h } = e.now().unwrap().shown() else { panic!("moved") };
        assert!(w == h && w < 15, "{w} {h}");
        assert!(crate::ui::ANNOUNCED.take().len() < 4, "not at each step");
        k.keys("-P ctrl -k z -p ctrl").await;
        is_cropped_to(5, 1, 19, 19);
        k.keys("-P ctrl -k Return -p ctrl").await;
        assert!(!e.showing() && bytes() == before);

        // Later: turned with its file, taken away, and put back by Return.
        k.press("r").await;
        let e = k.edit(3).await;
        k.press("c").await;
        assert_eq!(e.now().unwrap().crop, Some(Area { x: 0, y: 5, w: 19, h: 19 }));
        k.press("Delete").await;
        assert_eq!(e.now().unwrap().crop, None);
        // Free: the shape chosen before isn't this one's.
        k.press("Return").await;
        assert_eq!(e.now().unwrap().crop, Some(Area { x: 5, y: 7, w: 10, h: 15 }));
        // Its shape stays, but the next item chosen takes the keys.
        k.press("h").await;
        k.press("Return").await;
        k.press("c").await;
        k.press("space").await;
        assert!(e.chosen.get().is_some() && e.crop_in_hand().is_none());
        k.press("Delete").await;
        assert_eq!((e.now().unwrap().items.len(), e.now().unwrap().crop.is_some()), (0, true));
    });
}
