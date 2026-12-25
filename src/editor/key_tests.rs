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
