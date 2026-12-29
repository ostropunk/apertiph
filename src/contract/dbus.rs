//! The D-Bus interface, `io.github.ostropunk.Apertiph` at `/io/github/ostropunk/Apertiph` on the
//! session bus, next to GApplication's own: the command line's actions for other programs, and
//! the picture on screen (`Current`, `CurrentChanged`) for anything that shows or shares it.
//! Errors come back as `io.github.ostropunk.Apertiph.Error.Failed` with a sentence for the user.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::{gio, glib, prelude::*};

use apertiph_core::cli::{Request, SlideshowSource};
use apertiph_core::library::add_to_album::AddToAlbumPlan;

pub const OBJECT_PATH: &str = "/io/github/ostropunk/Apertiph";
pub const INTERFACE_NAME: &str = "io.github.ostropunk.Apertiph";

const INTERFACE_XML: &str = r#"
<node>
  <interface name="io.github.ostropunk.Apertiph">
    <method name="Open">
      <arg name="paths" type="as" direction="in"/>
    </method>
    <method name="ShowAlbum">
      <arg name="name" type="s" direction="in"/>
    </method>
    <method name="ShowFolder">
      <arg name="path" type="s" direction="in"/>
    </method>
    <method name="AddToAlbum">
      <arg name="name" type="s" direction="in"/>
      <arg name="files" type="as" direction="in"/>
      <arg name="added" type="u" direction="out"/>
    </method>
    <method name="Slideshow">
      <arg name="paths" type="as" direction="in"/>
      <arg name="album" type="s" direction="in"/>
      <arg name="interval" type="u" direction="in"/>
    </method>
    <property name="Current" type="s" access="read"/>
    <signal name="CurrentChanged">
      <arg name="path" type="s"/>
    </signal>
  </interface>
</node>"#;

fn absolute_paths(path_texts: Vec<String>) -> Result<Vec<PathBuf>, String> {
    path_texts
        .into_iter()
        .map(|text| {
            let path = PathBuf::from(&text);
            if path.is_absolute() { Ok(path) } else { Err(t!("dbus.whole_paths", path = text)) }
        })
        .collect()
}

/// The request a method call makes, or why it can't.
fn parse_method_call(method: &str, params: &glib::Variant) -> Result<Request, String> {
    let wrong_arguments = || t!("dbus.wrong_arguments", method = method);
    Ok(match method {
        "Open" => {
            Request::Open(absolute_paths(params.get::<(Vec<String>,)>().ok_or_else(wrong_arguments)?.0)?)
        }
        "ShowAlbum" => Request::ShowAlbum(params.get::<(String,)>().ok_or_else(wrong_arguments)?.0),
        "ShowFolder" => {
            let (path,) = params.get::<(String,)>().ok_or_else(wrong_arguments)?;
            Request::ShowFolder(absolute_paths(vec![path])?.remove(0))
        }
        "AddToAlbum" => {
            let (album, files) = params.get::<(String, Vec<String>)>().ok_or_else(wrong_arguments)?;
            Request::AddToAlbum(AddToAlbumPlan { album: (&*album).into(), files: absolute_paths(files)? })
        }
        "Slideshow" => {
            let (paths, album, interval) =
                params.get::<(Vec<String>, String, u32)>().ok_or_else(wrong_arguments)?;
            let source = match (album.is_empty(), paths.is_empty()) {
                (false, true) => SlideshowSource::Album(album),
                (false, false) => return Err(t!("dbus.slideshow_both")),
                (true, false) => SlideshowSource::Paths(absolute_paths(paths)?),
                (true, true) => SlideshowSource::CurrentView,
            };
            Request::Slideshow(source, (interval > 0).then_some(interval.min(3600)))
        }
        _ => return Err(t!("dbus.no_method", method = method)),
    })
}

/// The D-Bus interface while it is on the bus. The program uses it to say which picture is on screen.
pub struct DbusInterface {
    current_picture: Rc<RefCell<String>>,
    bus: gio::DBusConnection,
}

