//! Small GTK pieces the pages and dialogs share: actions, buttons, a yes-or-no question.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use image::RgbaImage;

/// The picture for GTK to draw; one kept in an `Arc` is shared, not copied. (Fine on any thread.)
pub fn texture(image: impl Into<Arc<RgbaImage>>) -> gdk::Texture {
    struct Pixels(Arc<RgbaImage>);
    impl AsRef<[u8]> for Pixels {
        fn as_ref(&self) -> &[u8] {
            self.0.as_raw()
        }
    }
    let image = image.into();
    let (w, h) = image.dimensions();
    let bytes = glib::Bytes::from_owned(Pixels(image));
    gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8a8, &bytes, w as usize * 4).upcast()
}

/// What shows while a picture is read.
pub fn spinner() -> adw::Spinner {
    let spinner = adw::Spinner::builder().width_request(48).height_request(48).build();
    spinner
        .upcast_ref::<gtk::Widget>()
        .update_property(&[gtk::accessible::Property::Label(&t!("viewer.loading"))]);
    spinner
}

/// Switches an action of the group on or off.
pub fn enable(group: &gio::SimpleActionGroup, name: &str, on: bool) {
    if let Some(a) = group.lookup_action(name).and_downcast::<gio::SimpleAction>() {
        a.set_enabled(on);
    }
}

/// An action that calls `f` with `this`, for as long as `this` is there.
pub fn action<T: 'static>(name: &str, this: &Rc<T>, f: impl Fn(&Rc<T>) + 'static) -> gio::SimpleAction {
    let action = gio::SimpleAction::new(name, None);
    on_activate(&action, this, f);
    action
}

/// The same for one that changes pictures, or asks to: a key held down does it once.
pub fn action_once<T: 'static>(name: &str, this: &Rc<T>, f: impl Fn(&Rc<T>) + 'static) -> gio::SimpleAction {
    action(name, this, move |this| {
        if !crate::keys::is_repeating() {
            f(this);
        }
    })
}

/// `action` for one made already (one kept, to switch it on and off).
pub fn on_activate<T: 'static>(action: &gio::SimpleAction, this: &Rc<T>, f: impl Fn(&Rc<T>) + 'static) {
    let weak = Rc::downgrade(this);
    action.connect_activate(move |_, _| {
        if let Some(this) = weak.upgrade() {
            f(&this);
        }
    });
}

/// An on/off action: `on` now, and `set` told each change.
pub fn switch_action(name: &str, on: bool, set: impl Fn(bool) + 'static) -> gio::SimpleAction {
    let action = gio::SimpleAction::new_stateful(name, None, &on.to_variant());
    // Without a handler of its own, activating turns a bool state round.
    action.connect_change_state(move |a, value| {
        let Some(on) = value.and_then(|v| v.get::<bool>()) else { return };
        a.set_state(&on.to_variant());
        set(on);
    });
    action
}

/// A button with an icon that runs `action`; `label` is its tooltip and what a screen reader says.
pub fn icon_button(icon: &str, label: &str, action: &str) -> gtk::Button {
    let b = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(label)
        .action_name(action)
        .focus_on_click(false)
        .build();
    b.update_property(&[gtk::accessible::Property::Label(label)]);
    b
}

/// A flat icon button for the end of a list's row; `spoken` is what a screen reader says.
pub fn row_button(icon: &str, tooltip: &str, spoken: &str) -> gtk::Button {
    let b = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    b.update_property(&[gtk::accessible::Property::Label(spoken)]);
    b
}

/// Puts `button` at the end of `row`, pressed by a click on the row too.
pub fn row_presses(row: &adw::ActionRow, button: &gtk::Button) {
    row.add_suffix(button);
    row.set_activatable_widget(Some(button));
    // libadwaita names the button after the row; its own name says what it does.
    button.reset_relation(gtk::AccessibleRelation::LabelledBy);
}

#[cfg(test)]
thread_local! {
    /// What a screen reader was told in a test.
    pub static ANNOUNCED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(vec![]) };
}

/// Says `text` to a screen reader; `widget`: any that is on screen (the window).
pub fn announce(widget: &impl IsA<gtk::Widget>, text: &str) {
    #[cfg(test)]
    ANNOUNCED.with_borrow_mut(|announced| announced.push(text.to_owned()));
    let widget = widget.as_ref();
    // Without an accessibility bus (a container, a minimal session) GTK gives widgets its test
    // context, which can't announce, and `gtk_accessible_announce` calls it all the same: a crash
    // (GTK 4.24). Nobody listens then anyway.
    //
    // SAFETY: the call gives a reference of our own, or null (`GTK_A11Y=none`), which gtk-rs'
    // `at_context` doesn't expect.
    let context: Option<gtk::ATContext> = unsafe {
        use gtk::glib::translate::{ToGlibPtr, from_glib_full};
        let accessible: &gtk::Accessible = widget.upcast_ref();
        from_glib_full(gtk::ffi::gtk_accessible_get_at_context(accessible.to_glib_none().0))
    };
    if context.is_none_or(|c| c.type_().name() == "GtkTestATContext") {
        return;
    }
    widget.announce(text, gtk::AccessibleAnnouncementPriority::Medium);
}

