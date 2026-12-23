//! The edit page's widgets, and its actions (`edit.…`).

use super::*;
use image::Rgba;
use tools::{COLOURS, COVERS, FORMS, SIZES, TOOLS};

pub(super) struct Widgets {
    pub title: adw::WindowTitle,
    pub stack: gtk::Stack,
    pub canvas: Canvas,
    /// Around the canvas: where the field to write in hangs.
    pub over: gtk::Overlay,
    tools: gtk::Box,
    covers: gtk::Box,
    forms: gtk::Box,
    /// Colours and sizes.
    looks: [gtk::Box; 2],
    /// Shown while their action can be done.
    shown_with: Vec<(&'static str, gtk::Widget)>,
    done: gtk::Button,
    save: gtk::Button,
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
    /// The choices there are for what this tool makes; None: nothing is open.
    pub fn show_choices(&self, tool: Option<Tool>) {
        self.tools.set_visible(tool.is_some());
        self.covers.set_visible(tool == Some(Tool::Hide));
        self.forms.set_visible(tool == Some(Tool::Shape));
        let looks = !matches!(tool, None | Some(Tool::Select | Tool::Hide));
        self.looks.iter().for_each(|l| l.set_visible(looks));
    }

    pub fn update(&self, s: Showing) {
        if self.menu_for.replace(Some(s)) == Some(s) {
            return;
        }
        self.done.set_visible(s.open && s.in_library);
        // The one way to finish a picture the library doesn't have.
        self.save.set_visible(s.open && !s.in_library && s.edited);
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

/// A button with a word on it; `note` is its tooltip.
fn word_button(label: &str, note: &str, action: &str) -> gtk::Button {
    gtk::Button::builder().label(label).tooltip_text(note).action_name(action).focus_on_click(false).build()
}

/// Buttons of which one is pressed: the choices of action `edit.{action}`.
fn choices(name: &str, action: &str, choices: &[(&str, String, String)]) -> gtk::Box {
    let group =
        gtk::Box::builder().css_classes(["linked"]).accessible_role(gtk::AccessibleRole::Group).build();
    group.update_property(&[gtk::accessible::Property::Label(name)]);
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
            None if tools::named(&SIZES, target).is_some() => (gtk::Label::new(Some(label)).upcast(), note),
            None => (gtk::Label::new(Some(label)).upcast(), label),
        };
        button.set_child(Some(&inside));
        button.update_property(&[gtk::accessible::Property::Label(spoken)]);
        group.append(&button);
    }
    group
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

pub(super) fn widgets() -> (adw::NavigationPage, gio::SimpleActionGroup, Widgets) {
    let title = adw::WindowTitle::new(&t!("edit.picture"), "");
    let header = adw::HeaderBar::builder().title_widget(&title).show_back_button(false).build();
    let cancel = word_button(&t!("common.cancel"), &t!("common.cancel"), "edit.leave");
    header.pack_start(&cancel);
    let done = word_button(&t!("edit.done"), &t!("edit.done"), "edit.done");
    let save = word_button(&t!("edit.save_copy"), &t!("edit.save_copy"), "edit.save-copy");
    for b in [&done, &save] {
        b.add_css_class("suggested-action");
        header.pack_end(b);
    }
    let menu = ui::menu_button(&gio::Menu::new());
    header.pack_end(&menu);

    let canvas = Canvas::default();
    canvas.set_focusable(true);
    canvas.set_hexpand(true);
    canvas.set_vexpand(true);
    let spinner = ui::spinner();
    let stack = gtk::Stack::new();
    stack.add_named(&spinner, Some("loading"));
    let over = gtk::Overlay::builder().child(&canvas).build();
    stack.add_named(&over, Some("picture"));

    let undo = ui::icon_button("snaps-undo-symbolic", &t!("edit.undo"), "edit.undo");
    let redo = ui::icon_button("snaps-redo-symbolic", &t!("edit.redo"), "edit.redo");
    let delete = word_button(&t!("edit.delete"), &t!("edit.delete_note"), "edit.delete");
    let [select, text, hide, draw, arrow, shape] = TOOLS.map(|(name, _)| name);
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
    // Always as high, so the picture stays where it is when they change.
    let options = gtk::ActionBar::builder().height_request(47).build();
    let row = gtk::Box::builder().spacing(12).build();
    [&covers, &forms, &colours, &sizes].iter().for_each(|b| row.append(*b));
    options.set_center_widget(Some(&row));
    options.pack_end(&delete);
    let bar = gtk::ActionBar::new();
    bar.pack_start(&undo);
    bar.pack_start(&redo);
    bar.set_center_widget(Some(&tools));

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.add_bottom_bar(&options);
    toolbar.add_bottom_bar(&bar);
    toolbar.set_content(Some(&stack));
    // Left by Cancel, Done or Escape, which ask about unfinished edits; never by a swipe.
    let page = adw::NavigationPage::builder()
        .title(t!("edit.picture"))
        .tag("editor")
        .can_pop(false)
        .child(&toolbar)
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
        looks,
        shown_with,
        done,
        save,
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
        for (name, handler) in actions {
            let handler = *handler;
            let action = ui::action(name, self, move |e| {
                if !e.dragging.get() {
                    handler(e);
                }
            });
            for (_, widget) in self.widgets.shown_with.iter().filter(|(n, _)| n == name) {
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
