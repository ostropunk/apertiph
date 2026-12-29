//! The viewer page's widgets: header bar, picture, info panel. They are only built here; the other
//! files connect them to what they do.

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
    pub info_split_view: adw::OverlaySplitView,
    pub info_box: gtk::Box,
    pub zoom_button: gtk::Button,
    pub actions: gio::SimpleActionGroup,
    pub overlay: gtk::Overlay,
    pub controls: controls::Controls,
    pub optional_controls: OptionalControls,
}

/// The controls on the bar over the picture that show only when they can do something. (`controls` has
/// the rest of the bar.)
pub(super) struct OptionalControls {
    pub zoom_box: gtk::Box,
    pub fullscreen_button: gtk::Button,
    pub info_toggle: gtk::ToggleButton,
    pub menu_button: gtk::MenuButton,
}

/// What the ☰ menu depends on.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct MenuState {
    /// A picture is open.
    pub has_picture: bool,
    /// It is on screen (decoded).
    pub is_picture_shown: bool,
    /// Its name has the wrong extension.
    pub is_misnamed: bool,
    /// It can be edited (not animated).
    pub can_edit: bool,
    /// More than one picture to step through.
    pub has_many: bool,
}

impl MenuState {
    pub fn picture_menu_context(self) -> organise::PictureMenuContext {
        let MenuState { is_picture_shown, is_misnamed, can_edit, .. } = self;
        organise::PictureMenuContext {
            can_turn: is_picture_shown,
            can_edit,
            has_misnamed: is_misnamed,
            ..Default::default()
        }
    }
}

/// In a page narrower than this (sp), the information lies over the picture, not beside it.
const MIN_WIDTH_FOR_INFO_BESIDE_SP: f64 = 480.0;
/// The least width (pixels) of the page, the same as the library page's.
const MIN_PAGE_WIDTH_PX: i32 = 440;

/// The viewer's ☰ menu: the picture menu with a picture open (Rotate only while it's shown), the
/// slideshow with more than one, and the rest.
pub(super) fn main_menu(state: MenuState) -> gio::Menu {
    let menu = if state.has_picture {
        organise::picture_menu(state.picture_menu_context(), &[])
    } else {
        gio::Menu::new()
    };
    if state.has_many {
        menu.append_section(None, &slideshow_menu());
    }
    menu.append_section(None, &organise::menu_items_for_opening());
    let help_section = gio::Menu::new();
    help_section.append(Some(&t!("menu.shortcuts")), Some("win.shortcuts"));
    menu.append_section(None, &help_section);
    menu
}

pub(super) fn build_widgets() -> Widgets {
    let title = adw::WindowTitle::new("Apertiph", "");
    // Only the title: everything else is on the bar over the picture (controls).
    let header_bar = adw::HeaderBar::builder().title_widget(&title).build();

    let info_toggle = gtk::ToggleButton::builder()
        .icon_name("apertiph-info-symbolic")
        .tooltip_text(t!("viewer.information"))
        .focus_on_click(false)
        .build();
    info_toggle.update_property(&[gtk::accessible::Property::Label(&t!("viewer.information"))]);
    let menu_button = ui::menu_button(&main_menu(MenuState::default()));
    let fullscreen_button =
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

    let empty_page = adw::StatusPage::builder()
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
    empty_page.set_child(Some(&open_button));
    let error_page = adw::StatusPage::builder()
        .icon_name("apertiph-picture-missing-symbolic")
        .title(t!("viewer.cant_show"))
        .build();
    // The scrolled window in it takes the focus: it gets a role that can have a name (`explain_error`).
    if let Some(scrolled_window) = error_page.first_child() {
        scrolled_window.set_accessible_role(gtk::AccessibleRole::Group);
    }
    // The spinner takes the focus while it shows in place of the picture (else a button of the bar
    // would get it).
    let spinner = ui::spinner();
    spinner.set_focusable(true);

    let stack = gtk::Stack::new();
    stack.add_named(&empty_page, Some("empty"));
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
    let more_widgets: [gtk::Widget; 4] = [
        zoom_box.clone().upcast(),
        fullscreen_button.clone().upcast(),
        info_toggle.clone().upcast(),
        menu_button.clone().upcast(),
    ];
    let (overlay, controls) = controls::build(&stack, &more_widgets);
    let info_split_view = adw::OverlaySplitView::builder()
        .content(&overlay)
        .sidebar(&info_scroller)
        .sidebar_position(gtk::PackType::End)
        .show_sidebar(false)
        .min_sidebar_width(280.0)
        .build();
    info_toggle
        .bind_property("active", &info_split_view, "show-sidebar")
        .bidirectional()
        .sync_create()
        .build();

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header_bar);
    toolbar.set_content(Some(&info_split_view));

    // In a narrow page (or with large text) the information lies over the picture, not beside it.
    let breakpoint_bin = adw::BreakpointBin::builder()
        .child(&toolbar)
        .width_request(MIN_PAGE_WIDTH_PX)
        .height_request(200)
        .build();
    let narrow_condition = adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        MIN_WIDTH_FOR_INFO_BESIDE_SP,
        adw::LengthUnit::Sp,
    );
    let narrow_breakpoint = adw::Breakpoint::new(narrow_condition);
    narrow_breakpoint.add_setter(&info_split_view, "collapsed", Some(&true.to_value()));
    narrow_breakpoint.add_setter(&info_split_view, "min-sidebar-width", Some(&200.0.to_value()));
    breakpoint_bin.add_breakpoint(narrow_breakpoint);

    let page = adw::NavigationPage::builder()
        .title(t!("viewer.picture"))
        .tag("viewer")
        .child(&breakpoint_bin)
        .build();
    let actions = gio::SimpleActionGroup::new();
    page.insert_action_group("viewer", Some(&actions));
    page.add_controller(keys::page_key_controller("viewer."));

    Widgets {
        page,
        title,
        toolbar,
        stack,
        scroller,
        canvas,
        error_page,
        info_split_view,
        info_box,
        zoom_button,
        actions,
        overlay,
        controls,
        optional_controls: OptionalControls { zoom_box, fullscreen_button, info_toggle, menu_button },
    }
}
