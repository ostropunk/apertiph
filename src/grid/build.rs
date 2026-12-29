//! The library page's widgets: the sidebar (folders, albums, tags…), the grid, the welcome page.
//! Only building; what they do is wired in the library view.

use super::*;

/// The widgets the library view keeps.
pub(super) struct Widgets {
    pub page: adw::NavigationPage,
    pub places: gio::ListStore,
    pub sidebar_sel: gtk::SingleSelection,
    pub sidebar_list: gtk::ListView,
    pub pictures: gio::ListStore,
    pub grid_sel: gtk::MultiSelection,
    pub grid: gtk::GridView,
    pub grid_factory: gtk::SignalListItemFactory,
    pub stack: gtk::Stack,
    pub content_page: adw::NavigationPage,
    pub title: adw::WindowTitle,
    pub busy: adw::Spinner,
    pub remove_button: gtk::Button,
    pub empty_folder: adw::StatusPage,
    pub new_album: gtk::Button,
    pub welcome_button: gtk::Button,
    pub pictures_dir: Option<PathBuf>,
    pub tabs: adw::ViewStack,
    pub switcher: adw::ViewSwitcher,
    pub tab_bar: adw::ViewSwitcherBar,
    pub side_page: adw::NavigationPage,
    pub split: adw::NavigationSplitView,
    pub menu_button: gtk::MenuButton,
    pub rotate: gtk::Revealer,
    pub many: gtk::Revealer,
    pub narrow: gtk::MenuButton,
}

/// The library page's own look: sub-folders' tiles drawn as folders in the accent colour. At
/// the application's priority, so the user's stylesheet (`style.css`) still wins.
const CSS: &str = "
.apertiph-folder-tab { background: color-mix(in srgb, var(--accent-bg-color) 75%, transparent);
  border-radius: 6px 6px 0 0; }
.apertiph-folder-body { background: color-mix(in srgb, var(--accent-bg-color) 50%, var(--card-bg-color));
  border-radius: 0 8px 8px 8px; padding: 8px; box-shadow: 0 1px 2px var(--shade-color); }
/* A message comes up above the tabs, when these are along the bottom, and the edit page's two bars. */
.apertiph-above-tabs > toast { margin-bottom: calc(46px + 1em); }
.apertiph-above-edit-bars > toast { margin-bottom: calc(92px + 1em); }
.apertiph-folder-picture { border-radius: 4px; background: color-mix(in srgb, currentColor 8%, transparent); }
";

/// The room (sp) the grid's side of the window needs for the tabs in its header bar, beside the
/// buttons that come with a choice: the names beside the icons, or under them.
const NAMES_BESIDE_ICONS: f64 = 980.0;
const TABS_AT_TOP: f64 = 890.0;
/// The same for the header bar's Rename… and Export…, which are in its menu too.
const RENAME_IN_HEADER: f64 = 620.0;
/// The room (sp) the sidebar and the grid need side by side; in less, one shows at a time.
const SIDE_BY_SIDE: f64 = 720.0;
/// The least room (pixels) the page asks for: a column of pictures, and the header bar's buttons.
const LEAST_WIDTH: i32 = 440;

