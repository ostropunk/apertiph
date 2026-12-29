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
    pub zoom: gtk::Box,
    pub fullscreen: gtk::Button,
    pub info: gtk::ToggleButton,
    pub menu: gtk::MenuButton,
}

/// What the ☰ menu is made for.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct MenuState {
    /// A picture is open; it is on screen (decoded); its name's ending is wrong.
    pub file: bool,
    pub shown: bool,
    pub misnamed: bool,
    /// It can be edited (not animated).
    pub edit: bool,
    /// More than one picture to step through.
    pub many: bool,
}

impl MenuState {
    pub fn menu_for(self) -> organise::MenuFor {
        let MenuState { shown, misnamed, edit, .. } = self;
        organise::MenuFor { rotate: shown, edit, misnamed, ..Default::default() }
    }
}

/// The room (sp) the information needs beside the picture.
const INFO_BESIDE: f64 = 480.0;
/// The least room (pixels) the page asks for, as the library's.
const LEAST_WIDTH: i32 = 440;

/// The viewer's ☰ menu: the picture menu with a picture open (Rotate only while it's shown), the
/// slideshow with more than one, and the rest.
pub(super) fn menu(state: MenuState) -> gio::Menu {
    let menu = if state.file { organise::picture_menu(state.menu_for(), &[]) } else { gio::Menu::new() };
    if state.many {
        menu.append_section(None, &slideshow_menu());
    }
    menu.append_section(None, &organise::open_menu());
    let other = gio::Menu::new();
    other.append(Some(&t!("menu.shortcuts")), Some("win.shortcuts"));
    menu.append_section(None, &other);
    menu
}

pub(super) fn widgets() -> Widgets {
    let title = adw::WindowTitle::new("Apertiph", "");
    // Only the title: everything else is on the bar over the picture (controls).
    let header = adw::HeaderBar::builder().title_widget(&title).build();

    let info_toggle = gtk::ToggleButton::builder()
        .icon_name("apertiph-info-symbolic")
        .tooltip_text(t!("viewer.information"))
        .focus_on_click(false)
        .build();
    info_toggle.update_property(&[gtk::accessible::Property::Label(&t!("viewer.information"))]);
    let menu_button = ui::menu_button(&menu(MenuState::default()));
    let fullscreen =
        ui::icon_button("view-fullscreen-symbolic", &t!("viewer.fullscreen"), "viewer.fullscreen");
    let zoom_box = gtk::Box::builder().css_classes(["linked"]).build();
    let zoom_button = gtk::Button::builder()
        .label("100%")
        .action_name("viewer.zoom-toggle")
        .focus_on_click(false)
        .width_request(64)
        .build();
    zoom_box.append(&ui::icon_button("zoom-out-symbolic", &t!("zoom.out"), "viewer.zoom-out"));
    zoom_box.append(&zoom_button);
    zoom_box.append(&ui::icon_button("zoom-in-symbolic", &t!("zoom.in"), "viewer.zoom-in"));

    let canvas = Canvas::default();
    canvas.set_focusable(true);
    let scroller = gtk::ScrolledWindow::builder().child(&canvas).hexpand(true).vexpand(true).build();

    let empty = adw::StatusPage::builder()
        .icon_name("apertiph-picture-symbolic")
        .title(t!("viewer.nothing_open"))
        .description(t!("viewer.nothing_open_note"))
        .build();
    let open_button = gtk::Button::builder()
        .label(t!("menu.open_picture"))
        .action_name("win.open")
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .build();
    empty.set_child(Some(&open_button));
    let error_page = adw::StatusPage::builder()
        .icon_name("apertiph-picture-missing-symbolic")
        .title(t!("viewer.cant_show"))
        .build();
    // The scrolled window in it takes the focus: it gets a role that can have a name (`explain_error`).
    if let Some(inner) = error_page.first_child() {
        inner.set_accessible_role(gtk::AccessibleRole::Group);
    }
    // It holds the picture's focus meanwhile (else a button of the bar would get it).
    let spinner = ui::spinner();
    spinner.set_focusable(true);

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
    let more: [gtk::Widget; 4] = [
        zoom_box.clone().upcast(),
        fullscreen.clone().upcast(),
        info_toggle.clone().upcast(),
        menu_button.clone().upcast(),
    ];
    let (overlay, controls) = controls::build(&stack, &more);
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

    // With little room (or large text) the information lies over the picture, not beside it.
    let sized =
        adw::BreakpointBin::builder().child(&toolbar).width_request(LEAST_WIDTH).height_request(200).build();
    let over = adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        INFO_BESIDE,
        adw::LengthUnit::Sp,
    );
    let over = adw::Breakpoint::new(over);
    over.add_setter(&split, "collapsed", Some(&true.to_value()));
    over.add_setter(&split, "min-sidebar-width", Some(&200.0.to_value()));
    sized.add_breakpoint(over);

    let page = adw::NavigationPage::builder().title(t!("viewer.picture")).tag("viewer").child(&sized).build();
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
        header: Header { zoom: zoom_box, fullscreen, info: info_toggle, menu: menu_button },
    }
}
