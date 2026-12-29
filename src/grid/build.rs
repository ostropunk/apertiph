//! Builds the library page's widgets: the sidebar (folders, albums, tags…), the grid, the welcome page; and
//! its menus. What the widgets do is connected in the other files.

use super::*;

/// The widgets that `LibraryPage` keeps, and what else it needs from the building.
pub(super) struct LibraryWidgets {
    pub page: adw::NavigationPage,
    pub sidebar_entries: gio::ListStore,
    pub sidebar_selection: gtk::SingleSelection,
    pub sidebar_list: gtk::ListView,
    pub grid_items: gio::ListStore,
    pub grid_selection: gtk::MultiSelection,
    pub grid: gtk::GridView,
    pub grid_factory: gtk::SignalListItemFactory,
    pub content_stack: gtk::Stack,
    pub content_page: adw::NavigationPage,
    pub view_title: adw::WindowTitle,
    pub busy_spinner: adw::Spinner,
    pub remove_folder_button: gtk::Button,
    pub empty_page: adw::StatusPage,
    pub new_album_button: gtk::Button,
    pub welcome_button: gtk::Button,
    pub pictures_folder: Option<PathBuf>,
    pub tab_stack: adw::ViewStack,
    pub tab_switcher: adw::ViewSwitcher,
    pub bottom_tab_bar: adw::ViewSwitcherBar,
    pub sidebar_page: adw::NavigationPage,
    pub split_view: adw::NavigationSplitView,
    pub menu_button: gtk::MenuButton,
    pub turn_buttons: gtk::Revealer,
    pub rename_export_buttons: gtk::Revealer,
    pub sub_album_button: gtk::MenuButton,
}

/// The library page's own look: sub-folders' tiles drawn as folders in the accent colour. At
/// the application's priority, so the user's stylesheet (`style.css`) still wins.
const CSS: &str = "
.apertiph-folder-tab { background: color-mix(in srgb, var(--accent-bg-color) 75%, transparent);
  border-radius: 6px 6px 0 0; }
.apertiph-folder-body { background: color-mix(in srgb, var(--accent-bg-color) 50%, var(--card-bg-color));
  border-radius: 0 8px 8px 8px; padding: 8px; box-shadow: 0 1px 2px var(--shade-color); }
/* Toasts come up above the tabs, when these are along the bottom, and above the edit page's two bars. */
.apertiph-above-tabs > toast { margin-bottom: calc(46px + 1em); }
.apertiph-above-edit-bars > toast { margin-bottom: calc(92px + 1em); }
.apertiph-folder-picture { border-radius: 4px; background: color-mix(in srgb, currentColor 8%, transparent); }
";

/// How wide (in sp) the grid's side of the window must be to have the tabs in its header bar, beside the
/// buttons that show when pictures are chosen: with the tabs' names beside the icons, and with them under the
/// icons.
const MIN_SP_FOR_NAMES_BESIDE_ICONS: f64 = 980.0;
const MIN_SP_FOR_TABS_AT_TOP: f64 = 890.0;
/// How wide (in sp) it must be to have Rename… and Export… in the header bar. (They are in the ☰ menu too.)
const MIN_SP_FOR_RENAME_IN_HEADER: f64 = 620.0;
/// How wide (in sp) the page must be to show the sidebar and the grid side by side. In less, one shows at a
/// time.
const MIN_SP_FOR_SIDE_BY_SIDE: f64 = 720.0;
/// The least width (in pixels) the page asks for: enough for one column of pictures and the header bar's
/// buttons.
const MIN_PAGE_WIDTH_PX: i32 = 440;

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

