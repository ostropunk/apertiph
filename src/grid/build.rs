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
    pub welcome_button: gtk::Button,
    pub pictures_dir: Option<PathBuf>,
    pub tabs: adw::ViewStack,
    pub side_page: adw::NavigationPage,
    pub menu_button: gtk::MenuButton,
    pub rotate: gtk::Revealer,
    pub many: gtk::Revealer,
}

/// The library page's own look: sub-folders' tiles drawn as folders in the accent colour. At
/// the application's priority, so the user's stylesheet (`style.css`) still wins.
const CSS: &str = "
.snaps-folder-tab { background: color-mix(in srgb, var(--accent-bg-color) 75%, transparent);
  border-radius: 6px 6px 0 0; }
.snaps-folder-body { background: color-mix(in srgb, var(--accent-bg-color) 50%, var(--card-bg-color));
  border-radius: 0 8px 8px 8px; padding: 8px; box-shadow: 0 1px 2px var(--shade-color); }
.snaps-folder-picture { border-radius: 4px; background: color-mix(in srgb, currentColor 8%, transparent); }
";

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
        .css_classes(["snaps-grid"])
        .build();
    grid.update_property(&[gtk::accessible::Property::Label(&t!("library.pictures"))]);
    let grid_scroller = gtk::ScrolledWindow::builder().child(&grid).vexpand(true).hexpand(true).build();

    let pictures_dir = glib::user_special_dir(glib::UserDirectory::Pictures);
    let (welcome, welcome_button) = welcome_page(pictures_dir.as_deref());
    let empty_folder = adw::StatusPage::builder()
        .icon_name("snaps-picture-symbolic")
        .title(t!("empty.here"))
        .description(t!("empty.folder_note"))
        .build();

    let stack = gtk::Stack::new();
    stack.add_named(&welcome, Some("welcome"));
    stack.add_named(&grid_scroller, Some("grid"));
    stack.add_named(&empty_folder, Some("empty"));

    let title = adw::WindowTitle::new(&t!("place.all"), "");
    // The tabs in the middle of the header bar; what is shown, with its count, above the sidebar.
    let switcher = adw::ViewSwitcher::builder().stack(&tabs).policy(adw::ViewSwitcherPolicy::Wide).build();
    tab_hints(&switcher);
    let content_header = adw::HeaderBar::builder().title_widget(&switcher).build();
    side_header.set_title_widget(Some(&title));
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text(t!("common.menu"))
        .menu_model(&content_menu(false, false, false, None, false))
        .primary(true)
        .build();
    menu_button.update_property(&[gtk::accessible::Property::Label(&t!("common.menu"))]);
    content_header.pack_end(&menu_button);
    // Rotating the chosen pictures: fades in once a picture is chosen.
    let turns = gtk::Box::builder().css_classes(["linked"]).build();
    for (icon, label, action) in [
        ("snaps-turn-left-symbolic", t!("rotate.left_button"), "pic.turn-left"),
        ("snaps-turn-right-symbolic", t!("rotate.right_button"), "pic.turn-right"),
    ] {
        let b = gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(&label)
            .action_name(action)
            .focus_on_click(false)
            .build();
        b.update_property(&[gtk::accessible::Property::Label(&label)]);
        turns.append(&b);
    }
    let rotate = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(200)
        .child(&turns)
        .build();
    content_header.pack_start(&rotate);
    // Renaming and exporting several chosen pictures: fades in with more than one.
    let many_box = gtk::Box::builder().css_classes(["linked"]).build();
    for (label, action) in [(t!("menu.rename"), "pic.rename"), (t!("menu.export_pictures"), "pic.export")] {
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
    content_toolbar.set_content(Some(&stack));
    let content_page = adw::NavigationPage::builder().title(t!("place.all")).child(&content_toolbar).build();

    let split = adw::NavigationSplitView::builder()
        .sidebar(&side_page)
        .content(&content_page)
        .min_sidebar_width(220.0)
        .max_sidebar_width(320.0)
        .show_content(true)
        .build();
    let page =
        adw::NavigationPage::builder().title(t!("library.pictures")).tag("library").child(&split).build();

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
        welcome_button,
        pictures_dir,
        tabs,
        side_page,
        menu_button,
        rotate,
        many,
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

/// Each tab button says its key (Alt+1…4) in its tooltip and to a screen reader.
fn tab_hints(switcher: &adw::ViewSwitcher) {
    let mut buttons = vec![];
    let mut stack = vec![switcher.clone().upcast::<gtk::Widget>()];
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
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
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
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        let Some(row) = item.item().and_downcast::<gtk::TreeListRow>() else { return };
        let Some(place) = place_of(row.upcast_ref()) else { return };
        let expander = item.child().and_downcast::<gtk::TreeExpander>().unwrap();
        expander.set_list_row(Some(&row));
        let b = expander.child().and_downcast::<gtk::Box>().unwrap();
        let label = b.first_child().and_downcast::<gtk::Label>().unwrap();
        let count = b.last_child().and_downcast::<gtk::Label>().unwrap();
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
        .icon_name("snaps-picture-symbolic")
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
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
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
/// the album's in an album, an album from a folder (`folder`: its path, whether it holds pictures
/// of its own and whether its sub-folders do), sorting, the slideshow and
/// Select All with pictures shown; and the rest.
pub(super) fn content_menu(
    chosen: bool,
    in_album: bool,
    pictures: bool,
    folder: Option<(&Path, bool, bool)>,
    misnamed: bool,
) -> gio::Menu {
    let menu = if chosen { organise::picture_menu(in_album, true, misnamed) } else { gio::Menu::new() };
    if let Some((f, own, below)) = folder.filter(|(_, own, below)| *own || *below) {
        menu.append_section(None, &folder_menu(f, own, below));
    }
    if in_album {
        let album_section = gio::Menu::new();
        album_section.append(Some(&t!("menu.rename_album")), Some("library.rename-album"));
        album_section.append(Some(&t!("menu.delete_album")), Some("library.delete-album"));
        menu.append_section(None, &album_section);
    }
    if pictures {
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
    if pictures {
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
