//! The edit page's widgets, and its actions (`edit.…`).

use super::*;
use image::Rgba;
use tools::{COLOURS, COVER_KINDS, CROP_SHAPES, SHAPE_KINDS, SIZE_FACTORS, TOOLS};

pub(super) struct Widgets {
    pub title: adw::WindowTitle,
    pub stack: gtk::Stack,
    pub canvas: Canvas,
    /// Around the canvas. The text field's popover is attached to it.
    pub canvas_overlay: gtk::Overlay,
    tool_choices: adw::WrapBox,
    cover_choices: adw::WrapBox,
    shape_kind_choices: adw::WrapBox,
    crop_shape_choices: adw::WrapBox,
    /// Shows the size of the crop.
    crop_size_label: gtk::Inscription,
    /// Colours and sizes.
    colour_and_size_choices: [adw::WrapBox; 2],
    /// (action, widget): each widget shows only while its action can be done.
    action_widgets: Vec<(&'static str, gtk::Widget)>,
    done_button: gtk::Button,
    save_button: gtk::Button,
    /// `save_button` in the header, and the same button in the separate row.
    save_buttons: [gtk::Button; 2],
    /// Moves Cancel, Save a Copy and Done from the header to a row of their own.
    narrow_breakpoint: adw::Breakpoint,
    menu_button: gtk::MenuButton,
    /// The state that the buttons and the ☰ menu show now.
    shown_state: Cell<Option<PageState>>,
}

/// What can be done now.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct PageState {
    pub is_open: bool,
    pub is_in_library: bool,
    pub has_edits: bool,
    /// There are edits to take away.
    pub has_removable_edits: bool,
}

impl Widgets {
    /// Call this before Save a Copy is hidden, when there is nothing more to save: if it has the focus,
    /// the picture gets it. Otherwise GTK would give it to whatever button comes next.
    pub fn move_focus_from_save(&self) {
        if self.save_buttons.iter().any(|button| button.is_focus()) {
            self.canvas.grab_focus();
        }
    }

    /// Shows the choices for what this tool makes. None: no picture is open, so none show.
    pub fn show_choices(&self, tool: Option<Tool>) {
        self.tool_choices.set_visible(tool.is_some());
        self.cover_choices.set_visible(tool == Some(Tool::Hide));
        self.shape_kind_choices.set_visible(tool == Some(Tool::Shape));
        self.crop_shape_choices.set_visible(tool == Some(Tool::Crop));
        self.crop_size_label.set_visible(tool == Some(Tool::Crop));
        let has_colour_and_size = !matches!(tool, None | Some(Tool::Select | Tool::Hide | Tool::Crop));
        self.colour_and_size_choices.iter().for_each(|choices| choices.set_visible(has_colour_and_size));
    }

    pub fn show_crop_size(&self, visible_area: PixelRect) {
        self.crop_size_label.set_text(Some(&t!(
            "edit.crop_size",
            width = visible_area.w,
            height = visible_area.h
        )));
    }

    pub fn update(&self, state: PageState) {
        if self.shown_state.replace(Some(state)) == Some(state) {
            return;
        }
        self.done_button.set_visible(state.is_open && state.is_in_library);
        // For a picture that isn't in the library, a copy is the only way to save the edits.
        let can_save_copy = state.is_open && !state.is_in_library && state.has_edits;
        self.save_button.set_visible(can_save_copy);
        let needed_width =
            if self.save_button.get_visible() { WIDTH_WITH_SAVE_SP } else { WIDTH_WITH_DONE_SP };
        self.narrow_breakpoint.set_condition(Some(&narrower_than(needed_width)));
        self.menu_button.set_menu_model(Some(&build_menu(state)));
    }
}

fn build_menu(state: PageState) -> gio::Menu {
    let menu = gio::Menu::new();
    let section = gio::Menu::new();
    if state.has_edits && state.is_in_library {
        section.append(Some(&t!("edit.save_copy")), Some("edit.save-copy"));
    }
    if state.has_removable_edits {
        section.append(Some(&t!("edit.remove")), Some("edit.remove"));
    }
    if section.n_items() > 0 {
        menu.append_section(None, &section);
    }
    let common_section = gio::Menu::new();
    common_section.append(Some(&t!("menu.shortcuts")), Some("win.shortcuts"));
    menu.append_section(None, &common_section);
    menu
}

/// Cancel, Save a Copy and Done, where they are now: in the header, or in a row of their own.
struct ButtonRow {
    boxes: Vec<gtk::Box>,
    /// The order is the same in both rows, so that the focus can go from a button to its twin.
    buttons: [gtk::Button; 3],
}

