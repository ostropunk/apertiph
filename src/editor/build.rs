//! The edit page's widgets, and its actions (`edit.…`).

use super::*;
use image::Rgba;
use tools::{COLOURS, COVERS, CROP_SHAPES, FORMS, SIZES, TOOLS};

pub(super) struct Widgets {
    pub title: adw::WindowTitle,
    pub stack: gtk::Stack,
    pub canvas: Canvas,
    /// Around the canvas: where the field to write in hangs.
    pub over: gtk::Overlay,
    tools: adw::WrapBox,
    covers: adw::WrapBox,
    forms: adw::WrapBox,
    crop_shapes: adw::WrapBox,
    /// How large the part is that the crop leaves.
    crop_size: gtk::Inscription,
    /// Colours and sizes.
    looks: [adw::WrapBox; 2],
    /// Shown while their action can be done.
    shown_with: Vec<(&'static str, gtk::Widget)>,
    done: gtk::Button,
    save: gtk::Button,
    /// It, and the one in the line of its own.
    saves: [gtk::Button; 2],
    /// Has these two in a line of their own.
    narrow: adw::Breakpoint,
    menu: gtk::MenuButton,
    /// What the ☰ menu was last made for.
    menu_for: Cell<Option<Showing>>,
}

/// What can be done now.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Showing {
    pub open: bool,
    pub in_library: bool,
    pub edited: bool,
    /// There are edits to take away.
    pub removable: bool,
}

impl Widgets {
    /// Before there is nothing to save any more: the keys are the picture's again then, not those of
    /// whatever button comes next.
    pub fn leave_save(&self) {
        if self.saves.iter().any(|b| b.is_focus()) {
            self.canvas.grab_focus();
        }
    }

    /// The choices there are for what this tool makes; None: nothing is open.
    pub fn show_choices(&self, tool: Option<Tool>) {
        self.tools.set_visible(tool.is_some());
        self.covers.set_visible(tool == Some(Tool::Hide));
        self.forms.set_visible(tool == Some(Tool::Shape));
        self.crop_shapes.set_visible(tool == Some(Tool::Crop));
        self.crop_size.set_visible(tool == Some(Tool::Crop));
        let looks = !matches!(tool, None | Some(Tool::Select | Tool::Hide | Tool::Crop));
        self.looks.iter().for_each(|l| l.set_visible(looks));
    }

    pub fn show_crop_size(&self, shown: Area) {
        self.crop_size.set_text(Some(&t!("edit.crop_size", width = shown.w, height = shown.h)));
    }

    pub fn update(&self, s: Showing) {
        if self.menu_for.replace(Some(s)) == Some(s) {
            return;
        }
        self.done.set_visible(s.open && s.in_library);
        // The one way to finish a picture the library doesn't have.
        let is_to_save = s.open && !s.in_library && s.edited;
        self.save.set_visible(is_to_save);
        let room = if self.save.get_visible() { ROOM_FOR_SAVE } else { ROOM_FOR_DONE };
        self.narrow.set_condition(Some(&narrower_than(room)));
        self.menu.set_menu_model(Some(&menu(s)));
    }
}

fn menu(s: Showing) -> gio::Menu {
    let menu = gio::Menu::new();
    let section = gio::Menu::new();
    if s.edited && s.in_library {
        section.append(Some(&t!("edit.save_copy")), Some("edit.save-copy"));
    }
    if s.removable {
        section.append(Some(&t!("edit.remove")), Some("edit.remove"));
    }
    if section.n_items() > 0 {
        menu.append_section(None, &section);
    }
    let other = gio::Menu::new();
    other.append(Some(&t!("menu.shortcuts")), Some("win.shortcuts"));
    menu.append_section(None, &other);
    menu
}

/// Where Cancel, Save a Copy and Done are: in the header, or in a line of their own.
struct Line {
    boxes: Vec<gtk::Box>,
    /// In the same order in both.
    buttons: [gtk::Button; 3],
}

struct WeakLine {
    boxes: Vec<glib::WeakRef<gtk::Box>>,
    buttons: [glib::WeakRef<gtk::Button>; 3],
}

impl Line {
    fn downgrade(&self) -> WeakLine {
        WeakLine {
            boxes: self.boxes.iter().map(|b| b.downgrade()).collect(),
            buttons: self.buttons.each_ref().map(|b| b.downgrade()),
        }
    }
}

impl WeakLine {
    fn set_visible(&self, visible: bool) {
        self.boxes.iter().filter_map(|b| b.upgrade()).for_each(|b| b.set_visible(visible));
    }