/// A page's ☰ button (F10).
pub fn menu_button(menu: &gio::Menu) -> gtk::MenuButton {
    let b = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text(t!("common.menu"))
        .menu_model(menu)
        .primary(true)
        .build();
    b.update_property(&[gtk::accessible::Property::Label(&t!("common.menu"))]);
    b
}

/// `f` for the widget and everything in it.
fn for_all_in(widget: &gtk::Widget, f: &dyn Fn(&gtk::Widget)) {
    f(widget);
    let mut child = widget.first_child();
    while let Some(c) = child {
        for_all_in(&c, f);
        child = c.next_sibling();
    }
}

/// With little room, the buttons of a question have their words on several lines: libadwaita would cut
/// them short, and what is about to happen is said there. (They are in it once it's shown.)
pub fn whole_buttons(question: &adw::AlertDialog) {
    question.connect_map(|q| {
        for_all_in(q.upcast_ref(), &|w| {
            let label = w.downcast_ref::<gtk::Button>().and_then(|b| b.child()).and_downcast::<gtk::Label>();
            if let Some(label) = label {
                label.set_ellipsize(gtk::pango::EllipsizeMode::None);
                label.set_wrap(true);
                label.set_justify(gtk::Justification::Center);
                w.set_layout_manager(Some(glib::Object::new::<HighAsItsLines>()));
            }
        });
    });
}

glib::wrapper! {
    /// For a button with its words on several lines: libadwaita asks how high it is without saying how
    /// wide, and would give it the room of one line. The width it had last tells.
    pub struct HighAsItsLines(ObjectSubclass<high_as_its_lines::HighAsItsLines>) @extends gtk::LayoutManager;
}

mod high_as_its_lines {
    use super::*;
    use gtk::subclass::prelude::*;

    #[derive(Default)]
    pub struct HighAsItsLines {
        /// The width the button had last; 0: none yet.
        width: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for HighAsItsLines {
        const NAME: &'static str = "ApertiphHighAsItsLines";
        type Type = super::HighAsItsLines;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for HighAsItsLines {}

    impl LayoutManagerImpl for HighAsItsLines {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, button: &gtk::Widget, side: gtk::Orientation, room: i32) -> (i32, i32, i32, i32) {
            let Some(label) = button.first_child() else { return (0, 0, -1, -1) };
            let is_width_unknown = side == gtk::Orientation::Vertical && room < 0 && self.width.get() > 0;
            label.measure(side, if is_width_unknown { self.width.get() } else { room })
        }

        fn allocate(&self, button: &gtk::Widget, width: i32, height: i32, baseline: i32) {
            if let Some(label) = button.first_child() {
                label.allocate(width, height, baseline, None);
            }
            if self.width.replace(width) != width {
                // (Not while GTK is giving out the room.)
                let button = button.clone();
                glib::idle_add_local_once(move || button.queue_resize());
            }
        }
    }
}

/// The header of a dialog; its title goes on in a new line rather than being cut short.
pub fn dialog_header(title: &str) -> adw::HeaderBar {
    let label = gtk::Label::builder().label(title).wrap(true).justify(gtk::Justification::Center).build();
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.add_css_class("title");
    adw::HeaderBar::builder().title_widget(&label).build()
}

/// What Return does in `confirm`.
#[derive(Clone, Copy, PartialEq)]
pub enum Return {
    Confirms,
    Cancels,
}

/// Asks before something is taken away: true once the button named `button` is chosen.
pub async fn confirm(
    parent: &impl IsA<gtk::Widget>,
    heading: &str,
    body: &str,
    button: &str,
    ret: Return,
) -> bool {
    let dialog = adw::AlertDialog::new(Some(heading), Some(body));
    dialog.add_responses(&[("cancel", &t!("common.cancel")), ("yes", button)]);
    dialog.set_response_appearance("yes", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some(if ret == Return::Confirms { "yes" } else { "cancel" }));
    dialog.set_close_response("cancel");
    whole_buttons(&dialog);
    dialog.choose_future(Some(parent)).await == "yes"
}
