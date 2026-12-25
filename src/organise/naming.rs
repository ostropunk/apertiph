//! Renaming one picture or many, importing and exporting: one dialog, names by a pattern
//! (`names`), with a live preview.

use super::*;
use crate::names::{self, Facts, Given};
use files::{Batch, batch_text};
use undo::Step;

/// What the dialog is for.
#[derive(Clone)]
enum Job {
    /// These pictures, in their folders.
    Rename(Vec<PathBuf>),
    /// These pictures, copied to a folder (optionally smaller).
    Export(Vec<PathBuf>),
    /// Pictures from a folder or card, into the library.
    Import,
}

impl Job {
    fn key(&self) -> &'static str {
        match self {
            Job::Rename(_) => "rename",
            Job::Export(_) => "export",
            Job::Import => "import",
        }
    }
}

/// The sizes Export offers: the longest side (0: the file as it is).
pub const SIZES: &[u32] = &[0, 3840, 2048, 1280];

/// The dialog's state.
struct Naming {
    job: Job,
    dialog: adw::Dialog,
    pattern: adw::EntryRow,
    date: adw::EntryRow,
    place: adw::EntryRow,
    go: gtk::Button,
    preview: adw::PreferencesGroup,
    rows: RefCell<Vec<gtk::Widget>>,
    /// The pictures and what they say, once read (import: those not in the library yet).
    pictures: RefCell<Option<Vec<(PathBuf, Facts)>>>,
    /// Import: pictures the library already has, left out.
    known: Cell<usize>,
    /// Export: the folder; import: the folder the pictures come from.
    folder: RefCell<Option<PathBuf>>,
    folder_row: adw::ActionRow,
    /// Import: the library folders, one chosen.
    roots: Vec<PathBuf>,
    into: adw::ComboRow,
    album: adw::EntryRow,
    moving: adw::SwitchRow,
    size: adw::ComboRow,
    /// Counts the times the pictures were read: an older reading that ends later is dropped.
    reading: Cell<u64>,
}

/// "2024-05-01" or "2024-05-01 14:03" as Unix seconds (local time).
pub fn parse_date(s: &str) -> Option<i64> {
    let s = s.trim();
    let (d, t) = s.split_once([' ', 'T']).map_or((s, None), |(d, t)| (d, Some(t)));
    let mut d = d.split('-').map(|p| p.parse::<i32>().ok());
    let (y, mo, da) = (d.next()??, d.next()??, d.next()??);
    let (h, mi) = match t {
        Some(t) => {
            let (h, m) = t.split_once(':')?;
            (h.parse().ok()?, m.parse().ok()?)
        }
        None => (12, 0),
    };
    glib::DateTime::from_local(y, mo, da, h, mi, 0.0).ok().map(|t| t.to_unix())
}

/// Every picture under `dir`, in its sub-folders too (hidden ones left out), in name order.
fn pictures_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.')) {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(p),
                Ok(_) if p.is_file() && crate::folder::is_picture(&p) => out.push(p),
                _ => {}
            }
        }
    }
    out.sort();
    out
}

/// A camera card or phone that is mounted (it has a DCIM folder), to import from.
fn card() -> Option<PathBuf> {
    gio::VolumeMonitor::get()
        .mounts()
        .iter()
        .filter_map(|m| m.root().path())
        .map(|p| p.join("DCIM"))
        .find(|p| p.is_dir())
}

/// The pictures' facts, their places looked up (offline, or online when chosen).
fn read_facts(paths: Vec<PathBuf>) -> Vec<(PathBuf, Facts)> {
    let conn = library::open(&library::default_path()).ok();
    let online = crate::settings::places_online(); // once, not once a picture
    paths
        .into_iter()
        .map(|p| {
            let mut f = names::facts(&p);
            if let Some((lat, lon)) = f.position {
                f.place = match &conn {
                    Some(c) => crate::places::place(c, lat, lon, online),
                    None => crate::places::nearest(lat, lon),
                };
            }
            (p, f)
        })
        .collect()
}