struct WeakButtonRow {
    boxes: Vec<glib::WeakRef<gtk::Box>>,
    buttons: [glib::WeakRef<gtk::Button>; 3],
}

impl ButtonRow {
    fn downgrade(&self) -> WeakButtonRow {
        WeakButtonRow {
            boxes: self.boxes.iter().map(|container| container.downgrade()).collect(),
            buttons: self.buttons.each_ref().map(|button| button.downgrade()),
        }
    }
}

impl WeakButtonRow {
    fn set_visible(&self, is_visible: bool) {
        self.boxes
            .iter()
            .filter_map(|container| container.upgrade())
            .for_each(|container| container.set_visible(is_visible));
    }

    /// The widget with the focus in the window.
    fn window_focus(&self) -> Option<gtk::Widget> {
        self.boxes.first()?.upgrade()?.root()?.focus()
    }

    /// Shows this row and hides `other`. If a button in `other` had the focus, the same button here gets
    /// it. Any other widget keeps the focus, but has to be given it again: the page is off the screen
    /// for a frame, and GTK would move the focus on.
    fn show_instead_of(&self, other: &WeakButtonRow) {
        self.set_visible(true);
        if let Some(focused_widget) = self.window_focus() {
            let is_focused = |button: &glib::WeakRef<gtk::Button>| {
                button.upgrade().is_some_and(|button| button == focused_widget)
            };
            let own_button =
                other.buttons.iter().position(is_focused).and_then(|index| self.buttons[index].upgrade());
            own_button.map_or(focused_widget, |button| button.upcast()).grab_focus();
        }
        other.set_visible(false);
    }
}

/// A button with a text on it, not an icon.
fn text_button(label: &str, tooltip: &str, action: &str) -> gtk::Button {
    gtk::Button::builder()
        .label(label)
        .tooltip_text(tooltip)
        .action_name(action)
        .focus_on_click(false)
        .build()
}

/// A button for each choice of the action `edit.{action}`; one of them is pressed at a time. Where there
/// is little room, they continue on a new line. Each choice is (value, label, tooltip).
fn choice_buttons(name: &str, action: &str, choices: &[(&str, String, String)]) -> adw::WrapBox {
    let group = adw::WrapBox::builder()
        .child_spacing(3)
        .line_spacing(3)
        .align(0.5)
        .accessible_role(gtk::AccessibleRole::Group)
        .build();
    group.upcast_ref::<gtk::Widget>().update_property(&[gtk::accessible::Property::Label(name)]);
    for (choice, label, tooltip) in choices {
        let button = gtk::ToggleButton::builder()
            .tooltip_text(tooltip)
            .action_name(format!("edit.{action}"))
            .action_target(&choice.to_variant())
            .focus_on_click(false)
            .build();
        // A screen reader says little about a dot of colour or a single letter, so the button gets a
        // spoken label. The visible label is a child widget: a button's own label would be read out
        // instead of the spoken one.
        let (content, spoken_label) = match tools::choice_by_name(&COLOURS, choice) {
            Some(colour) => (colour_dot(colour).upcast::<gtk::Widget>(), label),
            // The label is a letter for a size, or numbers for a crop shape.
            None if needs_spoken_tooltip(choice) => (gtk::Label::new(Some(label)).upcast(), tooltip),
            None => (gtk::Label::new(Some(label)).upcast(), label),
        };
        button.set_child(Some(&content));
        button.update_property(&[gtk::accessible::Property::Label(spoken_label)]);
        group.append(&button);
    }
    group
}

/// Whether a choice's label is only a letter or numbers, so that a screen reader should say its tooltip.
fn needs_spoken_tooltip(choice: &str) -> bool {
    tools::choice_by_name(&SIZE_FACTORS, choice).is_some()
        || matches!(tools::choice_by_name(&CROP_SHAPES, choice), Some(CropShape::Ratio(..)))
}

/// A dot of the colour, with a ring that stands out from it.
fn colour_dot(colour: Colour) -> gtk::Image {
    const SIDE_PX: u32 = 32;
    let dot_image = RgbaImage::from_fn(SIDE_PX, SIDE_PX, |x, y| {
        let centre = f64::from(SIDE_PX) / 2.0;
        let distance_from_centre = (f64::from(x) + 0.5 - centre).hypot(f64::from(y) + 0.5 - centre);
        let Colour([r, g, b]) =
            if distance_from_centre > centre - 3.0 { colour.contrasting() } else { colour };
        Rgba([r, g, b, ((centre - distance_from_centre).clamp(0.0, 1.0) * 255.0) as u8])
    });
    let dot = gtk::Image::builder().paintable(&ui::texture(dot_image)).pixel_size(16).build();
    dot.set_accessible_role(gtk::AccessibleRole::Presentation);
    dot
}

