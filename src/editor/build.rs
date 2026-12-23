//! The edit page's widgets, and its actions (`edit.…`).

use super::*;

pub(super) struct Widgets {
    pub title: adw::WindowTitle,
    pub stack: gtk::Stack,
    pub canvas: Canvas,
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

/// One of the two ways to hide.
fn cover_button(label: &str, note: &str, target: &str) -> gtk::ToggleButton {
    gtk::ToggleButton::builder()
        .label(label)
        .tooltip_text(note)
        .action_name("edit.cover")
        .action_target(&target.to_variant())
        .focus_on_click(false)
        .build()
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
    stack.add_named(&canvas, Some("picture"));

    let undo = ui::icon_button("snaps-undo-symbolic", &t!("edit.undo"), "edit.undo");
    let redo = ui::icon_button("snaps-redo-symbolic", &t!("edit.redo"), "edit.redo");
    let delete = word_button(&t!("edit.delete"), &t!("edit.delete_note"), "edit.delete");
    let ways =
        gtk::Box::builder().css_classes(["linked"]).accessible_role(gtk::AccessibleRole::Group).build();
    ways.update_property(&[gtk::accessible::Property::Label(&t!("edit.cover"))]);
    ways.append(&cover_button(&t!("edit.blur"), &t!("edit.blur_note"), "blur"));
    ways.append(&cover_button(&t!("edit.solid"), &t!("edit.solid_note"), "solid"));
    let tools = gtk::Box::builder().spacing(12).build();
    tools.append(&word_button(&t!("edit.hide"), &t!("edit.hide_note"), "edit.hide"));
    tools.append(&ways);
    let bar = gtk::ActionBar::new();
    bar.pack_start(&undo);
    bar.pack_start(&redo);
    bar.set_center_widget(Some(&tools));
    bar.pack_end(&delete);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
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
    let shown_with = vec![
        ("undo", undo.upcast()),
        ("redo", redo.upcast()),
        ("hide", tools.upcast()),
        ("delete", delete.upcast()),
    ];
    (page, actions, Widgets { title, stack, canvas, shown_with, done, save, menu, menu_for: Cell::new(None) })
}

impl Editor {
    pub(super) fn add_actions(self: &Rc<Self>) {
        type Handler = fn(&Rc<Editor>);
        let actions: &[(&str, Handler)] = &[
            ("undo", |e| e.step(History::undo)),
            ("redo", |e| e.step(History::redo)),
            ("hide", |e| e.hide_middle()),
            ("next", |e| e.choose_next()),
            ("delete", |e| e.delete()),
            ("done", |e| e.done()),
            ("leave", |e| e.finish_first(|_| {})),
            ("save-copy", |e| e.save_copy()),
            ("remove", |e| e.remove_all()),
        ];
        for (name, handler) in actions {
            let action = ui::action(name, self, *handler);
            for (_, widget) in self.widgets.shown_with.iter().filter(|(n, _)| n == name) {
                action.bind_property("enabled", widget, "visible").sync_create().build();
            }
            self.actions.add_action(&action);
        }
        let cover =
            gio::SimpleAction::new_stateful("cover", Some(glib::VariantTy::STRING), &"blur".to_variant());
        let weak = Rc::downgrade(self);
        cover.connect_activate(move |_, way| {
            if let Some(e) = weak.upgrade() {
                e.set_solid(way.and_then(|w| w.str()) == Some("solid"));
            }
        });
        self.actions.add_action(&cover);
    }
}