/// `path` with the home folder as "~".
fn short(path: &Path) -> String {
    match path.strip_prefix(glib::home_dir()) {
        Ok(rest) => Path::new("~").join(rest).display().to_string(),
        Err(_) => path.display().to_string(),
    }
}

impl Organiser {
    pub fn rename_dialog(self: &Rc<Self>, paths: Vec<PathBuf>) {
        self.naming_dialog(Job::Rename(paths));
    }

    pub fn export_dialog(self: &Rc<Self>, paths: Vec<PathBuf>) {
        self.naming_dialog(Job::Export(paths));
    }

    pub fn import_dialog(self: &Rc<Self>) {
        self.naming_dialog(Job::Import);
    }

    fn naming_dialog(self: &Rc<Self>, job: Job) {
        let roots = library::roots(&self.conn).unwrap_or_default();
        if matches!(job, Job::Import) && roots.is_empty() {
            self.tell(&t!("names.no_library"));
            return;
        }
        let (title, go_label) = match &job {
            Job::Rename(p) if p.len() == 1 => {
                (t!("files.rename_title", name = name_of(&p[0])), t!("files.rename"))
            }
            Job::Rename(p) => (tn!("names.rename_many", p.len()), t!("files.rename")),
            Job::Export(p) => (tn!("names.export_title", p.len()), t!("names.export")),
            Job::Import => (t!("names.import_title"), t!("names.import")),
        };
        let dialog = adw::Dialog::builder().title(&title).content_width(540).content_height(680).build();
        let header =
            adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
        let cancel = gtk::Button::with_label(&t!("common.cancel"));
        let go = gtk::Button::builder().label(&go_label).sensitive(false).build();
        go.add_css_class("suggested-action");
        header.pack_start(&cancel);
        header.pack_end(&go);
        let page = adw::PreferencesPage::new();

        // Where from or to.
        let where_group = adw::PreferencesGroup::new();
        let folder_row = adw::ActionRow::builder()
            .title(if matches!(job, Job::Import) { t!("names.from") } else { t!("names.to_folder") })
            .subtitle(t!("names.choose_folder_first"))
            .build();
        let choose = gtk::Button::builder().label(t!("names.choose")).valign(gtk::Align::Center).build();
        folder_row.add_suffix(&choose);
        let into = adw::ComboRow::builder()
            .title(t!("names.into"))
            .model(&gtk::StringList::new(
                &roots
                    .iter()
                    .map(|r| short(r))
                    .collect::<Vec<_>>()
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
            ))
            .build();
        let album = adw::EntryRow::builder().title(t!("names.into_album")).build();
        let moving = adw::SwitchRow::builder()
            .title(t!("names.move"))
            .subtitle(t!("names.move_sub"))
            .active(crate::settings::import_move())
            .build();
        let size = adw::ComboRow::builder()
            .title(t!("names.size"))
            .model(&gtk::StringList::new(
                &SIZES
                    .iter()
                    .map(|&s| if s == 0 { t!("names.size_full") } else { t!("names.size_px", px = s) })
                    .collect::<Vec<_>>()
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
            ))
            .selected(SIZES.iter().position(|&s| s == crate::settings::export_size()).unwrap_or(0) as u32)
            .build();
        match &job {
            Job::Rename(_) => {}
            Job::Export(_) => {
                where_group.add(&folder_row);
                where_group.add(&size);
            }
            Job::Import => {
                where_group.add(&folder_row);
                where_group.add(&into);
                where_group.add(&album);
                where_group.add(&moving);
            }
        }
        if !matches!(job, Job::Rename(_)) {
            page.add(&where_group);
        }

        // The name.
        let start = match &job {
            Job::Rename(p) if p.len() == 1 => {
                p[0].file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
            }
            Job::Rename(_) => crate::settings::pattern("rename").unwrap_or_else(|| "{date}_{n}".into()),
            Job::Export(_) => crate::settings::pattern("export").unwrap_or_else(|| "{name}".into()),
            Job::Import => crate::settings::pattern("import").unwrap_or_else(|| "{date:%Y}/{name}".into()),
        };
        let name_group = adw::PreferencesGroup::builder()
            .title(t!("names.name"))
            .description(if matches!(job, Job::Rename(_)) {
                t!("names.help")
            } else {
                t!("names.help_folders")
            })
            .build();
        let pattern = adw::EntryRow::builder().title(t!("names.pattern")).text(&start).build();
        name_group.add(&pattern);
        let tokens = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .max_children_per_line(7)
            .row_spacing(6)
            .column_spacing(6)
            .margin_top(6)
            .build();
        for token in names::TOKENS {
            let b = gtk::Button::builder()
                .label(t!(&format!("names.token.{token}")))
                .tooltip_text(format!("{{{token}}}"))
                .build();
            let p = pattern.clone();
            let token = *token;
            b.connect_clicked(move |_| {
                let mut at = p.position();
                p.insert_text(&format!("{{{token}}}"), &mut at);
                p.set_position(at);
                p.grab_focus_without_selecting();
            });
            tokens.append(&b);
        }
        name_group.add(&tokens);
        page.add(&name_group);

        // Date and place for all, instead of the pictures' own.
        let given_group = adw::PreferencesGroup::builder()
            .title(t!("names.for_all"))
            .description(t!("names.for_all_help"))
            .build();
        let date = adw::EntryRow::builder().title(t!("names.date")).build();
        let place = adw::EntryRow::builder().title(t!("names.place")).build();
        given_group.add(&date);
        given_group.add(&place);
        page.add(&given_group);

        let preview = adw::PreferencesGroup::builder().title(t!("names.preview")).build();
        page.add(&preview);

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&page));
        dialog.set_child(Some(&toolbar));
        dialog.set_default_widget(Some(&go));

        let n = Rc::new(Naming {
            job: job.clone(),
            dialog: dialog.clone(),
            pattern: pattern.clone(),
            date: date.clone(),
            place: place.clone(),
            go: go.clone(),
            preview,
            rows: RefCell::default(),
            pictures: RefCell::default(),
            known: Cell::new(0),
            folder: RefCell::default(),
            folder_row: folder_row.clone(),
            roots,
            into: into.clone(),
            album,
            moving,
            size: size.clone(),
            reading: Cell::new(0),
        });

        for e in [&pattern, &date, &place] {
            let n = Rc::downgrade(&n);
            e.connect_changed(move |_| {
                if let Some(n) = n.upgrade() {
                    n.show();
                }
            });
        }
        {
            let n = Rc::downgrade(&n);
            into.connect_selected_notify(move |_| {
                if let Some(n) = n.upgrade() {
                    n.show();
                }
            });
        }
        {
            let n = Rc::downgrade(&n);
            size.connect_selected_notify(move |_| {
                if let Some(n) = n.upgrade() {
                    n.show();
                }
            });
        }
        {
            let d = dialog.clone();
            cancel.connect_clicked(move |_| {
                d.close();
            });
        }
        {
            let (n, weak) = (n.clone(), Rc::downgrade(self));
            choose.connect_clicked(move |_| {
                let Some(o) = weak.upgrade() else { return };
                let fd = gtk::FileDialog::builder().title(n.folder_row.title()).modal(true).build();
                if let Some(f) = n.folder.borrow().as_ref() {
                    fd.set_initial_folder(Some(&gio::File::for_path(f)));
                }
                let n = n.clone();
                glib::spawn_future_local(async move {
                    match fd.select_folder_future(Some(&o.window)).await {
                        Ok(f) => {
                            if let Some(dir) = f.path() {
                                n.set_folder(dir);
                            }
                            // Back in the dialog, at the name (the chooser leaves the focus outside).
                            n.pattern.grab_focus();
                        }
                        Err(e) => glib::g_debug!("snaps", "no folder chosen: {e}"),
                    }
                });
            });
        }
        {
            let (n, weak) = (n.clone(), Rc::downgrade(self));
            go.connect_clicked(move |_| {
                if let Some(o) = weak.upgrade() {
                    o.run_naming(&n);
                }
            });
        }
        {
            // Enter in the name runs it, like the button.
            let go = go.clone();
            pattern.connect_entry_activated(move |_| {
                if go.is_sensitive() {
                    go.emit_clicked();
                }
            });
        }

        match &job {
            Job::Rename(p) | Job::Export(p) => n.read(p.clone()),
            Job::Import => {
                if let Some(dir) = card() {
                    n.set_folder(dir);
                } else {
                    n.show();
                }
            }
        }
        if let Job::Export(_) = job {
            if let Some(dir) = crate::settings::export_folder().filter(|d| d.is_dir()) {
                n.set_folder(dir);
            }
        }
        dialog.present(Some(&self.window));
        pattern.grab_focus();
    }

    /// Does what the dialog says, then closes it.
    fn run_naming(self: &Rc<Self>, n: &Rc<Naming>) {
        let Some(plan) = n.plan() else { return };
        if plan.is_empty() {
            return;
        }
        crate::settings::set_pattern(n.job.key(), &n.pattern.text());
        n.dialog.close();
        match n.job.clone() {
            Job::Rename(_) => self.rename_all(plan),
            Job::Export(_) => {
                let size = SIZES[n.size.selected() as usize % SIZES.len()];
                crate::settings::set_export_size(size);
                if let Some(dir) = n.folder.borrow().as_ref() {
                    crate::settings::set_export_folder(dir);
                }
                self.export_all(plan, size, n.folder.borrow().clone().unwrap_or_default());
            }
            Job::Import => {
                let moving = n.moving.is_active();
                crate::settings::set_import_move(moving);
                let album = library::clean_name(&n.album.text());
                self.import_all(plan, moving, album);
            }
        }
    }

    fn rename_all(self: &Rc<Self>, plan: Vec<(PathBuf, PathBuf)>) {
        let plan: Vec<_> = plan.into_iter().filter(|(from, to)| from != to).collect();
        if plan.is_empty() {
            return;
        }
        self.rename_files(plan, |o, batch| {
            let text = match (batch.errors.first(), batch.moved.as_slice()) {
                (Some(e), []) => t!("files.couldnt_rename", error = e),
                (None, [(_, to)]) => t!("files.renamed", name = name_of(to)),
                _ => batch.text(|n| tn!("names.renamed_many", n)),
            };
            o.files_placed(&text, batch);
        });
    }

    fn export_all(self: &Rc<Self>, plan: Vec<(PathBuf, PathBuf)>, size: u32, dir: PathBuf) {
        self.tell(&t!("names.exporting", pictures = count(plan.len())));
        self.run_to_end(|o| async move {
            let results = gio::spawn_blocking(move || {
                plan.into_iter()
                    .map(|(from, to)| export_one(&from, &to, size).map(|()| to))
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let total = results.len();
            let (done, errors): (Vec<_>, Vec<_>) = results.into_iter().partition(Result::is_ok);
            let done: Vec<PathBuf> = done.into_iter().flatten().collect();
            let error = errors.into_iter().find_map(Result::err);
            let text = batch_text(done.len(), total, error.as_ref(), || {
                t!("names.exported", pictures = count(done.len()), folder = name_of(&dir))
            });
            o.finish(&text, (!done.is_empty()).then_some(Step::Placed { moved: vec![], copies: done }));
        });
    }

    fn import_all(self: &Rc<Self>, plan: Vec<(PathBuf, PathBuf)>, moving: bool, album: Option<String>) {
        self.tell(&t!("names.importing", pictures = count(plan.len())));
        self.run_to_end(|o| async move {
            let album_name = album.clone();
            let (batch, in_library) = gio::spawn_blocking(move || {
                let mut batch = Batch::default();
                for (from, to) in plan {
                    match to.parent().map_or(Ok(()), fsx::make_folder) {
                        Ok(()) => batch.place(from, to, moving),
                        Err(e) => batch.errors.push(e.to_string()),
                    }
                }
                // Into the library now (not when the scanner gets to them), and the album.
                let arrived: Vec<PathBuf> = batch.arrived().cloned().collect();
                let in_library = library::open(&library::default_path())
                    .and_then(|conn| add_imported(&conn, &arrived, album.as_deref()));
                (batch, in_library)
            })
            .await
            .unwrap_or_else(|_| (Batch::stumbled(), Ok(false)));
            let mut text = batch.text(|n| t!("names.imported", pictures = count(n)));
            match (&album_name, in_library) {
                (Some(name), Ok(true)) => text = t!("names.imported_album", text = text, album = name),
                (_, Ok(_)) => {}
                // The pictures are there, and the scanner finds them; the album wasn't filled.
                (_, Err(e)) => {
                    text = t!("sentence.then", text = text, more = t!("bring.library_error", error = e));
                }
            }
            let Batch { moved, copies, .. } = batch;
            let any = !moved.is_empty() || !copies.is_empty();
            o.finish(&text, any.then_some(Step::Placed { moved, copies }));
            o.changed(Change::Marks);
        });
    }
}

/// Pictures just imported: into the library, and at the end of the album with this name (made if
/// needed). True if there is an album they are in.
fn add_imported(conn: &Connection, arrived: &[PathBuf], album: Option<&str>) -> rusqlite::Result<bool> {
    let folders = arrived.iter().filter_map(|p| p.parent().map(Path::to_path_buf)).collect();
    library::scan_with(conn, false, &folders)?;
    let Some(name) = album.filter(|_| !arrived.is_empty()) else { return Ok(false) };
    let id = match library::album_named(conn, name)? {
        Some(a) => Some(a.id),
        None => library::create_album(conn, name)?,
    };
    let Some(id) = id else { return Ok(false) };
    library::add_to_album_listed(conn, id, arrived)?;
    Ok(true)
}

/// One picture out: the file as it is, or (`size` > 0) at most `size` on its longest side, as
/// JPEG, without its metadata.
fn export_one(from: &Path, to: &Path, size: u32) -> Result<(), String> {
    if let Some(dir) = to.parent() {
        fsx::make_folder(dir).map_err(|e| e.to_string())?;
    }
    if size == 0 {
        return fsx::copy_new(from, to).map_err(|e| e.to_string());
    }
    let mut img = image::DynamicImage::ImageRgba8(crate::decode::decode_first(from)?);
    if img.width().max(img.height()) > size {
        img = img.resize(size, size, image::imageops::FilterType::Lanczos3);
    }
    let mut jpeg = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&img.to_rgb8())
        .map_err(|e| e.to_string())?;
    fsx::write_new(to, &jpeg).map_err(|e| e.to_string())
}