    /// What has the focus in the window.
    fn focus(&self) -> Option<gtk::Widget> {
        self.boxes.first()?.upgrade()?.root()?.focus()
    }

    /// The button that had the focus has it here too. Anything else keeps it, for which it must be
    /// given the focus again: the page is off the screen for a frame, and GTK would move the focus on.
    fn show_instead_of(&self, other: &WeakLine) {
        self.set_visible(true);
        if let Some(focus) = self.focus() {
            let is_it = |b: &glib::WeakRef<gtk::Button>| b.upgrade().is_some_and(|b| b == focus);
            let here = other.buttons.iter().position(is_it).and_then(|i| self.buttons[i].upgrade());
            here.map_or(focus, |b| b.upcast()).grab_focus();
        }
        other.set_visible(false);
    }
}

/// A button with a word on it; `note` is its tooltip.
fn word_button(label: &str, note: &str, action: &str) -> gtk::Button {
    gtk::Button::builder().label(label).tooltip_text(note).action_name(action).focus_on_click(false).build()
}

/// Buttons of which one is pressed: the choices of action `edit.{action}`. In little room they go on
/// in a new line.
fn choices(name: &str, action: &str, choices: &[(&str, String, String)]) -> adw::WrapBox {
    let group = adw::WrapBox::builder()
        .child_spacing(3)
        .line_spacing(3)
        .align(0.5)
        .accessible_role(gtk::AccessibleRole::Group)
        .build();
    group.upcast_ref::<gtk::Widget>().update_property(&[gtk::accessible::Property::Label(name)]);
    for (target, label, note) in choices {
        let button = gtk::ToggleButton::builder()
            .tooltip_text(note)
            .action_name(format!("edit.{action}"))
            .action_target(&target.to_variant())
            .focus_on_click(false)
            .build();
        // A colour or a letter says little to a screen reader; and a button's own label would be
        // heard instead of a name given to it.
        let (inside, spoken) = match tools::named(&COLOURS, target) {
            Some(colour) => (swatch(colour).upcast::<gtk::Widget>(), label),
            // Letters for a size, and numbers for a shape.
            None if note_says_more(target) => (gtk::Label::new(Some(label)).upcast(), note),
            None => (gtk::Label::new(Some(label)).upcast(), label),
        };
        button.set_child(Some(&inside));
        button.update_property(&[gtk::accessible::Property::Label(spoken)]);
        group.append(&button);
    }
    group
}

/// Whether a choice's label is only a sign, which its note says in words.
fn note_says_more(target: &str) -> bool {
    tools::named(&SIZES, target).is_some()
        || matches!(tools::named(&CROP_SHAPES, target), Some(CropShape::Sides(..)))
}

/// A dot of the colour, with a ring that stands out from it.
fn swatch(colour: Colour) -> gtk::Image {
    const SIDE: u32 = 32;
    let dot = RgbaImage::from_fn(SIDE, SIDE, |x, y| {
        let middle = f64::from(SIDE) / 2.0;
        let out = (f64::from(x) + 0.5 - middle).hypot(f64::from(y) + 0.5 - middle);
        let Colour([r, g, b]) = if out > middle - 3.0 { colour.outline() } else { colour };
        Rgba([r, g, b, ((middle - out).clamp(0.0, 1.0) * 255.0) as u8])
    });
    let dot = gtk::Image::builder().paintable(&ui::texture(dot)).pixel_size(16).build();
    dot.set_accessible_role(gtk::AccessibleRole::Presentation);
    dot
}

/// What of a handle at the picture's edge is outside it, and room to take hold of it there.
const HANDLES_REACH: f64 = 12.0;

/// The least room (pixels) the page asks for, as the library's.
const LEAST_WIDTH: i32 = 440;

/// The room (sp) it takes to have Cancel and Done, or the longer Save a Copy, beside the window's
/// own buttons.
const ROOM_FOR_DONE: f64 = 420.0;
const ROOM_FOR_SAVE: f64 = 500.0;

fn narrower_than(sp: f64) -> adw::BreakpointCondition {
    let length = adw::BreakpointConditionLengthType::MaxWidth;
    adw::BreakpointCondition::new_length(length, sp, adw::LengthUnit::Sp)
}

/// How high a bar along the bottom is, while its buttons fit in one line.
const BAR_HEIGHT: i32 = 46;

fn bar() -> gtk::Box {
    gtk::Box::builder().height_request(BAR_HEIGHT).css_classes(["toolbar"]).build()
}

