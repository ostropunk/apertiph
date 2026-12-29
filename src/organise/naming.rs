//! Renaming one picture or many, importing and exporting: one dialog, names by a pattern
//! (`names`), with a live preview.

use std::collections::HashSet;

use super::*;
use apertiph_core::edits;
use apertiph_core::names::{self, FactOverrides, PictureFacts};
use editing::PictureWithEdits;
use files::{CopyMoveResult, batch_result_text};
use undo::UndoStep;

/// What the dialog is for.
#[derive(Clone)]
enum NamingPurpose {
    /// These pictures, in their folders.
    Rename(Vec<PathBuf>),
    /// These pictures, copied to a folder (optionally smaller).
    Export(Vec<PathBuf>),
    /// Pictures from a folder or card, into the library.
    Import,
}

impl NamingPurpose {
    fn settings_key(&self) -> &'static str {
        match self {
            NamingPurpose::Rename(_) => "rename",
            NamingPurpose::Export(_) => "export",
            NamingPurpose::Import => "import",
        }
    }
}

/// The sizes Export offers: the longest side (0: the file as it is).
pub const EXPORT_LONGEST_SIDES: &[u32] = &[0, 3840, 2048, 1280];

/// The dialog's state.
struct NamingDialog {
    purpose: NamingPurpose,
    dialog: adw::Dialog,
    pattern_row: adw::EntryRow,
    date_row: adw::EntryRow,
    place_row: adw::EntryRow,
    /// What is wrong with the pattern and the date, each under its field.
    pattern_fault: FieldFault,
    date_fault: FieldFault,
    album_fault: FieldFault,
    /// The timer that has the faults read out when the user stops typing, and the text read out last.
    fault_timer: RefCell<Option<glib::SourceId>>,
    announced_faults: RefCell<String>,
    run_button: gtk::Button,
    preview_group: adw::PreferencesGroup,
    preview_rows: RefCell<Vec<gtk::Widget>>,
    /// The pictures and their facts. None until they have been read. Import: only those that aren't in the
    /// library yet.
    pictures: RefCell<Option<Vec<(PathBuf, PictureFacts)>>>,
    /// Import: how many pictures were left out because the library already has them.
    known_picture_count: Cell<usize>,
    /// Export: the folder; import: the folder the pictures come from.
    folder: RefCell<Option<PathBuf>>,
    folder_row: adw::ActionRow,
    /// Import: the library folders, one chosen.
    roots: Vec<PathBuf>,
    root_row: adw::ComboRow,
    album_row: adw::EntryRow,
    move_row: adw::SwitchRow,
    size_row: adw::ComboRow,
    /// The pictures with quick edits. Export writes these as new files; the others it copies.
    edited_pictures: HashSet<PathBuf>,
    /// The number of the latest reading of the pictures. If an older reading ends after it, its result is
    /// dropped.
    latest_reading_id: Cell<u64>,
    /// The timer that updates the preview after typing (see `update_preview_after_typing`).
    typing_timer: RefCell<Option<glib::SourceId>>,
}

/// Shows what is wrong with a field: a row under it with a warning sign and a text. Hidden when nothing is
/// wrong.
#[derive(Clone)]
struct FieldFault {
    field: adw::EntryRow,
    fault_row: adw::ActionRow,
}

impl FieldFault {
    fn for_field(field: &adw::EntryRow) -> FieldFault {
        // Tab skips it: a screen reader reads the text by itself, and with the field.
        let fault_row = adw::ActionRow::builder().use_markup(false).visible(false).focusable(false).build();
        fault_row.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
        FieldFault { field: field.clone(), fault_row }
    }

    /// Shows `fault_text`, or hides the row if it is None. The field shows the fault by more than its colour:
    /// the text, the warning sign, and its state for a screen reader.
    fn show(&self, fault_text: Option<&str>) {
        let has_fault = fault_text.is_some();
        self.fault_row.set_title(fault_text.unwrap_or_default());
        self.fault_row.set_visible(has_fault);
        if has_fault {
            self.field.add_css_class("error");
        } else {
            self.field.remove_css_class("error");
        }
        // The focus is on the text in the row, so the state goes there.
        let Some(text_widget) =
            self.field.delegate().and_then(|delegate| delegate.dynamic_cast::<gtk::Widget>().ok())
        else {
            return;
        };
        use gtk::accessible::{Property, State};
        let state =
            if has_fault { gtk::AccessibleInvalidState::True } else { gtk::AccessibleInvalidState::False };
        text_widget.update_state(&[State::Invalid(state)]);
        text_widget.update_property(&[Property::Description(fault_text.unwrap_or_default())]);
    }
}

/// With more pictures than `INSTANT_PREVIEW_LIMIT`, the preview waits until the user hasn't typed for
/// `TYPING_PAUSE`.
const INSTANT_PREVIEW_LIMIT: usize = 200;
const TYPING_PAUSE: std::time::Duration = std::time::Duration::from_millis(200);

/// How long after the last key a fault is read out.
const FAULT_ANNOUNCE_DELAY: std::time::Duration = std::time::Duration::from_millis(1000);

/// "2024-05-01" or "2024-05-01 14:03" as Unix seconds (local time).
pub fn parse_date(text: &str) -> Option<i64> {
    let text = text.trim();
    let (date, time) = text.split_once([' ', 'T']).map_or((text, None), |(date, time)| (date, Some(time)));
    let mut date_parts = date.split('-').map(|part| part.parse::<i32>().ok());
    let (year, month, day) = (date_parts.next()??, date_parts.next()??, date_parts.next()??);
    let (hour, minute) = match time {
        Some(time) => {
            let (hour, minute) = time.split_once(':')?;
            (hour.parse().ok()?, minute.parse().ok()?)
        }
        None => (12, 0),
    };
    glib::DateTime::from_local(year, month, day, hour, minute, 0.0).ok().map(|date_time| date_time.to_unix())
}

/// Every picture in `folder` and its sub-folders (hidden ones left out), in name order.
fn find_pictures_under(folder: &Path) -> Vec<PathBuf> {
    let mut pictures = vec![];
    let mut folders_to_read = vec![folder.to_path_buf()];
    while let Some(folder) = folders_to_read.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with('.')) {
                continue;
            }
            match entry.file_type() {
                Ok(file_type) if file_type.is_dir() => folders_to_read.push(path),
                Ok(_) if path.is_file() && apertiph_core::folder::is_picture(&path) => pictures.push(path),
                _ => {}
            }
        }
    }
    pictures.sort();
    pictures
}