impl Naming {
    /// Reads the pictures' facts (in the background), then shows the names.
    fn read(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let id = self.reading.get() + 1;
        self.reading.set(id);
        self.pictures.replace(None);
        self.show();
        let n = Rc::downgrade(self);
        let import = matches!(self.job, Job::Import);
        glib::spawn_future_local(async move {
            let (pictures, known) = gio::spawn_blocking(move || {
                if !import {
                    return (read_facts(paths), 0);
                }
                // Those the library has already (every byte the same) are left out.
                let conn = library::open(&library::default_path()).ok();
                let (new, known): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| {
                    let Some(c) = &conn else { return true };
                    let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                    let Ok(fp) = library::fingerprint(p, size) else { return true };
                    !library::has_same_picture(c, p, &fp).unwrap_or(false)
                });
                (read_facts(new), known.len())
            })
            .await
            .unwrap_or_default();
            let Some(n) = n.upgrade() else { return };
            if n.reading.get() != id {
                return;
            }
            n.known.set(known);
            n.pictures.replace(Some(pictures));
            n.show();
        });
    }

    fn set_folder(self: &Rc<Self>, dir: PathBuf) {
        self.folder_row.set_subtitle(&glib::markup_escape_text(&short(&dir)));
        self.folder.replace(Some(dir.clone()));
        match self.job {
            Job::Import => {
                let n = Rc::downgrade(self);
                // Finding the pictures can take a while on a card: in the background too.
                glib::spawn_future_local(async move {
                    let found = gio::spawn_blocking(move || pictures_under(&dir)).await.unwrap_or_default();
                    if let Some(n) = n.upgrade() {
                        n.read(found);
                    }
                });
            }
            _ => self.show(),
        }
    }

    fn given(&self) -> Result<Given, ()> {
        let d = self.date.text();
        let taken = if d.trim().is_empty() { None } else { Some(parse_date(&d).ok_or(())?) };
        let p = self.place.text();
        let place = Some(p.trim().to_string()).filter(|p| !p.is_empty());
        Ok(Given { taken, place })
    }

    /// Where each picture goes, as the dialog says now; None while it can't be done.
    fn plan(&self) -> Option<Vec<(PathBuf, PathBuf)>> {
        let pattern = self.pattern.text();
        names::check(&pattern).ok()?;
        let given = self.given().ok()?;
        let pictures = self.pictures.borrow();
        let pictures = pictures.as_ref()?;
        let dest = match self.job {
            Job::Rename(_) => None,
            Job::Export(_) => Some(self.folder.borrow().clone()?),
            Job::Import => Some(self.roots.get(self.into.selected() as usize)?.clone()),
        };
        let pattern = match self.job {
            // Renaming keeps each picture in its folder.
            Job::Rename(_) => pattern.replace('/', "-"),
            _ => pattern.to_string(),
        };
        let ending = match self.job {
            Job::Export(_) if SIZES[self.size.selected() as usize % SIZES.len()] > 0 => Some("jpg"),
            _ => None,
        };
        Some(names::plan(&pattern, pictures, &given, dest.as_deref(), ending))
    }

    /// The preview and whether the button works, as the dialog says now.
    fn show(&self) {
        for r in self.rows.borrow_mut().drain(..) {
            self.preview.remove(&r);
        }
        let pattern = self.pattern.text();
        let bad_pattern = names::check(&pattern).err().filter(|_| !pattern.is_empty());
        set_error(&self.pattern, bad_pattern.is_some());
        set_error(&self.date, self.given().is_err());
        let plan = self.plan();
        self.go.set_sensitive(plan.as_ref().is_some_and(|p| !p.is_empty()));
        let description = if let Some(bad) = bad_pattern {
            t!("names.unknown", token = bad)
        } else if self.given().is_err() {
            t!("names.bad_date")
        } else if self.folder.borrow().is_none() && !matches!(self.job, Job::Rename(_)) {
            t!("names.choose_folder_first")
        } else if self.pictures.borrow().is_none() {
            t!("names.reading")
        } else {
            let n = self.pictures.borrow().as_ref().map_or(0, Vec::len);
            let mut s = tn!("names.count", n);
            if self.known.get() > 0 {
                s = t!("names.and_known", text = s, more = tn!("names.known", self.known.get()));
            }
            s
        };
        self.preview.set_description(Some(&description));
        let Some(plan) = plan else { return };
        let base = |p: &Path| -> String {
            match &self.job {
                Job::Rename(_) => name_of(p),
                Job::Export(_) => self
                    .folder
                    .borrow()
                    .as_ref()
                    .and_then(|d| p.strip_prefix(d).ok())
                    .map_or_else(|| name_of(p), |r| r.display().to_string()),
                Job::Import => self
                    .roots
                    .get(self.into.selected() as usize)
                    .and_then(|d| p.strip_prefix(d).ok())
                    .map_or_else(|| name_of(p), |r| r.display().to_string()),
            }
        };
        const SHOWN: usize = 30;
        let mut rows = self.rows.borrow_mut();
        for (from, to) in plan.iter().take(SHOWN) {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&name_of(from)))
                .subtitle(glib::markup_escape_text(&base(to)))
                .build();
            row.add_css_class("property");
            self.preview.add(&row);
            rows.push(row.upcast());
        }
        if plan.len() > SHOWN {
            let more = adw::ActionRow::builder().title(tn!("names.more", plan.len() - SHOWN)).build();
            self.preview.add(&more);
            rows.push(more.upcast());
        }
    }
}

