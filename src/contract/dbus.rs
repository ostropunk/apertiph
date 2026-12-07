//! The D-Bus interface, `io.github.ostropunk.Snaps` at `/io/github/ostropunk/Snaps` on the
//! session bus, next to GApplication's own: the command line's actions for other programs, and
//! the picture on screen (`Current`, `CurrentChanged`) for anything that shows or shares it.
//! Errors come back as `io.github.ostropunk.Snaps.Error.Failed` with a sentence for the user.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::{gio, glib, prelude::*};

use crate::contract::cli::{PlanArgs, Request, Show};
use crate::library::bring::How;

pub const PATH: &str = "/io/github/ostropunk/Snaps";
pub const INTERFACE: &str = "io.github.ostropunk.Snaps";

const XML: &str = r#"
<node>
  <interface name="io.github.ostropunk.Snaps">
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
      <arg name="how" type="s" direction="in"/>
      <arg name="to" type="s" direction="in"/>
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

fn paths(v: Vec<String>) -> Result<Vec<PathBuf>, String> {
    v.into_iter()
        .map(|s| {
            let p = PathBuf::from(&s);
            if p.is_absolute() { Ok(p) } else { Err(format!("“{s}”: give whole paths (from /)")) }
        })
        .collect()
}

/// The request a method call makes, or why it can't.
fn request(method: &str, params: &glib::Variant) -> Result<Request, String> {
    let bad = || format!("{method}: wrong arguments");
    Ok(match method {
        "Open" => Request::Open(paths(params.get::<(Vec<String>,)>().ok_or_else(bad)?.0)?),
        "ShowAlbum" => Request::ShowAlbum(params.get::<(String,)>().ok_or_else(bad)?.0),
        "ShowFolder" => {
            let (p,) = params.get::<(String,)>().ok_or_else(bad)?;
            Request::ShowFolder(paths(vec![p])?.remove(0))
        }
        "AddToAlbum" => {
            let (album, files, how, to) =
                params.get::<(String, Vec<String>, String, String)>().ok_or_else(bad)?;
            let how: Option<How> = How::parse(&how)
                .ok_or_else(|| format!("how: “{how}”, not one of copy, move, add-folder, ask"))?;
            let to = if to.is_empty() { None } else { Some(paths(vec![to])?.remove(0)) };
            Request::AddToAlbum(PlanArgs { album, files: paths(files)?, how, to })
        }
        "Slideshow" => {
            let (p, album, interval) = params.get::<(Vec<String>, String, u32)>().ok_or_else(bad)?;
            let show = match (album.is_empty(), p.is_empty()) {
                (false, true) => Show::Album(album),
                (false, false) => return Err("Slideshow: paths or an album, not both".into()),
                (true, false) => Show::Paths(paths(p)?),
                (true, true) => Show::Current,
            };
            Request::Slideshow(show, (interval > 0).then_some(interval.min(3600)))
        }
        _ => return Err(format!("No method {method}")),
    })
}

/// What the interface needs from the program: carry out a request, and say what's on screen.
pub struct Exported {
    current: Rc<RefCell<String>>,
    conn: gio::DBusConnection,
}

impl Exported {
    /// Tells listeners the picture on screen changed ("" when none).
    pub fn set_current(&self, path: &str) {
        if *self.current.borrow() == path {
            return;
        }
        *self.current.borrow_mut() = path.to_string();
        let _ = self.conn.emit_signal(None, PATH, INTERFACE, "CurrentChanged", Some(&(path,).to_variant()));
        let changed = glib::VariantDict::new(None);
        changed.insert_value("Current", &path.to_variant());
        let _ = self.conn.emit_signal(
            None,
            PATH,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            Some(&(INTERFACE, changed.end(), Vec::<String>::new()).to_variant()),
        );
    }
}

/// Puts the interface on the session bus connection, before GApplication takes the name on the
/// same (shared) connection: a call that starts Snaps finds it there at once. `handle` carries
/// a request out and calls its reply once (maybe later, after a question to the user).
pub fn export(handle: impl Fn(Request, crate::window::Reply) + 'static) -> Option<Exported> {
    let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    let info = gio::DBusNodeInfo::for_xml(XML).ok()?.lookup_interface(INTERFACE)?;
    let current = Rc::new(RefCell::new(String::new()));
    let c = current.clone();
    let r = conn
        .register_object(PATH, &info)
        .method_call(move |_, _, _, _, method, params, invocation| {
            let req = match request(method, &params) {
                Ok(r) => r,
                Err(e) => {
                    invocation.return_dbus_error("io.github.ostropunk.Snaps.Error.Failed", &e);
                    return;
                }
            };
            let wants_count = method == "AddToAlbum";
            handle(
                req,
                Box::new(move |r| match r {
                    Ok((_, n)) if wants_count => invocation.return_value(Some(&(n as u32,).to_variant())),
                    Ok(_) => invocation.return_value(None),
                    Err(e) => invocation.return_dbus_error("io.github.ostropunk.Snaps.Error.Failed", &e),
                }),
            );
        })
        .property(move |_, _, _, _, name| match name {
            "Current" => c.borrow().to_variant(),
            _ => "".to_variant(),
        })
        .build();
    match r {
        Ok(_) => Some(Exported { current, conn }),
        Err(e) => {
            glib::g_warning!("snaps", "D-Bus interface: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn method_calls() {
        let v = (vec!["/a.png".to_string()],).to_variant();
        assert_eq!(request("Open", &v), Ok(Request::Open(vec![PathBuf::from("/a.png")])));
        let v = (vec!["a.png".to_string()],).to_variant();
        assert!(request("Open", &v).is_err());
        let v = ("Trip", vec!["/s.png".to_string()], "copy", "").to_variant();
        assert!(matches!(
            request("AddToAlbum", &v),
            Ok(Request::AddToAlbum(PlanArgs { how: Some(How::Copy), to: None, .. }))
        ));
        let v = ("Trip", vec!["/s.png".to_string()], "throw", "").to_variant();
        assert!(request("AddToAlbum", &v).is_err());
        let v = (Vec::<String>::new(), "Trip", 0u32).to_variant();
        assert_eq!(request("Slideshow", &v), Ok(Request::Slideshow(Show::Album("Trip".into()), None)));
        assert!(gio::DBusNodeInfo::for_xml(XML).unwrap().lookup_interface(INTERFACE).is_some());
    }
}