/// A camera card or phone that is mounted (it has a DCIM folder), to import from.
fn mounted_card_folder() -> Option<PathBuf> {
    gio::VolumeMonitor::get()
        .mounts()
        .iter()
        .filter_map(|mount| mount.root().path())
        .map(|path| path.join("DCIM"))
        .find(|path| path.is_dir())
}

/// The pictures' facts, their places looked up (offline, or online when chosen).
fn read_facts_and_places(paths: Vec<PathBuf>) -> Vec<(PathBuf, PictureFacts)> {
    let conn = library::open(&library::default_path()).ok();
    let is_online = apertiph_core::settings::looks_up_places_online(); // once, not once a picture
    paths
        .into_iter()
        .map(|path| {
            // (A file that can't be read has no facts, and is listed all the same.)
            let mut facts = catch_panic(|| Ok(names::read_facts(&path))).unwrap_or_default();
            if let Some((lat, lon)) = facts.coordinates {
                facts.place = match &conn {
                    Some(conn) => apertiph_core::places::place_at(conn, lat, lon, is_online),
                    None => apertiph_core::places::nearest_town(lat, lon),
                };
            }
            (path, facts)
        })
        .collect()
}

/// `path` with the home folder as "~".
fn shorten_home_path(path: &Path) -> String {
    match path.strip_prefix(glib::home_dir()) {
        Ok(relative_path) => Path::new("~").join(relative_path).display().to_string(),
        Err(_) => path.display().to_string(),
    }
}

impl Organiser {
    pub fn open_rename_dialog(self: &Rc<Self>, paths: Vec<PathBuf>) {
        self.open_naming_dialog(NamingPurpose::Rename(paths));
    }

    pub fn open_export_dialog(self: &Rc<Self>, paths: Vec<PathBuf>) {
        self.open_naming_dialog(NamingPurpose::Export(paths));
    }

    pub fn open_import_dialog(self: &Rc<Self>) {
        self.open_naming_dialog(NamingPurpose::Import);
    }

    fn open_naming_dialog(self: &Rc<Self>, purpose: NamingPurpose) -> Option<Rc<NamingDialog>> {
        let roots = library::roots(&self.conn).unwrap_or_default();
        if matches!(purpose, NamingPurpose::Import) && roots.is_empty() {
            self.tell_user(&t!("names.no_library"));
            return None;
        }
        let (title, run_label) = match &purpose {
            NamingPurpose::Rename(pictures) if pictures.len() == 1 => {
                (t!("files.rename_title", name = name_of(&pictures[0])), t!("files.rename"))
            }
            NamingPurpose::Rename(pictures) => (tn!("names.rename_many", pictures.len()), t!("files.rename")),
            NamingPurpose::Export(pictures) => {
                (tn!("names.export_title", pictures.len()), t!("names.export"))
            }
            NamingPurpose::Import => (t!("names.import_title"), t!("names.import")),
        };
        let dialog = adw::Dialog::builder().title(&title).content_width(540).content_height(680).build();
        let header =
            adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
        let cancel_button = gtk::Button::with_label(&t!("common.cancel"));
        let run_button = gtk::Button::builder().label(&run_label).sensitive(false).build();
        run_button.add_css_class("suggested-action");
        header.pack_start(&cancel_button);
        header.pack_end(&run_button);
        // With large text in a narrow dialog, the title doesn't fit between the buttons. It is then shown
        // below them.
        let title_below = gtk::Label::builder().label(&title).wrap(true).visible(false).build();
        title_below.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        title_below.set_justify(gtk::Justification::Center);
        title_below.add_css_class("title");
        let narrow_condition = adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            300.0,
            adw::LengthUnit::Sp,
        );
        let narrow_breakpoint = adw::Breakpoint::new(narrow_condition);
        narrow_breakpoint.add_setter(&header, "show-title", Some(&false.to_value()));
        narrow_breakpoint.add_setter(&title_below, "visible", Some(&true.to_value()));
        dialog.set_size_request(280, 200);
        dialog.add_breakpoint(narrow_breakpoint);
        let page = adw::PreferencesPage::new();

        // The folders: where the pictures come from or go to.
        let folder_group = adw::PreferencesGroup::new();
        let folder_row = adw::ActionRow::builder()
            .title(if matches!(purpose, NamingPurpose::Import) {
                t!("names.from")
            } else {
                t!("names.to_folder")
            })
            .subtitle(t!("names.choose_folder_first"))
            .build();
        let choose_button =
            gtk::Button::builder().label(t!("names.choose")).valign(gtk::Align::Center).build();
        folder_row.add_suffix(&choose_button);
        let root_row = adw::ComboRow::builder()
            .title(t!("names.into"))
            .model(&gtk::StringList::new(
                &roots
                    .iter()
                    .map(|root| shorten_home_path(root))
                    .collect::<Vec<_>>()
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
            ))
            .build();
        let album_row = adw::EntryRow::builder().title(t!("names.into_album")).build();
        let album_fault = FieldFault::for_field(&album_row);
        let move_row = adw::SwitchRow::builder()
            .title(t!("names.move"))
            .subtitle(t!("names.move_sub"))
            .active(apertiph_core::settings::import_moves_files())
            .build();
        let size_row = adw::ComboRow::builder()
            .title(t!("names.size"))
            .model(&gtk::StringList::new(
                &EXPORT_LONGEST_SIDES
                    .iter()
                    .map(|&longest_side| {
                        if longest_side == 0 {
                            t!("names.size_full")
                        } else {
                            t!("names.size_px", px = longest_side)
                        }
                    })
                    .collect::<Vec<_>>()
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
            ))
            .selected(
                EXPORT_LONGEST_SIDES
                    .iter()
                    .position(|&longest_side| longest_side == apertiph_core::settings::export_longest_side())
                    .unwrap_or(0) as u32,
            )
            .build();
        match &purpose {
            NamingPurpose::Rename(_) => {}
            NamingPurpose::Export(_) => {
                folder_group.add(&folder_row);
                folder_group.add(&size_row);
            }
            NamingPurpose::Import => {
                folder_group.add(&folder_row);
                folder_group.add(&root_row);
                folder_group.add(&album_row);
                folder_group.add(&album_fault.fault_row);
                folder_group.add(&move_row);
            }
        }
        if !matches!(purpose, NamingPurpose::Rename(_)) {
            page.add(&folder_group);
        }

