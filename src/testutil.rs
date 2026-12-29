//! Helpers for the tests that need a window. The others are the core's.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

pub use apertiph_core::testutil::*;

/// Runs a test that needs windows, in an application of its own. Each such test must run in its own process,
/// because GTK works in one thread only. Without a display (tests/grid.sh gives one) the test is skipped.
pub fn in_a_window(test: impl AsyncFnOnce(&adw::Application) + 'static) {
    if std::env::var_os("APERTIPH_TEST_WINDOW").is_none() {
        eprintln!("no display for tests (tests/grid.sh has one): skipped");
        return;
    }
    apertiph_core::start();
    gio::resources_register_include!("apertiph.gresource").unwrap();
    let app = adw::Application::builder()
        .application_id("org.example.ApertiphTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let test = Cell::new(Some(test));
    let is_done = Rc::new(Cell::new(false));
    let done_flag = is_done.clone();
    app.connect_activate(move |app| {
        let (test, app, done_flag) = (test.take().unwrap(), app.clone(), done_flag.clone());
        let hold_guard = app.hold();
        glib::spawn_future_local(async move {
            // Also when the test fails, which unwinds it.
            let _quit_guard = QuitOnDrop(app.clone());
            test(&app).await;
            done_flag.set(true);
            drop(hold_guard);
        });
    });
    app.run_with_args::<&str>(&[]);
    assert!(is_done.get(), "see above");
}

struct QuitOnDrop(adw::Application);

impl Drop for QuitOnDrop {
    fn drop(&mut self) {
        self.0.quit();
    }
}

/// The first widget for which `is_wanted` is true: `widget` itself, or one inside it.
pub fn find_widget(widget: &gtk::Widget, is_wanted: &dyn Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
    if is_wanted(widget) {
        return Some(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_widget(&current, is_wanted) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}