fn set_error(row: &adw::EntryRow, on: bool) {
    if on {
        row.add_css_class("error");
    } else {
        row.remove_css_class("error");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_dates() {
        let d = |y, mo, da, h, mi| glib::DateTime::from_local(y, mo, da, h, mi, 0.0).unwrap().to_unix();
        assert_eq!(parse_date("2024-05-01"), Some(d(2024, 5, 1, 12, 0)));
        assert_eq!(parse_date(" 2024-05-01 14:03 "), Some(d(2024, 5, 1, 14, 3)));
        assert_eq!(parse_date("2024-13-01"), None);
        assert_eq!(parse_date("yesterday"), None);
    }

    /// No room for all of it on the disk, a little or a lot short: an error, and no broken file.
    /// (In a process of its own: what the limit is on is all its files.)
    #[test]
    fn an_export_without_room_fails_whole() {
        let d = crate::testutil::TempDir::new("export-room");
        let (from, to) = (d.path().join("a.png"), d.path().join("out/a.jpg"));
        let pixel = |x: u32, y: u32| image::Rgb([(x * y) as u8, (x ^ y) as u8, (x + y) as u8]);
        let picture = image::RgbImage::from_fn(300, 200, pixel);
        if let Some(limit) = std::env::var_os("SNAPS_TEST_LIMIT") {
            let bytes: libc::rlim_t = limit.to_str().unwrap().parse().unwrap();
            let limit = libc::rlimit { rlim_cur: bytes, rlim_max: bytes };
            picture.save(&from).unwrap();
            // SAFETY: two plain calls; writing too much is then an error, not a signal.
            unsafe {
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
            }
            let done = export_one(&from, &to, 1280);
            let left = std::fs::read_dir(to.parent().unwrap()).unwrap().count();
            assert_eq!((done.is_ok(), left), if bytes > 1_000_000 { (true, 1) } else { (false, 0) });
            return;
        }
        picture.save(&from).unwrap();
        export_one(&from, &to, 1280).unwrap();
        let whole = std::fs::metadata(&to).unwrap().len();
        for limit in [10_000_000, whole - 1000, whole / 2] {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "organise::naming::tests::an_export_without_room_fails_whole"])
                .env("SNAPS_TEST_LIMIT", limit.to_string())
                .output()
                .unwrap();
            assert!(out.status.success(), "{limit}: {}", String::from_utf8_lossy(&out.stderr));
        }
    }

    #[test]
    fn finds_pictures_under() {
        let d = crate::testutil::TempDir::new("under");
        std::fs::create_dir_all(d.path().join("DCIM/100CANON")).unwrap();
        std::fs::create_dir_all(d.path().join(".thumbs")).unwrap();
        for n in ["DCIM/100CANON/IMG_2.JPG", "DCIM/100CANON/IMG_1.JPG", ".thumbs/t.jpg", "notes.txt", "a.png"]
        {
            std::fs::write(d.path().join(n), b"x").unwrap();
        }
        let found: Vec<String> = pictures_under(d.path())
            .iter()
            .map(|p| p.strip_prefix(d.path()).unwrap().display().to_string())
            .collect();
        assert_eq!(found, ["DCIM/100CANON/IMG_1.JPG", "DCIM/100CANON/IMG_2.JPG", "a.png"]);
    }
}