pub(super) fn build_widgets() -> LibraryWidgets {
    load_css();
    // The sidebar: a tree of entries. (`sidebar_entries` in `sidebar.rs` gives those of each tab.)
    let sidebar_entries = gio::ListStore::new::<glib::BoxedAnyObject>();
    let sidebar_tree = gtk::TreeListModel::new(sidebar_entries.clone(), false, false, |object| {
        let item = object.downcast_ref::<glib::BoxedAnyObject>()?;
        let children = item.borrow::<SidebarEntry>().children();
        if children.is_empty() {
            return None;
        }
        let child_items = gio::ListStore::new::<glib::BoxedAnyObject>();
        for child in children {
            child_items.append(&glib::BoxedAnyObject::new(child));
        }
        Some(child_items.upcast())
    });
    let sidebar_selection = gtk::SingleSelection::builder().model(&sidebar_tree).autoselect(false).build();
    let sidebar_factory = sidebar_row_factory();
    let sidebar_list = gtk::ListView::builder()
        .model(&sidebar_selection)
        .factory(&sidebar_factory)
        // The Tab key leaves the list (arrows move in it). Without this it would go through every row first.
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
    let remove_folder_button = gtk::Button::builder()
        .icon_name("list-remove-symbolic")
        .tooltip_text(t!("library.remove_button"))
        .action_name("library.remove-folder")
        .build();
    remove_folder_button
        .update_property(&[gtk::accessible::Property::Label(&t!("library.remove_button_spoken"))]);
    let busy_spinner = adw::Spinner::builder().visible(false).tooltip_text(t!("library.busy")).build();
    busy_spinner
        .upcast_ref::<gtk::Widget>()
        .update_property(&[gtk::accessible::Property::Label(&t!("library.busy"))]);
    let sidebar_header = adw::HeaderBar::builder().show_end_title_buttons(false).build();
    sidebar_header.pack_start(&add_button);
    sidebar_header.pack_start(&remove_folder_button);
    // A ☰ button for when the sidebar shows alone (see `one_side_breakpoint` below).
    let sidebar_menu_button = ui::menu_button(&library_menu(&MenuState::default()));
    sidebar_menu_button.set_visible(false);
    sidebar_header.pack_end(&sidebar_menu_button);
    sidebar_header.pack_end(&busy_spinner);
    let sidebar_toolbar = adw::ToolbarView::new();
    sidebar_toolbar.add_top_bar(&sidebar_header);

    // The tabs. Their pages stay empty: a tab only chooses what the sidebar lists.
    let tab_stack = adw::ViewStack::new();
    for tab in LibraryTab::ALL {
        tab_stack.add_titled_with_icon(&adw::Bin::new(), Some(tab.id()), &tab.title(), tab.icon_name());
    }

    sidebar_toolbar
        .set_content(Some(&gtk::ScrolledWindow::builder().child(&sidebar_list).vexpand(true).build()));
    let sidebar_page =
        adw::NavigationPage::builder().title(t!("tab.folders")).child(&sidebar_toolbar).build();

    // Content: the grid.
    let grid_items = gio::ListStore::new::<glib::BoxedAnyObject>();
    let grid_selection = gtk::MultiSelection::new(Some(grid_items.clone()));
    let grid_factory = gtk::SignalListItemFactory::new();
    let grid = gtk::GridView::builder()
        .model(&grid_selection)
        .factory(&grid_factory)
        .max_columns(30)
        .min_columns(1)
        .enable_rubberband(true)
        // The Tab key leaves the grid (arrows move in it). Without this it would go through every picture
        // first.
        .tab_behavior(gtk::ListTabBehavior::Item)
        .css_classes(["apertiph-grid"])
        .build();
    grid.update_property(&[gtk::accessible::Property::Label(&t!("library.pictures"))]);
    let grid_scroller = gtk::ScrolledWindow::builder().child(&grid).vexpand(true).hexpand(true).build();

    let pictures_folder = glib::user_special_dir(glib::UserDirectory::Pictures);
    let (welcome_status_page, welcome_button) = welcome_page(pictures_folder.as_deref());
    let empty_page = adw::StatusPage::builder()
        .icon_name("apertiph-picture-symbolic")
        .title(t!("empty.here"))
        .description(t!("empty.folder_note"))
        .build();
    // Shows on the empty page while the Albums tab has no albums.
    let new_album_button = gtk::Button::builder()
        .label(t!("menu.new_album"))
        .action_name("library.new-album")
        .halign(gtk::Align::Center)
        .css_classes(["pill"])
        .visible(false)
        .build();
    empty_page.set_child(Some(&new_album_button));

    let content_stack = gtk::Stack::new();
    content_stack.add_named(&welcome_status_page, Some("welcome"));
    content_stack.add_named(&grid_scroller, Some("grid"));
    content_stack.add_named(&empty_page, Some("empty"));

    let view_title = adw::WindowTitle::new(&t!("place.all"), "");
    // The tabs are in the middle of the grid's header bar. The name of what is shown, with its count, is above
    // the sidebar.
    let tab_switcher =
        adw::ViewSwitcher::builder().stack(&tab_stack).policy(adw::ViewSwitcherPolicy::Wide).build();
    set_tab_hints(tab_switcher.upcast_ref());
    // If there is no room for the tabs there, they are along the bottom.
    let bottom_tab_bar = adw::ViewSwitcherBar::builder().stack(&tab_stack).build();
    set_tab_hints(bottom_tab_bar.upcast_ref());
    let sidebar_tab_bar = adw::ViewSwitcherBar::builder().stack(&tab_stack).build();
    set_tab_hints(sidebar_tab_bar.upcast_ref());
    sidebar_toolbar.add_bottom_bar(&sidebar_tab_bar);
    sidebar_header.set_title_widget(Some(&view_title));
    // When the grid shows alone, its own header bar names what is shown.
    let content_title = adw::WindowTitle::builder().visible(false).build();
    for property in ["title", "subtitle"] {
        view_title.bind_property(property, &content_title, property).sync_create().build();
    }
    let header_middle = gtk::Box::builder().build();
    header_middle.append(&tab_switcher);
    header_middle.append(&content_title);
    let content_header = adw::HeaderBar::builder().title_widget(&header_middle).build();
    let menu_button = ui::menu_button(&library_menu(&MenuState::default()));
    content_header.pack_end(&menu_button);
    // Rotating the chosen pictures: fades in once a picture is chosen.
    let turn_button_box = gtk::Box::builder().css_classes(["linked"]).build();
    for (icon, label, action) in [
        ("apertiph-turn-left-symbolic", t!("rotate.left_button"), "pic.turn-left"),
        ("apertiph-turn-right-symbolic", t!("rotate.right_button"), "pic.turn-right"),
    ] {
        turn_button_box.append(&ui::icon_button(icon, &label, action));
    }
    let turn_buttons = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(200)
        .child(&turn_button_box)
        .build();
    content_header.pack_start(&turn_buttons);
    // Renaming and exporting several chosen pictures: fades in with more than one.
    let rename_export_box = gtk::Box::builder().css_classes(["linked"]).build();
    for (label, action) in [(tn!("menu.rename", 2), "pic.rename"), (t!("menu.export_pictures"), "pic.export")]
    {
        rename_export_box
            .append(&gtk::Button::builder().label(&label).action_name(action).focus_on_click(false).build());
    }
    let rename_export_buttons = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(200)
        .child(&rename_export_box)
        .build();
    content_header.pack_start(&rename_export_buttons);
    let content_toolbar = adw::ToolbarView::new();
    content_toolbar.add_top_bar(&content_header);
    // In an album with others in it: chooses whose pictures to show (see `sub_album_button.rs`).
    let sub_album_button = gtk::MenuButton::builder()
        .halign(gtk::Align::Center)
        .margin_top(3)
        .margin_bottom(6)
        .css_classes(["flat"])
        .always_show_arrow(true)
        .can_shrink(true)
        .visible(false)
        .build();
    content_toolbar.add_top_bar(&sub_album_button);
    content_toolbar.set_content(Some(&content_stack));
    content_toolbar.add_bottom_bar(&bottom_tab_bar);
    // The tabs' names are never cut short: in less room (or with larger text: sp) the names go
    // under the icons, then the tabs to the bottom.
    let content_bin = adw::BreakpointBin::builder()
        .child(&content_toolbar)
        .width_request(MIN_PAGE_WIDTH_PX)
        .height_request(200)
        .build();
    let breakpoint_narrower_than = |width_sp: f64| {
        let length_type = adw::BreakpointConditionLengthType::MaxWidth;
        adw::Breakpoint::new(adw::BreakpointCondition::new_length(length_type, width_sp, adw::LengthUnit::Sp))
    };
    let names_below_icons_breakpoint = breakpoint_narrower_than(MIN_SP_FOR_NAMES_BESIDE_ICONS);
    names_below_icons_breakpoint.add_setter(
        &tab_switcher,
        "policy",
        Some(&adw::ViewSwitcherPolicy::Narrow.to_value()),
    );
    let tabs_at_bottom_breakpoint = breakpoint_narrower_than(MIN_SP_FOR_TABS_AT_TOP);
    let few_buttons_breakpoint = breakpoint_narrower_than(MIN_SP_FOR_RENAME_IN_HEADER);
    for breakpoint in [&tabs_at_bottom_breakpoint, &few_buttons_breakpoint] {
        breakpoint.add_setter(&tab_switcher, "visible", Some(&false.to_value()));
        breakpoint.add_setter(&bottom_tab_bar, "reveal", Some(&true.to_value()));
    }
    few_buttons_breakpoint.add_setter(&rename_export_buttons, "visible", Some(&false.to_value()));
    for breakpoint in [names_below_icons_breakpoint, tabs_at_bottom_breakpoint, few_buttons_breakpoint] {
        content_bin.add_breakpoint(breakpoint); // (the last that applies wins)
    }
    let content_page = adw::NavigationPage::builder().title(t!("place.all")).child(&content_bin).build();

    let split_view = adw::NavigationSplitView::builder()
        .sidebar(&sidebar_page)
        .content(&content_page)
        .min_sidebar_width(220.0)
        .max_sidebar_width(320.0)
        .show_content(true)
        .build();
    // In still less room only one of the sidebar and the grid shows at a time, and the grid has a Back button.
    // Each then has the window's buttons, the ☰ menu and the tabs.
    let split_bin = adw::BreakpointBin::builder()
        .child(&split_view)
        .width_request(MIN_PAGE_WIDTH_PX)
        .height_request(200)
        .build();
    let one_side_breakpoint = breakpoint_narrower_than(MIN_SP_FOR_SIDE_BY_SIDE);
    one_side_breakpoint.add_setter(&split_view, "collapsed", Some(&true.to_value()));
    one_side_breakpoint.add_setter(&sidebar_header, "show-end-title-buttons", Some(&true.to_value()));
    for widget in [content_title.upcast_ref::<gtk::Widget>(), sidebar_menu_button.upcast_ref()] {
        one_side_breakpoint.add_setter(widget, "visible", Some(&true.to_value()));
    }
    one_side_breakpoint.add_setter(&sidebar_tab_bar, "reveal", Some(&true.to_value()));
    split_bin.add_breakpoint(one_side_breakpoint);
    let page =
        adw::NavigationPage::builder().title(t!("library.pictures")).tag("library").child(&split_bin).build();

    LibraryWidgets {
        page,
        sidebar_entries,
        sidebar_selection,
        sidebar_list,
        grid_items,
        grid_selection,
        grid,
        grid_factory,
        content_stack,
        content_page,
        view_title,
        busy_spinner,
        remove_folder_button,
        empty_page,
        new_album_button,
        welcome_button,
        pictures_folder,
        tab_stack,
        tab_switcher,
        bottom_tab_bar,
        sidebar_page,
        split_view,
        menu_button,
        turn_buttons,
        rename_export_buttons,
        sub_album_button,
    }
}