pub(super) fn widgets() -> (adw::NavigationPage, gio::SimpleActionGroup, Widgets) {
    let title = adw::WindowTitle::new(&t!("edit.picture"), "");
    let header = adw::HeaderBar::builder().title_widget(&title).show_back_button(false).build();
    let cancel = word_button(&t!("common.cancel"), &t!("common.cancel"), "edit.leave");
    let start = gtk::Box::builder().build();
    start.append(&cancel);
    header.pack_start(&start);
    let done = word_button(&t!("edit.done"), &t!("edit.done"), "edit.done");
    let save = word_button(&t!("edit.save_copy"), &t!("edit.save_copy"), "edit.save-copy");
    let end = gtk::Box::builder().spacing(6).build();
    for b in [&save, &done] {
        b.add_css_class("suggested-action");
        end.append(b);
    }
    header.pack_end(&end);
    // In little room (or with large text) these are in a line of their own.
    let own_line = gtk::Box::builder().spacing(6).visible(false).css_classes(["toolbar"]).build();
    let copy_of = |b: &gtk::Button| {
        let same = word_button(&b.label().unwrap_or_default(), "", "");
        same.set_tooltip_text(b.tooltip_text().as_deref());
        same.set_action_name(b.action_name().as_deref());
        same
    };
    let own_cancel = copy_of(&cancel);
    own_line.append(&own_cancel);
    own_line.append(&gtk::Box::builder().hexpand(true).build());
    let [own_save, own_done] = [&save, &done].map(|b| {
        let same = copy_of(b);
        same.add_css_class("suggested-action");
        b.bind_property("visible", &same, "visible").sync_create().build();
        own_line.append(&same);
        same
    });
    let in_header = Line { boxes: vec![start, end], buttons: [cancel, save.clone(), done.clone()] };
    let own_save_too = own_save.clone();
    let in_own_line = Line { boxes: vec![own_line.clone()], buttons: [own_cancel, own_save, own_done] };
    let menu = ui::menu_button(&gio::Menu::new());
    header.pack_end(&menu);

    let canvas = Canvas::default();
    canvas.set_focusable(true);
    canvas.set_hexpand(true);
    canvas.set_vexpand(true);
    // The handles at the picture's own corners are whole, and can be taken hold of.
    canvas.set_free_edge(HANDLES_REACH);
    let spinner = ui::spinner();
    let stack = gtk::Stack::new();
    stack.add_named(&spinner, Some("loading"));
    let over = gtk::Overlay::builder().child(&canvas).build();
    stack.add_named(&over, Some("picture"));

    let undo = ui::icon_button("apertiph-undo-symbolic", &t!("edit.undo"), "edit.undo");
    let redo = ui::icon_button("apertiph-redo-symbolic", &t!("edit.redo"), "edit.redo");
    let delete = word_button(&t!("edit.delete"), &t!("edit.delete_note"), "edit.delete");
    let [select, text, hide, draw, arrow, shape, crop] = TOOLS.map(|(name, _)| name);
    let tools = choices(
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
    let [blur, solid] = COVERS.map(|(name, _)| name);
    let covers = choices(
        &t!("edit.cover"),
        "cover",
        &[(blur, t!("edit.blur"), t!("edit.blur_note")), (solid, t!("edit.solid"), t!("edit.solid_note"))],
    );
    let same = |name, label: String| (name, label.clone(), label);
    let [square, ellipse, line] = FORMS.map(|(name, _)| name);
    let forms = choices(
        &t!("edit.shape"),
        "form",
        &[same(square, t!("edit.box")), same(ellipse, t!("edit.ellipse")), same(line, t!("edit.line"))],
    );
    let crop_shape = |(name, shape): (&'static str, CropShape)| match shape {
        CropShape::Free => (name, t!("edit.crop_free"), t!("edit.crop_free_note")),
        CropShape::Original => (name, t!("edit.crop_original"), t!("edit.crop_original_note")),
        CropShape::Sides(w, h) => (name, name.to_string(), t!("edit.crop_sides", width = w, height = h)),
    };
    let crop_shapes = choices(&t!("edit.crop_shape"), "crop-shape", &CROP_SHAPES.map(crop_shape));
    // As wide whatever it says: a new layout of the bars would end the drag of a finger (GTK then
    // tells the drag where the mouse is).
    let crop_size =
        gtk::Inscription::builder().css_classes(["numeric", "dim-label"]).min_chars(11).nat_chars(13).build();
    let [amber, blue, white, black] = COLOURS.map(|(name, _)| name);
    let colours = choices(
        &t!("edit.colour"),
        "colour",
        &[
            same(amber, t!("edit.amber")),
            same(blue, t!("edit.blue")),
            same(white, t!("edit.white")),
            same(black, t!("edit.black")),
        ],
    );
    let [small, medium, large] = SIZES.map(|(name, _)| name);
    let sizes = choices(
        &t!("edit.size"),
        "size",
        &[
            (small, t!("edit.small_letter"), t!("edit.small")),
            (medium, t!("edit.medium_letter"), t!("edit.medium")),
            (large, t!("edit.large_letter"), t!("edit.large")),
        ],
    );
    let row = adw::WrapBox::builder()
        .child_spacing(12)
        .line_spacing(6)
        .align(0.5)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    [&covers, &forms, &crop_shapes, &colours, &sizes].iter().for_each(|b| row.append(*b));
    row.append(&crop_size);
    // Always as high, so the picture stays where it is when they change.
    let options = bar();
    options.append(&row);
    delete.set_valign(gtk::Align::Center);
    options.append(&delete);
    let tool_bar = bar();
    tool_bar.append(&undo);
    tool_bar.append(&redo);
    tools.set_hexpand(true);
    tools.set_valign(gtk::Align::Center);
    tool_bar.append(&tools);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&own_line);
    toolbar.add_bottom_bar(&options);
    toolbar.add_bottom_bar(&tool_bar);
    toolbar.set_content(Some(&stack));
    let sized =
        adw::BreakpointBin::builder().child(&toolbar).width_request(LEAST_WIDTH).height_request(200).build();
    let narrow = adw::Breakpoint::new(narrower_than(ROOM_FOR_DONE));
    // Not by the breakpoint's setters: they would leave the focus to GTK, which gives it to any button.
    let switch = |here: &Line, other: &Line| {
        let (here, other) = (here.downgrade(), other.downgrade());
        move |_: &adw::Breakpoint| here.show_instead_of(&other)
    };
    narrow.connect_apply(switch(&in_own_line, &in_header));
    narrow.connect_unapply(switch(&in_header, &in_own_line));
    sized.add_breakpoint(narrow.clone());
    // Left by Cancel, Done or Escape, which ask about unfinished edits; never by a swipe.
    let page = adw::NavigationPage::builder()
        .title(t!("edit.picture"))
        // As its actions: `keys::toast_keys` finds them by it.
        .tag("edit")
        .can_pop(false)
        .child(&sized)
        .build();
    let actions = gio::SimpleActionGroup::new();
    page.insert_action_group("edit", Some(&actions));
    page.add_controller(keys::page_keys("edit."));
    let shown_with = vec![("undo", undo.upcast()), ("redo", redo.upcast()), ("delete", delete.upcast())];
    let looks = [colours, sizes];
    let menu_for = Cell::new(None);
    let widgets = Widgets {
        title,
        stack,
        canvas,
        over,
        tools,
        covers,
        forms,
        crop_shapes,
        crop_size,
        looks,
        shown_with,
        done,
        saves: [save.clone(), own_save_too],
        save,
        narrow,
        menu,
        menu_for,
    };
    (page, actions, widgets)
}