        // The name.
        let initial_pattern = match &purpose {
            NamingPurpose::Rename(pictures) if pictures.len() == 1 => fsx::stem_of(&pictures[0]),
            NamingPurpose::Rename(_) => {
                apertiph_core::settings::name_pattern("rename").unwrap_or_else(|| "{date}_{n}".into())
            }
            NamingPurpose::Export(_) => {
                apertiph_core::settings::name_pattern("export").unwrap_or_else(|| "{name}".into())
            }
            NamingPurpose::Import => {
                apertiph_core::settings::name_pattern("import").unwrap_or_else(|| "{date:%Y}/{name}".into())
            }
        };
        let name_group = adw::PreferencesGroup::builder()
            .title(t!("names.name"))
            .description(if matches!(purpose, NamingPurpose::Rename(_)) {
                t!("names.help")
            } else {
                t!("names.help_folders")
            })
            .build();
        let pattern_row = adw::EntryRow::builder().title(t!("names.pattern")).text(&initial_pattern).build();
        name_group.add(&pattern_row);
        let pattern_fault = FieldFault::for_field(&pattern_row);
        name_group.add(&pattern_fault.fault_row);
        let token_box = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .max_children_per_line(7)
            .row_spacing(6)
            .column_spacing(6)
            .margin_top(6)
            .build();
        for token in names::TOKENS {
            let button = gtk::Button::builder()
                .label(t!(&format!("names.token.{token}")))
                .tooltip_text(format!("{{{token}}}"))
                .build();
            let pattern_row = pattern_row.clone();
            let token = *token;
            button.connect_clicked(move |_| {
                let mut position = pattern_row.position();
                pattern_row.insert_text(&format!("{{{token}}}"), &mut position);
                pattern_row.set_position(position);
                pattern_row.grab_focus_without_selecting();
            });
            token_box.append(&button);
            // Tab stops at the button only, not also at the box's child around it.
            if let Some(token_box_child) = button.parent() {
                token_box_child.set_focusable(false);
            }
        }
        name_group.add(&token_box);
        page.add(&name_group);

        // Date and place for all, instead of the pictures' own.
        let overrides_group = adw::PreferencesGroup::builder()
            .title(t!("names.for_all"))
            .description(t!("names.for_all_help"))
            .build();
        let date_row = adw::EntryRow::builder().title(t!("names.date")).build();
        let place_row = adw::EntryRow::builder().title(t!("names.place")).build();
        overrides_group.add(&date_row);
        let date_fault = FieldFault::for_field(&date_row);
        overrides_group.add(&date_fault.fault_row);
        overrides_group.add(&place_row);
        page.add(&overrides_group);