/// The menu of a folder. If it has pictures of its own: make an album from them, rename them, export them. If
/// its sub-folders have pictures: make an album from all of these too.
pub(super) fn folder_menu(folder: &Path, has_own_pictures: bool, has_sub_folder_pictures: bool) -> gio::Menu {
    let menu = gio::Menu::new();
    let folder_target = folder.to_string_lossy().to_variant();
    for (label, action, is_shown) in [
        (t!("menu.folder_to_album"), "library.folder-to-album", has_own_pictures),
        (t!("menu.folder_tree_to_album"), "library.folder-tree-to-album", has_sub_folder_pictures),
        (t!("menu.folder_rename"), "library.folder-rename", has_own_pictures),
        (t!("menu.folder_export"), "library.folder-export", has_own_pictures),
    ] {
        if !is_shown {
            continue;
        }
        let item = gio::MenuItem::new(Some(&label), None);
        item.set_action_and_target_value(Some(action), Some(&folder_target));
        menu.append_item(&item);
    }
    menu
}

/// The menu of an album.
pub(super) fn album_menu(album_id: i64) -> gio::Menu {
    let menu = gio::Menu::new();
    for (label, action) in [
        (t!("menu.new_sub_album"), "library.new-sub-album"),
        (t!("menu.move_album"), "library.move-album"),
        (t!("menu.rename_album"), "library.rename-album"),
        (t!("menu.delete_album"), "library.delete-album"),
    ] {
        let item = gio::MenuItem::new(Some(&label), None);
        item.set_action_and_target_value(Some(action), Some(&album_id.to_variant()));
        menu.append_item(&item);
    }
    menu
}