impl DbusInterface {
    /// Tells listeners the picture on screen changed ("" when none).
    pub fn set_current_picture(&self, path: &str) {
        if *self.current_picture.borrow() == path {
            return;
        }
        *self.current_picture.borrow_mut() = path.to_string();
        let _ = self.bus.emit_signal(
            None,
            OBJECT_PATH,
            INTERFACE_NAME,
            "CurrentChanged",
            Some(&(path,).to_variant()),
        );
        let changed_properties = glib::VariantDict::new(None);
        changed_properties.insert_value("Current", &path.to_variant());
        let _ = self.bus.emit_signal(
            None,
            OBJECT_PATH,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            Some(&(INTERFACE_NAME, changed_properties.end(), Vec::<String>::new()).to_variant()),
        );
    }
}

/// Puts the interface on the session bus. This is done before GApplication takes the bus name on the same
/// connection, so that a call that starts Apertiph finds the interface at once. `handle_request` carries out
/// a request and calls its reply once, maybe later, after a question to the user.
pub fn export_interface(
    handle_request: impl Fn(Request, crate::window::ReplyFn) + 'static,
) -> Option<DbusInterface> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    let interface_info = gio::DBusNodeInfo::for_xml(INTERFACE_XML).ok()?.lookup_interface(INTERFACE_NAME)?;
    let current_picture = Rc::new(RefCell::new(String::new()));
    let served_picture = current_picture.clone();
    let registration = bus
        .register_object(OBJECT_PATH, &interface_info)
        .method_call(move |_, _, _, _, method, params, invocation| {
            let request = match parse_method_call(method, &params) {
                Ok(request) => request,
                Err(e) => {
                    invocation.return_dbus_error("io.github.ostropunk.Apertiph.Error.Failed", &e);
                    return;
                }
            };
            let wants_count = method == "AddToAlbum";
            handle_request(
                request,
                Box::new(move |answer| match answer {
                    Ok((_, count)) if wants_count => {
                        invocation.return_value(Some(&(count as u32,).to_variant()))
                    }
                    Ok(_) => invocation.return_value(None),
                    Err(e) => invocation.return_dbus_error("io.github.ostropunk.Apertiph.Error.Failed", &e),
                }),
            );
        })
        .property(move |_, _, _, _, name| match name {
            "Current" => served_picture.borrow().to_variant(),
            _ => "".to_variant(),
        })
        .build();
    match registration {
        Ok(_) => Some(DbusInterface { current_picture, bus }),
        Err(e) => {
            glib::g_warning!("apertiph", "D-Bus interface: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn method_calls_become_requests() {
        let params = (vec!["/a.png".to_string()],).to_variant();
        assert_eq!(parse_method_call("Open", &params), Ok(Request::Open(vec![PathBuf::from("/a.png")])));
        let params = (vec!["a.png".to_string()],).to_variant();
        assert!(parse_method_call("Open", &params).is_err());
        let params = ("Trip", vec!["/s.png".to_string()]).to_variant();
        assert_eq!(
            parse_method_call("AddToAlbum", &params),
            Ok(Request::AddToAlbum(AddToAlbumPlan {
                album: "Trip".into(),
                files: vec![PathBuf::from("/s.png")]
            }))
        );
        let params = ("Trip", vec!["s.png".to_string()]).to_variant();
        assert!(parse_method_call("AddToAlbum", &params).is_err());
        let params = (Vec::<String>::new(), "Trip", 0u32).to_variant();
        assert_eq!(
            parse_method_call("Slideshow", &params),
            Ok(Request::Slideshow(SlideshowSource::Album("Trip".into()), None))
        );
        assert!(
            gio::DBusNodeInfo::for_xml(INTERFACE_XML).unwrap().lookup_interface(INTERFACE_NAME).is_some()
        );
    }
}