        let preview_group = adw::PreferencesGroup::builder().title(t!("names.preview")).build();
        page.add(&preview_group);

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&title_below);
        toolbar.set_content(Some(&page));
        dialog.set_child(Some(&toolbar));
        dialog.set_default_widget(Some(&run_button));

        let naming = Rc::new(NamingDialog {
            purpose: purpose.clone(),
            dialog: dialog.clone(),
            pattern_row: pattern_row.clone(),
            date_row: date_row.clone(),
            place_row: place_row.clone(),
            pattern_fault,
            date_fault,
            album_fault,
            fault_timer: RefCell::default(),
            announced_faults: RefCell::default(),
            run_button: run_button.clone(),
            preview_group,
            preview_rows: RefCell::default(),
            pictures: RefCell::default(),
            known_picture_count: Cell::new(0),
            folder: RefCell::default(),
            folder_row: folder_row.clone(),
            roots,
            root_row: root_row.clone(),
            album_row: album_row.clone(),
            move_row,
            size_row: size_row.clone(),
            edited_pictures: library::edited_pictures(&self.conn).unwrap_or_default(),
            latest_reading_id: Cell::new(0),
            typing_timer: RefCell::default(),
        });

        {
            let naming = Rc::downgrade(&naming);
            album_row.connect_changed(move |_| {
                if let Some(naming) = naming.upgrade() {
                    naming.album_fault.show(None);
                }
            });
        }
        for row in [&pattern_row, &date_row, &place_row] {
            let naming = Rc::downgrade(&naming);
            row.connect_changed(move |_| {
                if let Some(naming) = naming.upgrade() {
                    naming.update_preview_after_typing();
                }
            });
        }
        {
            let naming = Rc::downgrade(&naming);
            root_row.connect_selected_notify(move |_| {
                if let Some(naming) = naming.upgrade() {
                    naming.update_preview();
                }
            });
        }
        {
            let naming = Rc::downgrade(&naming);
            size_row.connect_selected_notify(move |_| {
                if let Some(naming) = naming.upgrade() {
                    naming.update_preview();
                }
            });
        }
        {
            let dialog = dialog.clone();
            cancel_button.connect_clicked(move |_| {
                dialog.close();
            });
        }
        {
            let (naming, weak) = (naming.clone(), Rc::downgrade(self));
            choose_button.connect_clicked(move |_| {
                let Some(organiser) = weak.upgrade() else { return };
                let folder_dialog =
                    gtk::FileDialog::builder().title(naming.folder_row.title()).modal(true).build();
                if let Some(folder) = naming.folder.borrow().as_ref() {
                    folder_dialog.set_initial_folder(Some(&gio::File::for_path(folder)));
                }
                let naming = naming.clone();
                glib::spawn_future_local(async move {
                    match folder_dialog.select_folder_future(Some(&organiser.window)).await {
                        Ok(file) => {
                            if let Some(folder) = file.path() {
                                naming.set_folder(folder);
                            }
                            // Put the focus back in the dialog, at the name pattern: the folder dialog leaves
                            // it outside.
                            naming.pattern_row.grab_focus();
                        }
                        Err(e) => glib::g_debug!("apertiph", "no folder chosen: {e}"),
                    }
                });
            });
        }
        {
            let (naming, weak) = (naming.clone(), Rc::downgrade(self));
            run_button.connect_clicked(move |_| {
                if let Some(organiser) = weak.upgrade() {
                    organiser.start_rename_export_or_import(&naming);
                }
            });
        }
        {
            // Enter in the name runs it, like the button.
            let run_button = run_button.clone();
            pattern_row.connect_entry_activated(move |_| {
                if run_button.is_sensitive() {
                    run_button.emit_clicked();
                }
            });
        }

        match &purpose {
            NamingPurpose::Rename(pictures) | NamingPurpose::Export(pictures) => {
                let paths = pictures.clone();
                naming.read_pictures(move || paths);
            }
            NamingPurpose::Import => {
                if let Some(folder) = mounted_card_folder() {
                    naming.set_folder(folder);
                } else {
                    naming.update_preview();
                }
            }
        }
        if let NamingPurpose::Export(_) = purpose {
            if let Some(folder) = apertiph_core::settings::export_folder().filter(|folder| folder.is_dir()) {
                naming.set_folder(folder);
            }
        }
        dialog.present(Some(&self.window));
        pattern_row.grab_focus();
        Some(naming)
    }

    /// Closes the dialog and starts the renaming, exporting or importing it describes. If the album's name is
    /// ambiguous, it says so and the dialog stays open.
    fn start_rename_export_or_import(self: &Rc<Self>, naming: &Rc<NamingDialog>) {
        let Some(destinations) = naming.planned_destinations() else { return };
        if destinations.is_empty() {
            return;
        }
        // Before any file is copied or moved.
        if let (NamingPurpose::Import, Some(album_name)) =
            (&naming.purpose, library::clean_name(&naming.album_row.text()))
        {
            if let Err(e) = add_to_album::check_name_is_unambiguous(&self.conn, &album_name) {
                naming.album_fault.show(Some(&e.to_string()));
                ui::announce(&naming.dialog, &e.to_string());
                naming.album_row.grab_focus();
                return;
            }
        }
        apertiph_core::settings::set_name_pattern(naming.purpose.settings_key(), &naming.pattern_row.text());
        naming.dialog.close();
        match naming.purpose.clone() {
            NamingPurpose::Rename(_) => self.rename_pictures(destinations),
            NamingPurpose::Export(_) => {
                let longest_side =
                    EXPORT_LONGEST_SIDES[naming.size_row.selected() as usize % EXPORT_LONGEST_SIDES.len()];
                apertiph_core::settings::set_export_longest_side(longest_side);
                if let Some(folder) = naming.folder.borrow().as_ref() {
                    apertiph_core::settings::set_export_folder(folder);
                }
                self.export_pictures(
                    destinations,
                    longest_side,
                    naming.folder.borrow().clone().unwrap_or_default(),
                );
            }
            NamingPurpose::Import => {
                let is_move = naming.move_row.is_active();
                apertiph_core::settings::set_import_moves_files(is_move);
                let album_name = library::clean_name(&naming.album_row.text());
                self.import_pictures(destinations, is_move, album_name);
            }
        }
    }

    fn rename_pictures(self: &Rc<Self>, destinations: Vec<(PathBuf, PathBuf)>) {
        let destinations: Vec<_> = destinations.into_iter().filter(|(from, to)| from != to).collect();
        if destinations.is_empty() {
            return;
        }
        self.rename_files(destinations, |organiser, result| {
            let text = match (result.errors.first(), result.moved.as_slice()) {
                (Some(e), []) => t!("files.couldnt_rename", error = e),
                (None, [(_, to)]) => t!("files.renamed", name = name_of(to)),
                _ => result.summary(|count| tn!("names.renamed_many", count)),
            };
            organiser.report_copy_or_move(&text, result);
        });
    }

    pub(super) fn export_pictures(
        self: &Rc<Self>,
        destinations: Vec<(PathBuf, PathBuf)>,
        longest_side: u32,
        folder: PathBuf,
    ) {
        self.tell_user(&t!("names.exporting", pictures = picture_count_text(destinations.len())));
        let pictures = destinations.iter().map(|(from, _)| from.clone()).collect();
        self.run_when_none_busy(pictures, move |organiser| async move {
            let total_count = destinations.len();
            let exports: Vec<_> =
                destinations.into_iter().map(|(from, to)| (organiser.picture_with_edits(from), to)).collect();
            let results = gio::spawn_blocking(move || {
                exports
                    .into_iter()
                    .map(|(picture, to)| {
                        catch_panic(|| export_picture(&picture, &to, longest_side)).map(|()| to)
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_else(|_| vec![Err(t!("error.stumbled"))]);
            let (successes, errors): (Vec<_>, Vec<_>) = results.into_iter().partition(Result::is_ok);
            let exported_files: Vec<PathBuf> = successes.into_iter().flatten().collect();
            let error = errors.into_iter().find_map(Result::err);
            let text = batch_result_text(exported_files.len(), total_count, error.as_ref(), || {
                t!(
                    "names.exported",
                    pictures = picture_count_text(exported_files.len()),
                    folder = name_of(&folder)
                )
            });
            organiser.tell_result(
                &text,
                (!exported_files.is_empty())
                    .then_some(UndoStep::CopiedOrMoved { moved: vec![], copies: exported_files }),
            );
        });
    }

    fn import_pictures(
        self: &Rc<Self>,
        destinations: Vec<(PathBuf, PathBuf)>,
        is_move: bool,
        album_name: Option<String>,
    ) {
        self.tell_user(&t!("names.importing", pictures = picture_count_text(destinations.len())));
        self.run_to_end(|organiser| async move {
            let reported_album_name = album_name.clone();
            let (result, library_result) = gio::spawn_blocking(move || {
                let mut result = CopyMoveResult::default();
                for (from, to) in destinations {
                    match to.parent().map_or(Ok(()), fsx::make_folder) {
                        Ok(()) => result.copy_or_move(from, to, is_move),
                        Err(e) => result.errors.push(e.to_string()),
                    }
                }
                // Add them to the library now, without waiting for the scanner, and to the album.
                let imported_pictures: Vec<PathBuf> = result.new_paths().cloned().collect();
                let library_result =
                    library::open(&library::default_path()).map_err(add_to_album::Error::from).and_then(
                        |conn| add_imported_to_library(&conn, &imported_pictures, album_name.as_deref()),
                    );
                (result, library_result)
            })
            .await
            .unwrap_or_else(|_| (CopyMoveResult::after_panic(), Ok(false)));
            let mut text = result.summary(|count| t!("names.imported", pictures = picture_count_text(count)));
            match (&reported_album_name, library_result) {
                (Some(name), Ok(true)) => text = t!("names.imported_album", text = text, album = name),
                (_, Ok(_)) => {}
                // The files were imported, and the scanner will find them. But they aren't in the album.
                (_, Err(e)) => {
                    text = t!("sentence.then", text = text, more = e);
                }
            }
            let CopyMoveResult { moved, copies, .. } = result;
            let is_any_imported = !moved.is_empty() || !copies.is_empty();
            organiser
                .tell_result(&text, is_any_imported.then_some(UndoStep::CopiedOrMoved { moved, copies }));
            organiser.emit_change(Change::Marks);
        });
    }
}

/// Adds pictures that were just imported to the library and, if `album_name` is given, to the end of that
/// album (made if needed). Returns whether they were added to an album.
fn add_imported_to_library(
    conn: &Connection,
    imported_pictures: &[PathBuf],
    album_name: Option<&str>,
) -> Result<bool, add_to_album::Error> {
    let folders =
        imported_pictures.iter().filter_map(|picture| picture.parent().map(Path::to_path_buf)).collect();
    library::scan_with(conn, false, &folders)?;
    let Some(name) = album_name.filter(|_| !imported_pictures.is_empty()) else { return Ok(false) };
    let (album_id, ..) = add_to_album::find_or_make_album(conn, &name.into())?;
    library::add_to_album_and_list_added(conn, album_id, imported_pictures)?;
    Ok(true)
}

/// Exports one picture. `longest_side` 0: a copy of the file, or a new file if the picture has quick edits.
/// Else a JPEG with at most that many pixels on its longest side. Only the plain copy keeps the metadata.
fn export_picture(picture: &PictureWithEdits, to: &Path, longest_side: u32) -> Result<(), String> {
    if let Some(folder) = to.parent() {
        fsx::make_folder(folder).map_err(|e| e.to_string())?;
    }
    let image = match picture.finished_image()? {
        Some(image) if longest_side == 0 => return edits::save_new_copy(&image, to),
        None if longest_side == 0 => return fsx::copy_new(&picture.path, to).map_err(|e| e.to_string()),
        Some(image) => image,
        None => {
            let (mut image, colour_profile) = apertiph_core::decode::decode_first_frame(&picture.path)?;
            if let Some(colour_profile) = colour_profile {
                colour_profile.convert_to_srgb(&mut image);
            }
            image
        }
    };
    edits::save_new_smaller_copy(&image, longest_side, to)
}

impl NamingDialog {
    /// Finds the pictures and reads their facts, then shows their new names. In the background, because a
    /// camera card can be slow. The result of an earlier call that is still running is dropped.
    fn read_pictures(self: &Rc<Self>, find_pictures: impl FnOnce() -> Vec<PathBuf> + Send + 'static) {
        let reading_id = self.latest_reading_id.get() + 1;
        self.latest_reading_id.set(reading_id);
        self.pictures.replace(None);
        self.update_preview();
        let weak = Rc::downgrade(self);
        let is_import = matches!(self.purpose, NamingPurpose::Import);
        glib::spawn_future_local(async move {
            let (pictures, known_picture_count) = gio::spawn_blocking(move || {
                let paths = find_pictures();
                if !is_import {
                    return (read_facts_and_places(paths), 0);
                }
                // Those the library has already (every byte the same) are left out.
                let conn = library::open(&library::default_path()).ok();
                let (new_pictures, known_pictures): (Vec<PathBuf>, Vec<PathBuf>) =
                    paths.into_iter().partition(|path| {
                        let Some(conn) = &conn else { return true };
                        let size = std::fs::metadata(path).map(|metadata| metadata.len()).unwrap_or(0);
                        let Ok(fingerprint) = library::fingerprint(path, size) else { return true };
                        !library::has_same_picture(conn, path, &fingerprint).unwrap_or(false)
                    });
                (read_facts_and_places(new_pictures), known_pictures.len())
            })
            .await
            .unwrap_or_default();
            let Some(naming) = weak.upgrade() else { return };
            if naming.latest_reading_id.get() != reading_id {
                return;
            }
            naming.known_picture_count.set(known_picture_count);
            naming.pictures.replace(Some(pictures));
            naming.update_preview();
        });
    }

    fn set_folder(self: &Rc<Self>, folder: PathBuf) {
        self.folder_row.set_subtitle(&glib::markup_escape_text(&shorten_home_path(&folder)));
        self.folder.replace(Some(folder.clone()));
        match self.purpose {
            NamingPurpose::Import => self.read_pictures(move || find_pictures_under(&folder)),
            _ => self.update_preview(),
        }
    }

    /// Has a screen reader read the faults out, when the user has stopped typing: a half-written date isn't a
    /// fault yet.
    fn announce_faults_after_pause(self: &Rc<Self>, faults: Vec<String>) {
        if let Some(timer) = self.fault_timer.take() {
            timer.remove();
        }
        let Some(faults_text) =
            faults.into_iter().reduce(|text, fault| t!("sentence.then", text = text, more = fault))
        else {
            self.announced_faults.take();
            return;
        };
        if *self.announced_faults.borrow() == faults_text {
            return;
        }
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(FAULT_ANNOUNCE_DELAY, move || {
            let Some(naming) = weak.upgrade() else { return };
            naming.fault_timer.take();
            ui::announce(&naming.dialog, &faults_text);
            naming.announced_faults.replace(faults_text);
        });
        self.fault_timer.replace(Some(timer));
    }

    fn read_fact_overrides(&self) -> Result<FactOverrides, ()> {
        let date_text = self.date_row.text();
        let taken = if date_text.trim().is_empty() { None } else { Some(parse_date(&date_text).ok_or(())?) };
        let place_text = self.place_row.text();
        let place = Some(place_text.trim().to_string()).filter(|place| !place.is_empty());
        Ok(FactOverrides { taken_at: taken, place })
    }

    /// The new path of each picture (from, to), as the dialog is filled in now. None if something is missing
    /// or wrong.
    fn planned_destinations(&self) -> Option<Vec<(PathBuf, PathBuf)>> {
        let pattern = self.pattern_row.text();
        names::check_pattern(&pattern).ok()?;
        let fact_overrides = self.read_fact_overrides().ok()?;
        let pictures = self.pictures.borrow();
        let pictures = pictures.as_ref()?;
        let destination_folder = match self.purpose {
            NamingPurpose::Rename(_) => None,
            NamingPurpose::Export(_) => Some(self.folder.borrow().clone()?),
            NamingPurpose::Import => Some(self.roots.get(self.root_row.selected() as usize)?.clone()),
        };
        let pattern = match self.purpose {
            // Renaming keeps each picture in its folder.
            NamingPurpose::Rename(_) => pattern.replace('/', "-"),
            _ => pattern.to_string(),
        };
        let is_export = matches!(self.purpose, NamingPurpose::Export(_));
        let is_smaller = is_export
            && EXPORT_LONGEST_SIDES[self.size_row.selected() as usize % EXPORT_LONGEST_SIDES.len()] > 0;
        let new_extension = |path: &Path| {
            let can_keep_ending =
                || names::picture_extension(path).is_some_and(|ending| edits::can_save_as(&ending));
            match () {
                _ if is_smaller => Some("jpg"),
                // In its own format, if that can be written.
                _ if self.edited_pictures.contains(path) && !can_keep_ending() => {
                    Some(edits::copy_extension(path))
                }
                _ => None,
            }
        };
        Some(names::plan_names(
            &pattern,
            pictures,
            &fact_overrides,
            destination_folder.as_deref(),
            new_extension,
        ))
    }

    /// Updates the preview. With many pictures it waits until the user stops typing: working out all the
    /// names at every key would slow the typing down.
    fn update_preview_after_typing(self: &Rc<Self>) {
        if self.pictures.borrow().as_ref().is_none_or(|pictures| pictures.len() <= INSTANT_PREVIEW_LIMIT) {
            return self.update_preview();
        }
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(TYPING_PAUSE, move || {
            if let Some(naming) = weak.upgrade() {
                naming.typing_timer.take();
                naming.update_preview();
            }
        });
        if let Some(old_timer) = self.typing_timer.replace(Some(timer)) {
            old_timer.remove();
        }
    }

    /// Updates the preview, the faults and whether the button can be pressed, from what the dialog says now.
    fn update_preview(self: &Rc<Self>) {
        for row in self.preview_rows.borrow_mut().drain(..) {
            self.preview_group.remove(&row);
        }
        let pattern = self.pattern_row.text();
        let pattern_fault_text = names::check_pattern(&pattern)
            .err()
            .filter(|_| !pattern.is_empty())
            .map(|token| t!("names.unknown", token = token));
        let date_fault_text = self.read_fact_overrides().is_err().then(|| t!("names.bad_date"));
        self.pattern_fault.show(pattern_fault_text.as_deref());
        self.date_fault.show(date_fault_text.as_deref());
        let has_fault = pattern_fault_text.is_some() || date_fault_text.is_some();
        self.announce_faults_after_pause(
            [pattern_fault_text, date_fault_text].into_iter().flatten().collect(),
        );
        let destinations = self.planned_destinations();
        self.run_button
            .set_sensitive(destinations.as_ref().is_some_and(|destinations| !destinations.is_empty()));
        let description = if has_fault {
            String::new() // the fault is shown at its field
        } else if self.folder.borrow().is_none() && !matches!(self.purpose, NamingPurpose::Rename(_)) {
            t!("names.choose_folder_first")
        } else if self.pictures.borrow().is_none() {
            t!("names.reading")
        } else {
            let picture_count = self.pictures.borrow().as_ref().map_or(0, Vec::len);
            let mut text = tn!("names.count", picture_count);
            if self.known_picture_count.get() > 0 {
                text = t!(
                    "names.and_known",
                    text = text,
                    more = tn!("names.known", self.known_picture_count.get())
                );
            }
            text
        };
        self.preview_group.set_description(Some(&description));
        let Some(destinations) = destinations else { return };
        let shown_destination = |path: &Path| -> String {
            match &self.purpose {
                NamingPurpose::Rename(_) => name_of(path),
                NamingPurpose::Export(_) => self
                    .folder
                    .borrow()
                    .as_ref()
                    .and_then(|folder| path.strip_prefix(folder).ok())
                    .map_or_else(|| name_of(path), |relative_path| relative_path.display().to_string()),
                NamingPurpose::Import => self
                    .roots
                    .get(self.root_row.selected() as usize)
                    .and_then(|root| path.strip_prefix(root).ok())
                    .map_or_else(|| name_of(path), |relative_path| relative_path.display().to_string()),
            }
        };
        const PREVIEW_ROWS_LIMIT: usize = 30;
        let mut preview_rows = self.preview_rows.borrow_mut();
        for (from, to) in destinations.iter().take(PREVIEW_ROWS_LIMIT) {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&name_of(from)))
                .subtitle(glib::markup_escape_text(&shown_destination(to)))
                .build();
            row.add_css_class("property");
            // A screen reader says both the old name and the new one.
            let row_widget: &gtk::Widget = row.upcast_ref();
            row_widget.reset_relation(gtk::AccessibleRelation::LabelledBy);
            row_widget.update_property(&[gtk::accessible::Property::Label(&t!(
                "names.becomes",
                from = name_of(from),
                to = shown_destination(to)
            ))]);
            self.preview_group.add(&row);
            preview_rows.push(row.upcast());
        }
        if destinations.len() > PREVIEW_ROWS_LIMIT {
            let more_row = adw::ActionRow::builder()
                .title(tn!("names.more", destinations.len() - PREVIEW_ROWS_LIMIT))
                .build();
            self.preview_group.add(&more_row);
            preview_rows.push(more_row.upcast());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{TempDir, run_with_file_size_limit};

    fn without_edits(path: &Path) -> PictureWithEdits {
        PictureWithEdits { path: path.to_path_buf(), edits: Ok(None) }
    }

    /// A photo whose colour profile has more colours than sRGB. The copies have no profile, so their colours
    /// are converted to sRGB. A plain copy of the file keeps its profile and its colours.
    #[test]
    fn copies_of_wide_colours_look_right_without_a_profile() {
        use crate::testutil::{SRGB_RED_IN_P3, are_colours_near, make_wide_colour_pictures};
        let temp_dir = TempDir::new("export-colours");
        let pixel =
            |file: &Path| apertiph_core::decode::decode(file).unwrap().frames[0].image.get_pixel(5, 5).0;
        for path in make_wide_colour_pictures(temp_dir.path()) {
            assert!(are_colours_near(pixel(&path), SRGB_RED_IN_P3, 6), "{path:?}: {:?}", pixel(&path));
            let copy_path = |name: &str| path.with_file_name(format!("{}-{name}", fsx::name_of(&path)));
            let mut edits = edits::Edits::new((32, 24));
            edits.crop = Some(edits::PixelRect { x: 0, y: 0, w: 16, h: 16 });
            let saved_edits =
                library::SavedEdits { svg: edits.to_svg(None), fingerprint: library::fingerprint_now(&path) };
            let edited_picture = PictureWithEdits { path: path.clone(), edits: Ok(Some(saved_edits)) };
            for (picture, longest_side, copy) in [
                (&edited_picture, 0, copy_path("edited.png")),
                (&edited_picture, 8, copy_path("edited-smaller.jpg")),
                (&without_edits(&path), 8, copy_path("smaller.jpg")),
            ] {
                export_picture(picture, &copy, longest_side).unwrap();
                let decoded = apertiph_core::decode::decode(&copy).unwrap();
                assert!(decoded.colour_profile.is_none());
                assert!(are_colours_near(pixel(&copy), [255, 0, 0, 255], 8), "{copy:?}: {:?}", pixel(&copy));
            }
            let whole_copy = copy_path("whole");
            export_picture(&without_edits(&path), &whole_copy, 0).unwrap();
            assert!(std::fs::read(&whole_copy).unwrap() == std::fs::read(&path).unwrap());
        }
    }

    /// Exporting to a full disk: an error, and nothing half written is left, whichever way the picture
    /// goes out.
    #[test]
    fn a_full_disk_leaves_no_part_of_an_export() {
        run_with_file_size_limit(
            20_000,
            "organise::naming::tests::a_full_disk_leaves_no_part_of_an_export",
            || {
                let temp_dir = TempDir::new("export-full");
                let (original, export_folder) = (temp_dir.path().join("a.jpg"), temp_dir.path().join("out"));
                // Noise, which takes much room at a good quality.
                let mut noise = 1u32;
                let noise_image = image::RgbImage::from_fn(300, 300, |_, _| {
                    noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    image::Rgb([(noise >> 24) as u8, (noise >> 16) as u8, (noise >> 8) as u8])
                });
                let mut small_jpeg = vec![];
                noise_image
                    .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(
                        &mut small_jpeg,
                        10,
                    ))
                    .unwrap();
                std::fs::write(&original, small_jpeg).unwrap();
                let mut edits = edits::Edits::new((300, 300));
                edits.set_crop(edits::PixelRect { x: 0, y: 0, w: 299, h: 299 });
                let svg = edits.to_svg(None);
                let saved_edits =
                    library::SavedEdits { svg, fingerprint: library::fingerprint_now(&original) };
                let picture_with_edits =
                    PictureWithEdits { path: original.clone(), edits: Ok(Some(saved_edits)) };
                assert!(
                    export_picture(&without_edits(&original), &export_folder.join("smaller.jpg"), 1000)
                        .is_err()
                );
                assert!(export_picture(&picture_with_edits, &export_folder.join("edited.png"), 0).is_err());
                assert_eq!(std::fs::read_dir(&export_folder).unwrap().count(), 0);
                // There is room for a small one.
                export_picture(&without_edits(&original), &export_folder.join("smaller.jpg"), 60).unwrap();
                assert_eq!(std::fs::read_dir(&export_folder).unwrap().count(), 1);
            },
        );
    }

    /// Pixels that are fully see-through can still hold a colour. It mustn't show in a copy: a JPEG has white
    /// there, a PNG with edits has clear pixels without colour.
    #[test]
    fn see_through_pixels_show_nothing_in_an_export() {
        let temp_dir = TempDir::new("export-clear");
        let (original, export_folder) = (temp_dir.path().join("a.png"), temp_dir.path().join("out"));
        let red = |alpha| image::Rgba([255, 0, 0, alpha]);
        let blue = image::Rgba([0, 0, 255, 255]);
        image::RgbaImage::from_fn(80, 80, |x, _| if x < 40 { red(0) } else { blue }).save(&original).unwrap();
        let mut edits = edits::Edits::new((80, 80));
        edits.set_crop(edits::PixelRect { x: 0, y: 0, w: 70, h: 80 });
        let svg = edits.to_svg(None);
        let saved_edits = library::SavedEdits { svg, fingerprint: library::fingerprint_now(&original) };
        let picture_with_edits = PictureWithEdits { path: original.clone(), edits: Ok(Some(saved_edits)) };
        for (index, picture) in [without_edits(&original), picture_with_edits].iter().enumerate() {
            for longest in [30, 1000] {
                let copy_path = export_folder.join(format!("{index}-{longest}.jpg"));
                export_picture(picture, &copy_path, longest).unwrap();
                let copy = image::open(&copy_path).unwrap().into_rgb8();
                assert!(copy.get_pixel(3, 9).0.iter().all(|channel| *channel > 245), "{index} {longest}");
                // Nor at the edge, by the pixels beside it.
                assert!(
                    copy.pixels().all(|pixel| pixel[0] <= pixel[2].saturating_add(12)),
                    "{index} {longest}: red"
                );
            }
            if index == 1 {
                let copy_path = export_folder.join("full.png");
                export_picture(picture, &copy_path, 0).unwrap();
                let copy = image::open(&copy_path).unwrap().into_rgba8();
                assert_eq!(*copy.get_pixel(3, 3), image::Rgba([0; 4]));
                assert!(copy.pixels().all(|pixel| pixel[0] == 0));
            }
        }
    }

    #[test]
    fn reads_dates() {
        let unix_time = |year, month, day, hour, minute| {
            glib::DateTime::from_local(year, month, day, hour, minute, 0.0).unwrap().to_unix()
        };
        assert_eq!(parse_date("2024-05-01"), Some(unix_time(2024, 5, 1, 12, 0)));
        assert_eq!(parse_date(" 2024-05-01 14:03 "), Some(unix_time(2024, 5, 1, 14, 3)));
        assert_eq!(parse_date("2024-13-01"), None);
        assert_eq!(parse_date("yesterday"), None);
    }

    /// The disk has too little room for the export, by a little or by a lot: it gives an error and leaves no
    /// broken file. (The test runs itself in a new process, because the size limit is for a whole process.)
    #[test]
    fn an_export_without_room_fails_whole() {
        let temp_dir = crate::testutil::TempDir::new("export-room");
        let (original, export_path) = (temp_dir.path().join("a.png"), temp_dir.path().join("out/a.jpg"));
        let pixel = |x: u32, y: u32| image::Rgb([(x * y) as u8, (x ^ y) as u8, (x + y) as u8]);
        let test_image = image::RgbImage::from_fn(300, 200, pixel);
        if let Some(limit_text) = std::env::var_os("APERTIPH_TEST_LIMIT") {
            let limit_bytes: libc::rlim_t = limit_text.to_str().unwrap().parse().unwrap();
            let file_size_limit = libc::rlimit { rlim_cur: limit_bytes, rlim_max: limit_bytes };
            test_image.save(&original).unwrap();
            // SAFETY: two plain calls; writing too much is then an error, not a signal.
            unsafe {
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &file_size_limit), 0);
            }
            let result = export_picture(&without_edits(&original), &export_path, 1280);
            let file_count = std::fs::read_dir(export_path.parent().unwrap()).unwrap().count();
            assert_eq!(
                (result.is_ok(), file_count),
                if limit_bytes > 1_000_000 { (true, 1) } else { (false, 0) }
            );
            return;
        }
        test_image.save(&original).unwrap();
        export_picture(&without_edits(&original), &export_path, 1280).unwrap();
        let whole_size = std::fs::metadata(&export_path).unwrap().len();
        for limit in [10_000_000, whole_size - 1000, whole_size / 2] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "organise::naming::tests::an_export_without_room_fails_whole"])
                .env("APERTIPH_TEST_LIMIT", limit.to_string())
                .output()
                .unwrap();
            assert!(output.status.success(), "{limit}: {}", String::from_utf8_lossy(&output.stderr));
        }
    }

    #[test]
    fn finds_pictures_under() {
        let temp_dir = TempDir::new("under");
        std::fs::create_dir_all(temp_dir.path().join("DCIM/100CANON")).unwrap();
        std::fs::create_dir_all(temp_dir.path().join(".thumbs")).unwrap();
        for name in
            ["DCIM/100CANON/IMG_2.JPG", "DCIM/100CANON/IMG_1.JPG", ".thumbs/t.jpg", "notes.txt", "a.png"]
        {
            std::fs::write(temp_dir.path().join(name), b"x").unwrap();
        }
        let found_pictures: Vec<String> = find_pictures_under(temp_dir.path())
            .iter()
            .map(|path| path.strip_prefix(temp_dir.path()).unwrap().display().to_string())
            .collect();
        assert_eq!(found_pictures, ["DCIM/100CANON/IMG_1.JPG", "DCIM/100CANON/IMG_2.JPG", "a.png"]);
    }

    /// Another folder is chosen while the first, a slow card, is still being looked through: only the
    /// last one's pictures are imported.
    #[test]
    fn window_import_is_from_the_folder_it_says() {
        let temp_dir = TempDir::new("import-two");
        let temp_folder = temp_dir.path().canonicalize().unwrap();
        crate::testutil::in_a_window(async move |app| {
            let (card_folder, other_folder) = (temp_folder.join("card"), temp_folder.join("other"));
            std::fs::create_dir(temp_folder.join("library")).unwrap();
            for (folder, count) in [(&card_folder, 5000), (&other_folder, 1)] {
                std::fs::create_dir(folder).unwrap();
                (0..count).for_each(|i| std::fs::write(folder.join(format!("{i}.png")), b"x").unwrap());
            }
            let (editor, _) =
                crate::editor::window_tests::open_editor(app, &temp_folder.join("library"), (30, 20)).await;
            let naming = editor.organiser.open_naming_dialog(NamingPurpose::Import).unwrap();
            naming.set_folder(card_folder);
            naming.set_folder(other_folder.clone());
            assert!(naming.pictures.borrow().is_none(), "not known yet");
            glib::timeout_future(std::time::Duration::from_secs(5)).await;
            let pictures = naming.pictures.borrow();
            let paths: Vec<&PathBuf> = pictures.as_ref().unwrap().iter().map(|(path, _)| path).collect();
            assert_eq!(
                (naming.folder.borrow().as_ref(), paths),
                (Some(&other_folder), vec![&other_folder.join("0.png")])
            );
        });
    }

    /// Two albums have the name that was typed: the dialog says so, and no file is touched.
    #[test]
    fn window_import_asks_which_album_first() {
        let temp_dir = TempDir::new("import-which");
        let temp_folder = temp_dir.path().canonicalize().unwrap();
        crate::testutil::in_a_window(async move |app| {
            let (card_folder, library_folder) = (temp_folder.join("card"), temp_folder.join("library"));
            std::fs::create_dir(&library_folder).unwrap();
            std::fs::create_dir(&card_folder).unwrap();
            std::fs::write(card_folder.join("a.png"), b"x").unwrap();
            let (editor, _) = crate::editor::window_tests::open_editor(app, &library_folder, (30, 20)).await;
            let organiser = &editor.organiser;
            for outer_name in ["Hero", "Robots"] {
                let outer_id = library::create_album_in(&organiser.conn, outer_name, None).unwrap();
                library::create_album_in(&organiser.conn, "Covers", outer_id).unwrap().unwrap();
            }
            let library_file_count = || std::fs::read_dir(&library_folder).unwrap().count();
            let count_before = library_file_count();
            let naming = organiser.open_naming_dialog(NamingPurpose::Import).unwrap();
            naming.set_folder(card_folder.clone());
            glib::timeout_future(std::time::Duration::from_secs(1)).await;
            naming.pattern_row.set_text("{name}");
            glib::timeout_future(std::time::Duration::from_secs(1)).await;
            assert_eq!(naming.planned_destinations().map(|destinations| destinations.len()), Some(1));
            let (ambiguous_name, clear_name) = ("covers", "Hero/Covers");
            naming.album_row.set_text(ambiguous_name);
            organiser.start_rename_export_or_import(&naming);
            assert!(naming.album_fault.fault_row.title().contains("Hero › Covers, Robots › Covers"));
            assert!(
                naming.dialog.is_mapped()
                    && library_file_count() == count_before
                    && card_folder.join("a.png").exists()
            );
            naming.album_row.set_text(clear_name);
            assert!(!naming.album_fault.fault_row.is_visible());
        });
    }
}
