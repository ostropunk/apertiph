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
pub fn set_action_enabled(group: &gio::SimpleActionGroup, name: &str, is_enabled: bool) {
    if let Some(action) = group.lookup_action(name).and_downcast::<gio::SimpleAction>() {
        action.set_enabled(is_enabled);
    }
}

/// An action that calls `callback` with `owner`, for as long as `owner` exists.
pub fn new_action<T: 'static>(
    name: &str,
    owner: &Rc<T>,
    callback: impl Fn(&Rc<T>) + 'static,
) -> gio::SimpleAction {
    let action = gio::SimpleAction::new(name, None);
    connect_action(&action, owner, callback);
    action
}

/// Like `new_action`, for an action that changes pictures or asks to: holding its key down runs it only once.
pub fn new_action_no_repeat<T: 'static>(
    name: &str,
    owner: &Rc<T>,
    callback: impl Fn(&Rc<T>) + 'static,
) -> gio::SimpleAction {
    new_action(name, owner, move |owner| {
        if !crate::keys::is_from_key_repeat() {
            callback(owner);
        }
    })
}

/// Makes an existing action call `callback` with `owner`. For an action that the caller keeps, to switch it
/// on and off.
pub fn connect_action<T: 'static>(
    action: &gio::SimpleAction,
    owner: &Rc<T>,
    callback: impl Fn(&Rc<T>) + 'static,
) {
    let weak = Rc::downgrade(owner);
    action.connect_activate(move |_, _| {
        if let Some(owner) = weak.upgrade() {
            callback(&owner);
        }
    });
}

/// An action that is on or off. `is_on`: how it starts. `on_change` is called with each new value.
pub fn new_switch_action(name: &str, is_on: bool, on_change: impl Fn(bool) + 'static) -> gio::SimpleAction {
    let action = gio::SimpleAction::new_stateful(name, None, &is_on.to_variant());
    // No handler for `activate` is needed: GLib then switches a bool state by itself.
    action.connect_change_state(move |action, value| {
        let Some(is_on) = value.and_then(|value| value.get::<bool>()) else { return };
        action.set_state(&is_on.to_variant());
        on_change(is_on);
    });
    action
}

/// A button with an icon that runs the action `action_name`. `label` is its tooltip and what a screen reader
/// says.
pub fn icon_button(icon: &str, label: &str, action_name: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(label)
        .action_name(action_name)
        .focus_on_click(false)
        .build();
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    button
}

/// A flat icon button for the end of a list's row. `spoken_label` is what a screen reader says.
pub fn row_button(icon: &str, tooltip: &str, spoken_label: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    button.update_property(&[gtk::accessible::Property::Label(spoken_label)]);
    button
}

/// Puts `button` at the end of `row`, pressed by a click on the row too.
pub fn add_row_button(row: &adw::ActionRow, button: &gtk::Button) {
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

/// Has a screen reader say `text`. `widget` can be any widget on screen, such as the window.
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
    if context.is_none_or(|context| context.type_().name() == "GtkTestATContext") {
        return;
    }
    widget.announce(text, gtk::AccessibleAnnouncementPriority::Medium);
}

/// A page's ☰ button (F10).
pub fn menu_button(menu: &gio::Menu) -> gtk::MenuButton {
    let button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text(t!("common.menu"))
        .menu_model(menu)
        .primary(true)
        .build();
    button.update_property(&[gtk::accessible::Property::Label(&t!("common.menu"))]);
    button
}

/// Calls `visit` with the widget and every widget in it.
fn for_each_widget_in(widget: &gtk::Widget, visit: &dyn Fn(&gtk::Widget)) {
    visit(widget);
    let mut child = widget.first_child();
    while let Some(current) = child {
        for_each_widget_in(&current, visit);
        child = current.next_sibling();
    }
}

/// Lets the buttons of a question show their text on several lines when there is little room. libadwaita
/// would cut the text short, but it says what is about to happen. (The buttons exist only once the dialog is
/// shown.)
pub fn wrap_button_labels(dialog: &adw::AlertDialog) {
    dialog.connect_map(|dialog| {
        for_each_widget_in(dialog.upcast_ref(), &|widget| {
            let label = widget
                .downcast_ref::<gtk::Button>()
                .and_then(|button| button.child())
                .and_downcast::<gtk::Label>();
            if let Some(label) = label {
                label.set_ellipsize(gtk::pango::EllipsizeMode::None);
                label.set_wrap(true);
                label.set_justify(gtk::Justification::Center);
                widget.set_layout_manager(Some(glib::Object::new::<WrappedLabelLayout>()));
            }
        });
    });
}

glib::wrapper! {
    /// The layout of a button with text on several lines. libadwaita asks for its height without giving a
    /// width, and would give it room for one line only. This layout then uses the width that the button had
    /// last.
    pub struct WrappedLabelLayout(ObjectSubclass<wrapped_label_layout::WrappedLabelLayout>) @extends gtk::LayoutManager;
}

mod wrapped_label_layout {
    use super::*;
    use gtk::subclass::prelude::*;

    #[derive(Default)]
    pub struct WrappedLabelLayout {
        /// The width the button had last; 0: none yet.
        last_width: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for WrappedLabelLayout {
        const NAME: &'static str = "ApertiphHighAsItsLines";
        type Type = super::WrappedLabelLayout;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for WrappedLabelLayout {}

    impl LayoutManagerImpl for WrappedLabelLayout {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            button: &gtk::Widget,
            orientation: gtk::Orientation,
            for_size: i32,
        ) -> (i32, i32, i32, i32) {
            let Some(label) = button.first_child() else { return (0, 0, -1, -1) };
            let uses_last_width =
                orientation == gtk::Orientation::Vertical && for_size < 0 && self.last_width.get() > 0;
            label.measure(orientation, if uses_last_width { self.last_width.get() } else { for_size })
        }

        fn allocate(&self, button: &gtk::Widget, width: i32, height: i32, baseline: i32) {
            if let Some(label) = button.first_child() {
                label.allocate(width, height, baseline, None);
            }
            if self.last_width.replace(width) != width {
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

/// What the Return key does in `confirm`.
#[derive(Clone, Copy, PartialEq)]
pub enum ReturnKeyAction {
    Confirms,
    Cancels,
}

/// Asks before something is taken away. Returns true if the user chooses the button with `button_label`.
pub async fn confirm(
    parent: &impl IsA<gtk::Widget>,
    heading: &str,
    body: &str,
    button_label: &str,
    return_key_action: ReturnKeyAction,
) -> bool {
    let dialog = adw::AlertDialog::new(Some(heading), Some(body));
    dialog.add_responses(&[("cancel", &t!("common.cancel")), ("yes", button_label)]);
    dialog.set_response_appearance("yes", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some(if return_key_action == ReturnKeyAction::Confirms {
        "yes"
    } else {
        "cancel"
    }));
    dialog.set_close_response("cancel");
    wrap_button_labels(&dialog);
    dialog.choose_future(Some(parent)).await == "yes"
}