/// Puts each tab's key (Alt+1 to Alt+4) in its button's tooltip, and tells a screen reader of it.
fn set_tab_hints(tab_switcher: &gtk::Widget) {
    let mut buttons = vec![];
    let mut unvisited_widgets = vec![tab_switcher.clone()];
    while let Some(widget) = unvisited_widgets.pop() {
        if widget.is::<gtk::ToggleButton>() {
            buttons.push(widget);
            continue;
        }
        let mut next_child = widget.last_child();
        while let Some(child) = next_child {
            next_child = child.prev_sibling();
            unvisited_widgets.push(child);
        }
    }
    for (i, (button, tab)) in buttons.iter().zip(LibraryTab::ALL).enumerate() {
        button.set_tooltip_text(Some(&t!("tab.tooltip", name = tab.title(), key = format!("Alt+{}", i + 1))));
        button.update_property(&[gtk::accessible::Property::KeyShortcuts(&format!("Alt+{}", i + 1))]);
    }
}

/// A sidebar row: an expander, the name, and how many pictures (read out together).
fn sidebar_row_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else { return };
        let name_label =
            gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let count_label = gtk::Label::builder().css_classes(["dim-label", "numeric"]).build();
        let row_box = gtk::Box::builder().spacing(6).build();
        row_box.append(&name_label);
        row_box.append(&count_label);
        let expander = gtk::TreeExpander::builder().child(&row_box).build();
        list_item.set_child(Some(&expander));
    });
    factory.connect_bind(|_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else { return };
        let Some(row) = list_item.item().and_downcast::<gtk::TreeListRow>() else { return };
        let Some(entry) = sidebar_entry_of(row.upcast_ref()) else { return };
        let Some(expander) = list_item.child().and_downcast::<gtk::TreeExpander>() else { return };
        expander.set_list_row(Some(&row));
        let name_label =
            expander.child().and_then(|row_box| row_box.first_child()).and_downcast::<gtk::Label>();
        let Some(name_label) = name_label else { return };
        let Some(count_label) = name_label.next_sibling().and_downcast::<gtk::Label>() else { return };
        name_label.set_label(&entry.label());
        count_label.set_label(
            &entry.count().filter(|&count| count > 0).map(|count| count.to_string()).unwrap_or_default(),
        );
        let is_group = matches!(entry, SidebarEntry::Group { .. });
        list_item.set_selectable(!is_group);
        if is_group {
            name_label.add_css_class("heading");
        } else {
            name_label.remove_css_class("heading");
        }
        list_item.set_accessible_label(&entry.spoken_text());
    });
    factory
}

