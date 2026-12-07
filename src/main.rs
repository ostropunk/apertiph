mod canvas;
mod decode;
mod folder;
mod grid;
mod info;
mod library;
mod organise;
mod scanner;
#[cfg(test)]
mod testutil;
mod thumbs;
mod viewer;
mod window;
mod zoom;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

pub const APP_ID: &str = "io.github.ostropunk.Snaps";

fn main() -> glib::ExitCode {
    gio::resources_register_include!("snaps.gresource").expect("the built-in icons");
    let app =
        adw::Application::builder().application_id(APP_ID).flags(gio::ApplicationFlags::HANDLES_OPEN).build();
    let window: Rc<RefCell<Option<Rc<window::Window>>>> = Rc::default();
    let get = {
        let window = window.clone();
        move |app: &adw::Application| -> Rc<window::Window> {
            window.borrow_mut().get_or_insert_with(|| window::Window::new(app)).clone()
        }
    };
    app.connect_startup(viewer::set_accels);
    {
        let get = get.clone();
        app.connect_activate(move |app| get(app).present());
    }
    app.connect_open(move |app, files, _| {
        let w = get(app);
        let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).collect();
        w.viewer.open(&paths);
        w.present();
    });
    app.run()
}