fn load_css() {
    let Some(display) = gtk::gdk::Display::default() else { return };
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

pub(super) fn widgets() -> Widgets {
    load_css();
    // Sidebar: a tree of folders under "All Pictures".
    let places = gio::ListStore::new::<glib::BoxedAnyObject>();
    let tree = gtk::TreeListModel::new(places.clone(), false, false, |obj| {
        let item = obj.downcast_ref::<glib::BoxedAnyObject>()?;
        let children = item.borrow::<Place>().children();
        if children.is_empty() {
            return None;
        }
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        for c in children {
            store.append(&glib::BoxedAnyObject::new(c));
        }
        Some(store.upcast())
    });
    let sidebar_sel = gtk::SingleSelection::builder().model(&tree).autoselect(false).build();
    let factory = sidebar_row_factory();
    let sidebar_list = gtk::ListView::builder()
        .model(&sidebar_sel)
        .factory(&factory)
        // Tab leaves the list (arrows move in it), else it walks every row first.
        .tab_behavior(gtk::ListTabBehavior::Item)
        .css_classes(["navigation-sidebar"])
        .build();
    sidebar_list.update_property(&[gtk::accessible::Property::Label(&t!("tab.library"))]);

    let add_menu = gio::Menu::new();
    add_menu.append(Some(&t!("menu.add_folder")), Some("library.add-folder"));
    add_menu.append(Some(&t!("menu.new_album")), Some("library.new-album"));
    let add_button = gtk::MenuButton::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(t!("library.add_button"))
        .menu_model(&add_menu)
        .build();
    add_button.update_property(&[gtk::accessible::Property::Label(&t!("library.add_button_spoken"))]);
    let remove_button = gtk::Button::builder()
        .icon_name("list-remove-symbolic")
        .tooltip_text(t!("library.remove_button"))
        .action_name("library.remove-folder")
        .build();
    remove_button.update_property(&[gtk::accessible::Property::Label(&t!("library.remove_button_spoken"))]);
    let busy = adw::Spinner::builder().visible(false).tooltip_text(t!("library.busy")).build();
    busy.upcast_ref::<gtk::Widget>()
        .update_property(&[gtk::accessible::Property::Label(&t!("library.busy"))]);
    let side_header = adw::HeaderBar::builder().show_end_title_buttons(false).build();
    side_header.pack_start(&add_button);
    side_header.pack_start(&remove_button);
    // For when the sidebar shows alone (see below).
    let side_menu = ui::menu_button(&content_menu(&MenuState::default()));
    side_menu.set_visible(false);
    side_header.pack_end(&side_menu);
    side_header.pack_end(&busy);
    let side_toolbar = adw::ToolbarView::new();
    side_toolbar.add_top_bar(&side_header);

    // The tabs. Their pages stay empty: a tab only chooses what the sidebar lists.
    let tabs = adw::ViewStack::new();
    for t in Tab::ALL {
        tabs.add_titled_with_icon(&adw::Bin::new(), Some(t.key()), &t.title(), t.icon());
    }

    side_toolbar
        .set_content(Some(&gtk::ScrolledWindow::builder().child(&sidebar_list).vexpand(true).build()));
    let side_page = adw::NavigationPage::builder().title(t!("tab.folders")).child(&side_toolbar).build();

    // Content: the grid.
    let pictures = gio::ListStore::new::<glib::BoxedAnyObject>();
    let grid_sel = gtk::MultiSelection::new(Some(pictures.clone()));
    let grid_factory = gtk::SignalListItemFactory::new();
    let grid = gtk::GridView::builder()
        .model(&grid_sel)
        .factory(&grid_factory)
        .max_columns(30)
        .min_columns(1)
        .enable_rubberband(true)
        // Tab leaves the grid for the header bar and the sidebar (arrows move in it), else it
        // walks every picture first.
        .tab_behavior(gtk::ListTabBehavior::Item)
        .css_classes(["apertiph-grid"])
        .build();
    grid.update_property(&[gtk::accessible::Property::Label(&t!("library.pictures"))]);
    let grid_scroller = gtk::ScrolledWindow::builder().child(&grid).vexpand(true).hexpand(true).build();

    let pictures_dir = glib::user_special_dir(glib::UserDirectory::Pictures);
    let (welcome, welcome_button) = welcome_page(pictures_dir.as_deref());
    let empty_folder = adw::StatusPage::builder()
        .icon_name("apertiph-picture-symbolic")
        .title(t!("empty.here"))
        .description(t!("empty.folder_note"))
        .build();
    // On the Albums tab without albums.
    let new_album = gtk::Button::builder()
        .label(t!("menu.new_album"))
        .action_name("library.new-album")
        .halign(gtk::Align::Center)
        .css_classes(["pill"])
        .visible(false)
        .build();
    empty_folder.set_child(Some(&new_album));

    let stack = gtk::Stack::new();
    stack.add_named(&welcome, Some("welcome"));
    stack.add_named(&grid_scroller, Some("grid"));
    stack.add_named(&empty_folder, Some("empty"));

    let title = adw::WindowTitle::new(&t!("place.all"), "");
    // The tabs in the middle of the header bar; what is shown, with its count, above the sidebar.
    let switcher = adw::ViewSwitcher::builder().stack(&tabs).policy(adw::ViewSwitcherPolicy::Wide).build();
    tab_hints(switcher.upcast_ref());
    // Without room for them there, along the bottom.
    let tab_bar = adw::ViewSwitcherBar::builder().stack(&tabs).build();
    tab_hints(tab_bar.upcast_ref());
    let side_tabs = adw::ViewSwitcherBar::builder().stack(&tabs).build();
    tab_hints(side_tabs.upcast_ref());
    side_toolbar.add_bottom_bar(&side_tabs);
    side_header.set_title_widget(Some(&title));
    // Without the sidebar beside it, the grid's own header bar names what is shown.
    let content_title = adw::WindowTitle::builder().visible(false).build();
    for text in ["title", "subtitle"] {
        title.bind_property(text, &content_title, text).sync_create().build();
    }
    let middle = gtk::Box::builder().build();
    middle.append(&switcher);
    middle.append(&content_title);
    let content_header = adw::HeaderBar::builder().title_widget(&middle).build();
    let menu_button = ui::menu_button(&content_menu(&MenuState::default()));
    content_header.pack_end(&menu_button);
    // Rotating the chosen pictures: fades in once a picture is chosen.
    let turns = gtk::Box::builder().css_classes(["linked"]).build();
    for (icon, label, action) in [
        ("apertiph-turn-left-symbolic", t!("rotate.left_button"), "pic.turn-left"),
        ("apertiph-turn-right-symbolic", t!("rotate.right_button"), "pic.turn-right"),
    ] {
        turns.append(&ui::icon_button(icon, &label, action));
    }
    let rotate = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(200)
        .child(&turns)
        .build();
    content_header.pack_start(&rotate);
    // Renaming and exporting several chosen pictures: fades in with more than one.
    let many_box = gtk::Box::builder().css_classes(["linked"]).build();
    for (label, action) in [(tn!("menu.rename", 2), "pic.rename"), (t!("menu.export_pictures"), "pic.export")]
    {
        many_box
            .append(&gtk::Button::builder().label(&label).action_name(action).focus_on_click(false).build());
    }
    let many = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(200)
        .child(&many_box)
        .build();
    content_header.pack_start(&many);
    let content_toolbar = adw::ToolbarView::new();
    content_toolbar.add_top_bar(&content_header);
    // In an album with others in it: which of its pictures to show (see `narrowing.rs`).
    let narrow = gtk::MenuButton::builder()
        .halign(gtk::Align::Center)
        .margin_top(3)
        .margin_bottom(6)
        .css_classes(["flat"])
        .always_show_arrow(true)
        .can_shrink(true)
        .visible(false)
        .build();
    content_toolbar.add_top_bar(&narrow);
    content_toolbar.set_content(Some(&stack));
    content_toolbar.add_bottom_bar(&tab_bar);
    // The tabs' names are never cut short: in less room (or with larger text: sp) the names go
    // under the icons, then the tabs to the bottom.
    let sized = adw::BreakpointBin::builder()
        .child(&content_toolbar)
        .width_request(LEAST_WIDTH)
        .height_request(200)
        .build();
    let narrower_than = |sp: f64| {
        let length = adw::BreakpointConditionLengthType::MaxWidth;
        adw::Breakpoint::new(adw::BreakpointCondition::new_length(length, sp, adw::LengthUnit::Sp))
    };
    let names_under = narrower_than(NAMES_BESIDE_ICONS);
    names_under.add_setter(&switcher, "policy", Some(&adw::ViewSwitcherPolicy::Narrow.to_value()));
    let at_bottom = narrower_than(TABS_AT_TOP);
    let few_buttons = narrower_than(RENAME_IN_HEADER);
    for narrow in [&at_bottom, &few_buttons] {
        narrow.add_setter(&switcher, "visible", Some(&false.to_value()));
        narrow.add_setter(&tab_bar, "reveal", Some(&true.to_value()));
    }
    few_buttons.add_setter(&many, "visible", Some(&false.to_value()));
    for breakpoint in [names_under, at_bottom, few_buttons] {
        sized.add_breakpoint(breakpoint); // (the last that applies wins)
    }
    let content_page = adw::NavigationPage::builder().title(t!("place.all")).child(&sized).build();

    let split = adw::NavigationSplitView::builder()
        .sidebar(&side_page)
        .content(&content_page)
        .min_sidebar_width(220.0)
        .max_sidebar_width(320.0)
        .show_content(true)
        .build();
    // In still less room the sidebar and the grid take turns, the grid with a Back button: each has
    // the window's buttons, the menu and the tabs then.
    let sides =
        adw::BreakpointBin::builder().child(&split).width_request(LEAST_WIDTH).height_request(200).build();
    let one_at_a_time = narrower_than(SIDE_BY_SIDE);
    one_at_a_time.add_setter(&split, "collapsed", Some(&true.to_value()));
    one_at_a_time.add_setter(&side_header, "show-end-title-buttons", Some(&true.to_value()));
    for shown in [content_title.upcast_ref::<gtk::Widget>(), side_menu.upcast_ref()] {
        one_at_a_time.add_setter(shown, "visible", Some(&true.to_value()));
    }
    one_at_a_time.add_setter(&side_tabs, "reveal", Some(&true.to_value()));
    sides.add_breakpoint(one_at_a_time);
    let page =
        adw::NavigationPage::builder().title(t!("library.pictures")).tag("library").child(&sides).build();

    Widgets {
        page,
        places,
        sidebar_sel,
        sidebar_list,
        pictures,
        grid_sel,
        grid,
        grid_factory,
        stack,
        content_page,
        title,
        busy,
        remove_button,
        empty_folder,
        new_album,
        welcome_button,
        pictures_dir,
        tabs,
        switcher,
        tab_bar,
        side_page,
        split,
        menu_button,
        rotate,
        many,
        narrow,
    }
}

/// What can be done with a folder's pictures: an album from them (`own`: it holds some),
/// renaming, exporting; and an album with its sub-folders' pictures too (`below`: they hold some).
pub(super) fn folder_menu(folder: &Path, own: bool, below: bool) -> gio::Menu {
    let menu = gio::Menu::new();
    let target = folder.to_string_lossy().to_variant();
    for (label, action, shown) in [
        (t!("menu.folder_to_album"), "library.folder-to-album", own),
        (t!("menu.folder_tree_to_album"), "library.folder-tree-to-album", below),
        (t!("menu.folder_rename"), "library.folder-rename", own),
        (t!("menu.folder_export"), "library.folder-export", own),
    ] {
        if !shown {
            continue;
        }
        let item = gio::MenuItem::new(Some(&label), None);
        item.set_action_and_target_value(Some(action), Some(&target));
        menu.append_item(&item);
    }
    menu
}

/// What can be done with an album itself.
pub(super) fn album_menu(id: i64) -> gio::Menu {
    let menu = gio::Menu::new();
    for (label, action) in [
        (t!("menu.new_sub_album"), "library.new-sub-album"),
        (t!("menu.move_album"), "library.move-album"),
        (t!("menu.rename_album"), "library.rename-album"),
        (t!("menu.delete_album"), "library.delete-album"),
    ] {
        let item = gio::MenuItem::new(Some(&label), None);
        item.set_action_and_target_value(Some(action), Some(&id.to_variant()));
        menu.append_item(&item);
    }
    menu
}

/// Each tab button says its key (Alt+1…4) in its tooltip and to a screen reader.
fn tab_hints(switcher: &gtk::Widget) {
    let mut buttons = vec![];
    let mut stack = vec![switcher.clone()];
    while let Some(w) = stack.pop() {
        if w.is::<gtk::ToggleButton>() {
            buttons.push(w);
            continue;
        }
        let mut c = w.last_child();
        while let Some(child) = c {
            c = child.prev_sibling();
            stack.push(child);
        }
    }
    for (i, (b, tab)) in buttons.iter().zip(Tab::ALL).enumerate() {
        b.set_tooltip_text(Some(&t!("tab.tooltip", name = tab.title(), key = format!("Alt+{}", i + 1))));
        b.update_property(&[gtk::accessible::Property::KeyShortcuts(&format!("Alt+{}", i + 1))]);
    }
}

/// A sidebar row: an expander, the name, and how many pictures (read out together).
fn sidebar_row_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let label =
            gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let count = gtk::Label::builder().css_classes(["dim-label", "numeric"]).build();
        let b = gtk::Box::builder().spacing(6).build();
        b.append(&label);
        b.append(&count);
        let expander = gtk::TreeExpander::builder().child(&b).build();
        item.set_child(Some(&expander));
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let Some(row) = item.item().and_downcast::<gtk::TreeListRow>() else { return };
        let Some(place) = place_of(row.upcast_ref()) else { return };
        let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
        expander.set_list_row(Some(&row));
        let label = expander.child().and_then(|b| b.first_child()).and_downcast::<gtk::Label>();
        let Some(label) = label else { return };
        let Some(count) = label.next_sibling().and_downcast::<gtk::Label>() else { return };
        label.set_label(&place.label());
        count.set_label(&place.count().filter(|&n| n > 0).map(|n| n.to_string()).unwrap_or_default());
        let group = matches!(place, Place::Group { .. });
        item.set_selectable(!group);
        if group {
            label.add_css_class("heading");
        } else {
            label.remove_css_class("heading");
        }
        item.set_accessible_label(&place.spoken());
    });
    factory
}