impl Editor {
    pub(super) fn add_actions(self: &Rc<Self>) {
        type Handler = fn(&Rc<Editor>);
        let actions: &[(&str, Handler)] = &[
            ("undo", |e| e.step(History::undo)),
            ("redo", |e| e.step(History::redo)),
            ("put", |e| e.put()),
            ("next", |e| e.choose_next()),
            ("delete", |e| e.delete()),
            ("done", |e| e.done()),
            ("leave", |e| e.finish_first(|_| {})),
            ("save-copy", |e| e.save_copy()),
            ("remove", |e| e.remove_all()),
        ];
        for &(name, handler) in actions {
            let action = ui::action(name, self, move |e| {
                // A key held down goes on through the items, but does everything else once.
                if !e.dragging.get() && (name == "next" || !keys::is_repeating()) {
                    handler(e);
                }
            });
            for (_, widget) in self.widgets.shown_with.iter().filter(|(n, _)| *n == name) {
                action.bind_property("enabled", widget, "visible").sync_create().build();
            }
            self.actions.add_action(&action);
        }
        for (name, tool) in TOOLS {
            self.actions.add_action(&ui::action(name, self, move |e| {
                if !e.dragging.get() {
                    e.take_tool(tool);
                }
            }));
        }
        for (what, _) in Style::default().names() {
            let action =
                gio::SimpleAction::new_stateful(what, Some(glib::VariantTy::STRING), &"".to_variant());
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, to| {
                let (Some(e), Some(to)) = (weak.upgrade(), to.and_then(|t| t.str())) else { return };
                match tools::named(&TOOLS, to).filter(|_| what == "tool") {
                    Some(tool) => e.take_tool(tool),
                    None => e.set_style(what, to),
                }
            });
            self.actions.add_action(&action);
        }
    }
}