/// The page shown while the library is empty: it offers to add the Pictures folder, or to choose one. The
/// button given with it is the one that is to have the focus.
fn welcome_page(pictures_folder: Option<&Path>) -> (adw::StatusPage, gtk::Button) {
    let status_page = adw::StatusPage::builder()
        .icon_name("apertiph-picture-symbolic")
        .title(t!("welcome.title"))
        .description(t!("welcome.text"))
        .build();
    let choose_button = gtk::Button::builder()
        .label(t!("welcome.choose"))
        .action_name("library.add-folder")
        .css_classes(["pill"])
        .build();
    let mut welcome_button = choose_button.clone();
    let button_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .halign(gtk::Align::Center)
        .build();
    if let Some(folder) = pictures_folder {
        let name = apertiph_core::fsx::name_of(folder);
        let add_button = gtk::Button::builder()
            .label(t!("welcome.add", name = name))
            .action_name("library.add-pictures-dir")
            .css_classes(["pill", "suggested-action"])
            .build();
        button_box.append(&add_button);
        welcome_button = add_button;
    }
    button_box.append(&choose_button);
    status_page.set_child(Some(&button_box));
    (status_page, welcome_button)
}

/// The library page's ☰ menu. It holds only what can be done now: with pictures chosen, the picture menu; in
/// a folder or an album, its menu; with pictures shown, sorting, the slideshow and Select All; and always the
/// rest.
pub(super) fn library_menu(menu_state: &MenuState) -> gio::Menu {
    let menu = if menu_state.are_pictures_chosen {
        organise::picture_menu(menu_state.picture_menu_context, &menu_state.albums_to_go_to)
    } else {
        gio::Menu::new()
    };
    if let Some(shown_folder) = &menu_state.shown_folder {
        menu.append_section(
            None,
            &folder_menu(
                &shown_folder.path,
                menu_state.are_pictures_shown,
                shown_folder.has_sub_folder_pictures,
            ),
        );
    }
    if let Some(album_id) = menu_state.shown_album_id {
        menu.append_section(None, &album_menu(album_id));
    }
    if menu_state.are_pictures_shown {
        menu.append_section(None, &sort_menu());
        menu.append_section(None, &crate::viewer::slideshow_menu());
    }
    menu.append_section(None, &organise::menu_items_for_opening());
    let transfer_section = gio::Menu::new();
    let import_section = gio::Menu::new();
    import_section.append(Some(&t!("menu.import_pictures")), Some("library.import-pictures"));
    import_section.append(Some(&t!("menu.import_move")), Some("library.import-move"));
    import_section.append(Some(&t!("menu.places_online")), Some("library.places-online"));
    menu.append_section(None, &import_section);
    transfer_section.append(Some(&t!("menu.export")), Some("library.export"));
    transfer_section.append(Some(&t!("menu.import")), Some("library.import"));
    transfer_section.append(Some(&t!("menu.sidecars")), Some("library.sidecars"));
    menu.append_section(None, &transfer_section);
    let other_section = gio::Menu::new();
    if menu_state.are_pictures_shown {
        other_section.append(Some(&t!("menu.select_all")), Some("library.select-all"));
    }
    other_section.append(Some(&t!("menu.shortcuts")), Some("win.shortcuts"));
    menu.append_section(None, &other_section);
    menu
}

fn sort_menu() -> gio::Menu {
    let sort_choices = gio::Menu::new();
    for sort_by in library::SortBy::ALL {
        let item = gio::MenuItem::new(Some(&sort_by.label()), None);
        item.set_action_and_target_value(Some("library.sort"), Some(&sort_by.key().to_variant()));
        sort_choices.append_item(&item);
    }
    let reverse_section = gio::Menu::new();
    reverse_section.append(Some(&t!("menu.reverse")), Some("library.sort-reverse"));
    sort_choices.append_section(None, &reverse_section);
    let sort_section = gio::Menu::new();
    sort_section.append_submenu(Some(&t!("menu.sort_by")), &sort_choices);
    sort_section
}