/// The page shown while the library has no folders: add the Pictures folder, or choose one.
/// Also gives the button that takes the focus.
fn welcome_page(pictures_dir: Option<&Path>) -> (adw::StatusPage, gtk::Button) {
    let welcome = adw::StatusPage::builder()
        .icon_name("apertiph-picture-symbolic")
        .title(t!("welcome.title"))
        .description(t!("welcome.text"))
        .build();
    let choose = gtk::Button::builder()
        .label(t!("welcome.choose"))
        .action_name("library.add-folder")
        .css_classes(["pill"])
        .build();
    let mut welcome_button = choose.clone();
    let welcome_buttons = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .halign(gtk::Align::Center)
        .build();
    if let Some(dir) = pictures_dir {
        let name = apertiph_core::fsx::name_of(dir);
        let b = gtk::Button::builder()
            .label(t!("welcome.add", name = name))
            .action_name("library.add-pictures-dir")
            .css_classes(["pill", "suggested-action"])
            .build();
        welcome_buttons.append(&b);
        welcome_button = b;
    }
    welcome_buttons.append(&choose);
    welcome.set_child(Some(&welcome_buttons));
    (welcome, welcome_button)
}

/// The grid's ☰ menu, holding only what can be done now: the picture menu with pictures chosen,
/// the album's in an album, an album from a folder, sorting, the slideshow and Select All with
/// pictures shown; and the rest.
pub(super) fn content_menu(state: &MenuState) -> gio::Menu {
    let menu =
        if state.chosen { organise::picture_menu(state.picture, &state.albums) } else { gio::Menu::new() };
    if let Some(f) = &state.folder {
        menu.append_section(None, &folder_menu(&f.path, state.pictures, f.below));
    }
    if let Some(id) = state.album {
        menu.append_section(None, &album_menu(id));
    }
    if state.pictures {
        menu.append_section(None, &sort_menu());
        menu.append_section(None, &crate::viewer::slideshow_menu());
    }
    menu.append_section(None, &organise::open_menu());
    let transfer = gio::Menu::new();
    let pictures_io = gio::Menu::new();
    pictures_io.append(Some(&t!("menu.import_pictures")), Some("library.import-pictures"));
    pictures_io.append(Some(&t!("menu.import_move")), Some("library.import-move"));
    pictures_io.append(Some(&t!("menu.places_online")), Some("library.places-online"));
    menu.append_section(None, &pictures_io);
    transfer.append(Some(&t!("menu.export")), Some("library.export"));
    transfer.append(Some(&t!("menu.import")), Some("library.import"));
    transfer.append(Some(&t!("menu.sidecars")), Some("library.sidecars"));
    menu.append_section(None, &transfer);
    let other = gio::Menu::new();
    if state.pictures {
        other.append(Some(&t!("menu.select_all")), Some("library.select-all"));
    }
    other.append(Some(&t!("menu.shortcuts")), Some("win.shortcuts"));
    menu.append_section(None, &other);
    menu
}

fn sort_menu() -> gio::Menu {
    let sort = gio::Menu::new();
    for by in library::SortBy::ALL {
        let item = gio::MenuItem::new(Some(&by.label()), None);
        item.set_action_and_target_value(Some("library.sort"), Some(&by.key().to_variant()));
        sort.append_item(&item);
    }
    let turned = gio::Menu::new();
    turned.append(Some(&t!("menu.reverse")), Some("library.sort-reverse"));
    sort.append_section(None, &turned);
    let sort_section = gio::Menu::new();
    sort_section.append_submenu(Some(&t!("menu.sort_by")), &sort);
    sort_section
}
