//! The viewer page's widgets: header bar, picture, info panel. Only building; what they do is
//! wired in the viewer.

use super::*;

/// The widgets the viewer keeps.
pub(super) struct Widgets {
    pub page: adw::NavigationPage,
    pub title: adw::WindowTitle,
    pub toolbar: adw::ToolbarView,
    pub stack: gtk::Stack,
    pub scroller: gtk::ScrolledWindow,
    pub canvas: Canvas,
    pub error_page: adw::StatusPage,
    pub split: adw::OverlaySplitView,
    pub info_box: gtk::Box,
    pub zoom_button: gtk::Button,
    pub actions: gio::SimpleActionGroup,
    pub overlay: gtk::Overlay,
    pub controls: controls::Controls,
    pub header: Header,
}

/// The header bar's parts that show only when they can do something.
pub(super) struct Header {
    pub steps: gtk::Box,
    pub zoom: gtk::Box,
    pub fullscreen: gtk::Button,
    pub info: gtk::ToggleButton,
    pub menu: gtk::MenuButton,
}

/// The viewer's ☰ menu: the picture menu with a picture open (Rotate only while it's shown), the
/// slideshow with more than one, and the rest.
pub(super) fn menu(file: bool, shown: bool, many: bool) -> gio::Menu {
    let menu = if file { organise::picture_menu(false, shown) } else { gio::Menu::new() };
    if many {
        menu.append_section(None, &slideshow_menu());
    }
    menu.append_section(None, &organise::open_menu());
    let other = gio::Menu::new();
    other.append(Some("Keyboard Shortcuts"), Some("win.shortcuts"));
    menu.append_section(None, &other);
    menu
}

pub(super) fn widgets() -> Widgets {
    let title = adw::WindowTitle::new("Snaps", "");
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    let steps = gtk::Box::builder().css_classes(["linked"]).build();
    steps.append(&icon_button("go-previous-symbolic", "Previous picture", "viewer.previous"));
    steps.append(&icon_button("go-next-symbolic", "Next picture", "viewer.next"));
    header.pack_start(&steps);

    let info_toggle = gtk::ToggleButton::builder()
        .icon_name("snaps-info-symbolic")
        .tooltip_text("Information")
        .focus_on_click(false)
        .build();
    info_toggle.update_property(&[gtk::accessible::Property::Label("Information")]);
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text("Menu")
        .menu_model(&menu(false, false, false))
        .primary(true)
        .build();
    menu_button.update_property(&[gtk::accessible::Property::Label("Menu")]);
    header.pack_end(&menu_button);
    header.pack_end(&info_toggle);
    let fullscreen = icon_button("view-fullscreen-symbolic", "Full screen", "viewer.fullscreen");
    header.pack_end(&fullscreen);
    let zoom_box = gtk::Box::builder().css_classes(["linked"]).build();
    let zoom_button = gtk::Button::builder()
        .label("100%")
        .action_name("viewer.zoom-toggle")
        .focus_on_click(false)
        .width_request(64)
        .build();
    zoom_box.append(&icon_button("zoom-out-symbolic", "Zoom out", "viewer.zoom-out"));
    zoom_box.append(&zoom_button);
    zoom_box.append(&icon_button("zoom-in-symbolic", "Zoom in", "viewer.zoom-in"));
    header.pack_end(&zoom_box);

    let canvas = Canvas::default();
    canvas.set_focusable(true);
    let scroller = gtk::ScrolledWindow::builder().child(&canvas).hexpand(true).vexpand(true).build();

    let empty = adw::StatusPage::builder()
        .icon_name("snaps-picture-symbolic")
        .title("No picture open")
        .description("Open a picture or a folder, or drop one here.")
        .build();
    let open_button = gtk::Button::builder()
        .label("Open Picture…")
        .action_name("win.open")
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .build();
    empty.set_child(Some(&open_button));
    let error_page = adw::StatusPage::builder()
        .icon_name("snaps-picture-missing-symbolic")
        .title("Can't show this picture")
        .build();
    let spinner = adw::Spinner::builder().width_request(48).height_request(48).build();
    spinner.upcast_ref::<gtk::Widget>().update_property(&[gtk::accessible::Property::Label("Loading")]);

    let stack = gtk::Stack::new();
    stack.add_named(&empty, Some("empty"));
    stack.add_named(&scroller, Some("picture"));
    stack.add_named(&error_page, Some("error"));
    stack.add_named(&spinner, Some("loading"));

    let info_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let info_scroller =
        gtk::ScrolledWindow::builder().child(&info_box).hscrollbar_policy(gtk::PolicyType::Never).build();
    let (overlay, controls) = controls::build(&stack);
    let split = adw::OverlaySplitView::builder()
        .content(&overlay)
        .sidebar(&info_scroller)
        .sidebar_position(gtk::PackType::End)
        .show_sidebar(false)
        .min_sidebar_width(280.0)
        .build();
    info_toggle.bind_property("active", &split, "show-sidebar").bidirectional().sync_create().build();

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&split));

    let page = adw::NavigationPage::builder().title("Picture").tag("viewer").child(&toolbar).build();
    let actions = gio::SimpleActionGroup::new();
    page.insert_action_group("viewer", Some(&actions));
    page.add_controller(keys::page_keys("viewer."));

    Widgets {
        page,
        title,
        toolbar,
        stack,
        scroller,
        canvas,
        error_page,
        split,
        info_box,
        zoom_button,
        actions,
        overlay,
        controls,
        header: Header { steps, zoom: zoom_box, fullscreen, info: info_toggle, menu: menu_button },
    }
}

pub(super) fn icon_button(icon: &str, label: &str, action: &str) -> gtk::Button {
    let b = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(label)
        .action_name(action)
        .focus_on_click(false)
        .build();
    b.update_property(&[gtk::accessible::Property::Label(label)]);
    b
}
