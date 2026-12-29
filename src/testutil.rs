//! Helpers for the tests that need a window. The others are the core's.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

pub use apertiph_core::testutil::*;

/// Runs a test that needs windows, in an application of its own. Each is a process: GTK has one thread.
/// Without a display for them (tests/grid.sh gives one) it is skipped.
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
    let done = is_done.clone();
    app.connect_activate(move |app| {
        let (test, app, done) = (test.take().unwrap(), app.clone(), done.clone());
        let hold = app.hold();
        glib::spawn_future_local(async move {
            // Also when the test fails, which unwinds it.
            let _end = EndsWith(app.clone());
            test(&app).await;
            done.set(true);
            drop(hold);
        });
    });
    app.run_with_args::<&str>(&[]);
    assert!(is_done.get(), "see above");
}

struct EndsWith(adw::Application);

impl Drop for EndsWith {
    fn drop(&mut self) {
        self.0.quit();
    }
}

/// The first widget that `is_it`, `widget` or in it.
pub fn find(widget: &gtk::Widget, is_it: &dyn Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
    if is_it(widget) {
        return Some(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        if let Some(found) = find(&c, is_it) {
            return Some(found);
        }
        child = c.next_sibling();
    }
    None
}