/// Room around the picture for the part of a handle that is outside its edge, and for taking hold of it
/// there.
const HANDLE_MARGIN_PX: f64 = 12.0;

/// The page needs at least this width, the same as the library page.
const MIN_PAGE_WIDTH_PX: i32 = 440;

/// The page's width that lets Cancel and Done, or the longer Save a Copy, fit in the header beside the
/// window's own buttons. (sp: pixels that grow with the text size.)
const WIDTH_WITH_DONE_SP: f64 = 420.0;
const WIDTH_WITH_SAVE_SP: f64 = 500.0;

fn narrower_than(width_sp: f64) -> adw::BreakpointCondition {
    let condition_type = adw::BreakpointConditionLengthType::MaxWidth;
    adw::BreakpointCondition::new_length(condition_type, width_sp, adw::LengthUnit::Sp)
}

/// The height of a bar at the bottom, while its buttons fit in one line.
const BAR_HEIGHT_PX: i32 = 46;

fn bottom_bar() -> gtk::Box {
    gtk::Box::builder().height_request(BAR_HEIGHT_PX).css_classes(["toolbar"]).build()
}

pub(super) fn build_widgets() -> (adw::NavigationPage, gio::SimpleActionGroup, Widgets) {
    let title = adw::WindowTitle::new(&t!("edit.picture"), "");
    let header = adw::HeaderBar::builder().title_widget(&title).show_back_button(false).build();
    let cancel_button = text_button(&t!("common.cancel"), &t!("common.cancel"), "edit.leave");
    let header_start = gtk::Box::builder().build();
    header_start.append(&cancel_button);
    header.pack_start(&header_start);
    let done_button = text_button(&t!("edit.done"), &t!("edit.done"), "edit.done");
    let save_button = text_button(&t!("edit.save_copy"), &t!("edit.save_copy"), "edit.save-copy");
    let header_end = gtk::Box::builder().spacing(6).build();
    for button in [&save_button, &done_button] {
        button.add_css_class("suggested-action");
        header_end.append(button);
    }
    header.pack_end(&header_end);
    // Where there is little room, or with large text, these buttons are in a row of their own.
    let separate_row = gtk::Box::builder().spacing(6).visible(false).css_classes(["toolbar"]).build();
    let duplicate_button = |button: &gtk::Button| {
        let duplicate = text_button(&button.label().unwrap_or_default(), "", "");
        duplicate.set_tooltip_text(button.tooltip_text().as_deref());
        duplicate.set_action_name(button.action_name().as_deref());
        duplicate
    };
    let row_cancel_button = duplicate_button(&cancel_button);
    separate_row.append(&row_cancel_button);
    separate_row.append(&gtk::Box::builder().hexpand(true).build());
    let [row_save_button, row_done_button] = [&save_button, &done_button].map(|button| {
        let duplicate = duplicate_button(button);
        duplicate.add_css_class("suggested-action");
        button.bind_property("visible", &duplicate, "visible").sync_create().build();
        separate_row.append(&duplicate);
        duplicate
    });
    let header_buttons = ButtonRow {
        boxes: vec![header_start, header_end],
        buttons: [cancel_button, save_button.clone(), done_button.clone()],
    };
    let row_save_button_clone = row_save_button.clone();
    let separate_row_buttons = ButtonRow {
        boxes: vec![separate_row.clone()],
        buttons: [row_cancel_button, row_save_button, row_done_button],
    };
    let menu_button = ui::menu_button(&gio::Menu::new());
    header.pack_end(&menu_button);

    let canvas = Canvas::default();
    canvas.set_focusable(true);
    canvas.set_hexpand(true);
    canvas.set_vexpand(true);
    // The handles at the picture's own corners are whole, and can be taken hold of.
    canvas.set_free_margin(HANDLE_MARGIN_PX);
    let spinner = ui::spinner();
    let stack = gtk::Stack::new();
    stack.add_named(&spinner, Some("loading"));
    let canvas_overlay = gtk::Overlay::builder().child(&canvas).build();
    stack.add_named(&canvas_overlay, Some("picture"));

    let undo_button = ui::icon_button("apertiph-undo-symbolic", &t!("edit.undo"), "edit.undo");
    let redo_button = ui::icon_button("apertiph-redo-symbolic", &t!("edit.redo"), "edit.redo");
    let delete_button = text_button(&t!("edit.delete"), &t!("edit.delete_note"), "edit.delete");
    let [select, text, hide, draw, arrow, shape, crop] = TOOLS.map(|(name, _)| name);
    let tool_choices = choice_buttons(
        &t!("edit.tools"),
        "tool",
        &[
            (select, t!("edit.select"), t!("edit.select_note")),
            (text, t!("edit.text"), t!("edit.text_note")),
            (hide, t!("edit.hide"), t!("edit.hide_note")),
            (draw, t!("edit.draw"), t!("edit.draw_note")),
            (arrow, t!("edit.arrow"), t!("edit.arrow_note")),
            (shape, t!("edit.shape"), t!("edit.shape_note")),
            (crop, t!("edit.crop"), t!("edit.crop_note")),
        ],
    );
    let [blur, solid] = COVER_KINDS.map(|(name, _)| name);
    let cover_choices = choice_buttons(
        &t!("edit.cover"),
        "cover",
        &[(blur, t!("edit.blur"), t!("edit.blur_note")), (solid, t!("edit.solid"), t!("edit.solid_note"))],
    );
    let choice_with_label_as_tooltip = |name, label: String| (name, label.clone(), label);
    let [square, ellipse, line] = SHAPE_KINDS.map(|(name, _)| name);
    let shape_kind_choices = choice_buttons(
        &t!("edit.shape"),
        "form",
        &[
            choice_with_label_as_tooltip(square, t!("edit.box")),
            choice_with_label_as_tooltip(ellipse, t!("edit.ellipse")),
            choice_with_label_as_tooltip(line, t!("edit.line")),
        ],
    );
    let crop_shape_choice = |(name, shape): (&'static str, CropShape)| match shape {
        CropShape::Free => (name, t!("edit.crop_free"), t!("edit.crop_free_note")),
        CropShape::Original => (name, t!("edit.crop_original"), t!("edit.crop_original_note")),
        CropShape::Ratio(w, h) => (name, name.to_string(), t!("edit.crop_sides", width = w, height = h)),
    };
    let crop_shape_choices =
        choice_buttons(&t!("edit.crop_shape"), "crop-shape", &CROP_SHAPES.map(crop_shape_choice));
    // Its width stays the same whatever it says. If the bars were laid out anew, that would end a
    // finger's drag (GTK then gives the drag the mouse's position).
    let crop_size_label =
        gtk::Inscription::builder().css_classes(["numeric", "dim-label"]).min_chars(11).nat_chars(13).build();
    let [amber, blue, white, black] = COLOURS.map(|(name, _)| name);
    let colour_choices = choice_buttons(
        &t!("edit.colour"),
        "colour",
        &[
            choice_with_label_as_tooltip(amber, t!("edit.amber")),
            choice_with_label_as_tooltip(blue, t!("edit.blue")),
            choice_with_label_as_tooltip(white, t!("edit.white")),
            choice_with_label_as_tooltip(black, t!("edit.black")),
        ],
    );
    let [small, medium, large] = SIZE_FACTORS.map(|(name, _)| name);
    let size_choices = choice_buttons(
        &t!("edit.size"),
        "size",
        &[
            (small, t!("edit.small_letter"), t!("edit.small")),
            (medium, t!("edit.medium_letter"), t!("edit.medium")),
            (large, t!("edit.large_letter"), t!("edit.large")),
        ],
    );
    let choices_box = adw::WrapBox::builder()
        .child_spacing(12)
        .line_spacing(6)
        .align(0.5)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    [&cover_choices, &shape_kind_choices, &crop_shape_choices, &colour_choices, &size_choices]
        .iter()
        .for_each(|choices| choices_box.append(*choices));
    choices_box.append(&crop_size_label);
    // This bar is always as high, so that the picture stays where it is when other choices show.
    let options_bar = bottom_bar();
    options_bar.append(&choices_box);
    delete_button.set_valign(gtk::Align::Center);
    options_bar.append(&delete_button);
    let tool_bar = bottom_bar();
    tool_bar.append(&undo_button);
    tool_bar.append(&redo_button);
    tool_choices.set_hexpand(true);
    tool_choices.set_valign(gtk::Align::Center);
    tool_bar.append(&tool_choices);

    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&header);
    toolbar_view.add_top_bar(&separate_row);
    toolbar_view.add_bottom_bar(&options_bar);
    toolbar_view.add_bottom_bar(&tool_bar);
    toolbar_view.set_content(Some(&stack));
    let breakpoint_bin = adw::BreakpointBin::builder()
        .child(&toolbar_view)
        .width_request(MIN_PAGE_WIDTH_PX)
        .height_request(200)
        .build();
    let narrow_breakpoint = adw::Breakpoint::new(narrower_than(WIDTH_WITH_DONE_SP));
    // Not by the breakpoint's setters: they would leave the focus to GTK, which gives it to any button.
    let show_row = |row: &ButtonRow, other: &ButtonRow| {
        let (row, other) = (row.downgrade(), other.downgrade());
        move |_: &adw::Breakpoint| row.show_instead_of(&other)
    };
    narrow_breakpoint.connect_apply(show_row(&separate_row_buttons, &header_buttons));
    narrow_breakpoint.connect_unapply(show_row(&header_buttons, &separate_row_buttons));
    breakpoint_bin.add_breakpoint(narrow_breakpoint.clone());
    // Left by Cancel, Done or Escape, which ask about unfinished edits; never by a swipe.
    let page = adw::NavigationPage::builder()
        .title(t!("edit.picture"))
        // The same word as in its actions (`edit.…`): `keys::toast_key_controller` finds them by it.
        .tag("edit")
        .can_pop(false)
        .child(&breakpoint_bin)
        .build();
    let actions = gio::SimpleActionGroup::new();
    page.insert_action_group("edit", Some(&actions));
    page.add_controller(keys::page_key_controller("edit."));
    let action_widgets = vec![
        ("undo", undo_button.upcast()),
        ("redo", redo_button.upcast()),
        ("delete", delete_button.upcast()),
    ];
    let colour_and_size_choices = [colour_choices, size_choices];
    let shown_state = Cell::new(None);
    let widgets = Widgets {
        title,
        stack,
        canvas,
        canvas_overlay,
        tool_choices,
        cover_choices,
        shape_kind_choices,
        crop_shape_choices,
        crop_size_label,
        colour_and_size_choices,
        action_widgets,
        done_button,
        save_buttons: [save_button.clone(), row_save_button_clone],
        save_button,
        narrow_breakpoint,
        menu_button,
        shown_state,
    };
    (page, actions, widgets)
}

impl Editor {
    pub(super) fn add_actions(self: &Rc<Self>) {
        type Handler = fn(&Rc<Editor>);
        let actions: &[(&str, Handler)] = &[
            ("undo", |editor| editor.step_history(History::undo)),
            ("redo", |editor| editor.step_history(History::redo)),
            ("put", |editor| editor.place_in_middle()),
            ("next", |editor| editor.choose_next_item()),
            ("delete", |editor| editor.delete_chosen()),
            ("done", |editor| editor.finish_editing()),
            ("leave", |editor| editor.ask_and_leave(|_| {})),
            ("save-copy", |editor| editor.ask_where_to_save_copy()),
            ("remove", |editor| editor.remove_all_edits()),
        ];
        for &(name, handler) in actions {
            let action = ui::new_action(name, self, move |editor| {
                // A key held down goes on through the items, but does everything else once.
                if !editor.is_dragging.get() && (name == "next" || !keys::is_from_key_repeat()) {
                    handler(editor);
                }
            });
            for (_, widget) in
                self.widgets.action_widgets.iter().filter(|(action_name, _)| *action_name == name)
            {
                action.bind_property("enabled", widget, "visible").sync_create().build();
            }
            self.actions.add_action(&action);
        }
        for (name, tool) in TOOLS {
            self.actions.add_action(&ui::new_action(name, self, move |editor| {
                if !editor.is_dragging.get() {
                    editor.choose_tool(tool);
                }
            }));
        }
        for (option, _) in ToolOptions::default().chosen_names() {
            let action =
                gio::SimpleAction::new_stateful(option, Some(glib::VariantTy::STRING), &"".to_variant());
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, choice| {
                let (Some(editor), Some(choice)) = (weak.upgrade(), choice.and_then(|value| value.str()))
                else {
                    return;
                };
                match tools::choice_by_name(&TOOLS, choice).filter(|_| option == "tool") {
                    Some(tool) => editor.choose_tool(tool),
                    None => editor.set_tool_option(option, choice),
                }
            });
            self.actions.add_action(&action);
        }
    }
}
