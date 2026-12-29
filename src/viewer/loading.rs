//! Loads pictures off the main thread and puts them on screen. The picture shown is read first, then
//! its neighbours, one at a time. They are kept only as large as the screen shows them
//! (`fitted_texture`), which takes a fraction of the memory and shows at once. All the pixels of the
//! shown one are read again when it is zoomed, or when it has been on screen for a moment.

use image::RgbaImage;

use super::*;
use crate::fitted::{Pixels, screen_size};
use apertiph_core::edits::Edits;
use apertiph_core::library::SavedEdits;

/// Draws the picture's quick edits on it. Gives the picture, whether it has edits, and what to tell the
/// user about them. Edits that can't be read or don't fit are left out, and the user is told. Edits
/// that can't be drawn are an error.
fn apply_edits(
    mut decoded: decode::DecodedPicture,
    saved_edits: Result<Option<SavedEdits>, String>,
    path: &Path,
) -> Result<(decode::DecodedPicture, bool, Option<String>), String> {
    let not_shown_note = |e: String| t!("edit.not_shown", error = e);
    let saved_edits = match saved_edits {
        Ok(Some(saved_edits)) => saved_edits,
        Ok(None) => return Ok((decoded, false, None)),
        Err(e) => return Ok((decoded, false, Some(not_shown_note(e)))),
    };
    if decoded.is_long_animation {
        return Ok((decoded, false, None));
    }
    let [frame] = &mut decoded.frames[..] else { return Ok((decoded, false, None)) };
    let edits = match Edits::from_saved(&saved_edits, frame.image.dimensions()) {
        Ok(edits) => edits,
        Err(e) => return Ok((decoded, false, Some(not_shown_note(e.to_string())))),
    };
    frame.image = edits.draw_on(std::mem::take(&mut frame.image)).map_err(|e| e.to_string())?;
    let has_file_changed = !saved_edits.were_made_on(&library::whole_file_fingerprint(path));
    Ok((decoded, true, has_file_changed.then(|| t!("edit.file_changed"))))
}

/// How long a picture is on screen before all its pixels are read, so that it can be zoomed at once.
const READ_EVERY_PIXEL_DELAY: Duration = Duration::from_millis(600);
/// How many pictures are read at the same time while stepping quickly: more would only take memory.
const MAX_READS_AT_ONCE: usize = 3;
/// A part of a picture that a worker thread has read.
enum ReadPart {
    /// Its frames, with all their pixels, and what goes with them.
    Frames {
        frames: Vec<(gdk::Texture, u32)>,
        /// A long animation: the rest of its frames is read while it plays.
        is_long_animation: bool,
        size: (u32, u32),
        format: Option<&'static str>,
        info: PictureInfo,
        turns: Turns,
        stamp: FileStamp,
        /// Whether it is shown with its quick edits, and what to tell the user about them.
        has_edits: bool,
        edits_note: Option<String>,
        /// Its file has been turned since its edits were read: they may be in the wrong place on it.
        is_turned_since_edits: bool,
    },
    /// The smaller picture for the fitted view.
    Fitted(Option<gdk::Texture>),
    Failed(String, PictureInfo),
}

impl Viewer {
    /// Pictures worth keeping decoded: the one shown, then its neighbours, first the one in the direction
    /// of the last step.
    pub(super) fn wanted_paths(&self) -> Vec<PathBuf> {
        let files = self.files.borrow();
        let current_index = self.current_index.get();
        let (previous, next) = (current_index.checked_sub(1), Some(current_index + 1));
        let (first_neighbour, second_neighbour) =
            if self.last_step_direction.get() < 0 { (previous, next) } else { (next, previous) };
        [Some(current_index), first_neighbour, second_neighbour]
            .into_iter()
            .flatten()
            .filter_map(|index| files.get(index).cloned())
            .collect()
    }

    /// Frees what isn't wanted any more: other pictures, and the full-size pixels of the neighbours.
    pub(super) fn tidy_cache(&self) {
        let wanted_paths = self.wanted_paths();
        let mut cache = self.cache.borrow_mut();
        cache.retain(|path, _| wanted_paths.contains(path));
        for (_, entry) in cache.iter_mut().filter(|(path, _)| Some(*path) != wanted_paths.first()) {
            if let CacheEntry::Ready(picture) = entry {
                if picture.fitted_texture.is_some() && !picture.frames.is_empty() {
                    *picture = Rc::new(LoadedPicture { frames: vec![], ..LoadedPicture::clone(picture) });
                }
            }
        }
    }

    /// Reads the wanted pictures that are missing: the shown one at once, then one neighbour at a time.
    /// While the user steps, the next picture is read at the same time as the shown one, to keep up.
    pub(super) fn load_next(self: &Rc<Self>) {
        let wanted_paths = self.wanted_paths();
        let loading_count = self.load_numbers.borrow().len();
        let is_missing = |path: &PathBuf| !self.cache.borrow().contains_key(path);
        let is_loading = |path: &PathBuf| self.load_numbers.borrow().contains_key(path);
        let Some(current_path) = wanted_paths.first() else { return };
        if is_missing(current_path) {
            if !is_loading(current_path) && loading_count < MAX_READS_AT_ONCE {
                self.load(current_path.clone(), None);
            }
            if self.last_step_direction.get() == 0 {
                return; // Just opened: the picture comes sooner if only it is read.
            }
        }
        if let Some(next_path) = wanted_paths.get(1).filter(|path| is_missing(path) && !is_loading(path)) {
            if self.load_numbers.borrow().len() < 2 {
                self.load(next_path.clone(), None);
            }
        }
        if is_missing(current_path) || !self.load_numbers.borrow().is_empty() {
            return;
        }
        if let Some(next_path) = wanted_paths.iter().find(|path| is_missing(path)) {
            self.load(next_path.clone(), None);
        } else if self.needs_every_pixel() {
            let quarter_turns = self.loaded_picture(current_path).map(|picture| picture.turns.quarter_turns);
            self.load(current_path.clone(), quarter_turns);
        }
    }

    /// Whether only the smaller picture is kept of the shown one, while all its pixels are needed: it is
    /// zoomed, or has been on screen for a moment.
    fn needs_every_pixel(&self) -> bool {
        let Some(path) = self.current_path() else { return false };
        let is_only_fitted = matches!(self.cache.borrow().get(&path), Some(CacheEntry::Ready(picture)) if picture.frames.is_empty());
        is_only_fitted
            && (self.is_zoomed()
                || !self.canvas.has_enough_pixels()
                || self.looked_at_showing_id.get() == self.showing_id.get())
    }

    /// The picture, if it has been read.
    pub(super) fn loaded_picture(&self, path: &Path) -> Option<Rc<LoadedPicture>> {
        match self.cache.borrow().get(path) {
            Some(CacheEntry::Ready(picture)) => Some(picture.clone()),
            _ => None,
        }
    }

    /// Forgets a picture whose file has been turned since it was read, or is being turned.
    pub(super) fn forget_if_turned(&self, path: &Path) {
        if self
            .loaded_picture(path)
            .is_some_and(|picture| self.organiser.turn_log.turns_now(path) != Some(picture.turns))
        {
            self.cache.borrow_mut().remove(path);
        }
    }

    /// Reads the shown picture again: its file has changed. What is on screen stays until then.
    fn reload_current_picture(self: &Rc<Self>, path: &Path) {
        self.cache.borrow_mut().remove(path);
        self.load_numbers.borrow_mut().remove(path);
        self.on_screen_showing_id.set(0);
        self.load_next();
    }

    /// Reads a picture. `match_quarter_turns` is given to read all the pixels of the shown one: it says how
    /// far the file had been turned when its smaller picture was read. The new one is turned to match.
    fn load(self: &Rc<Self>, path: PathBuf, quarter_turns_to_match: Option<u32>) {
        let load_number = self.last_load_number.get() + 1;
        self.last_load_number.set(load_number);
        self.load_numbers.borrow_mut().insert(path.clone(), load_number);
        if let Ok(None) = library::edits_of(&self.conn, &path) {
            return self.start_reading(path, quarter_turns_to_match, load_number, Ok(None));
        }
        // Edits are turned a moment after their file.
        let (weak, edited_path) = (Rc::downgrade(self), path.clone());
        self.organiser.when_not_busy(&path, move || {
            if let Some(viewer) = weak
                .upgrade()
                .filter(|viewer| viewer.load_numbers.borrow().get(&edited_path) == Some(&load_number))
            {
                let saved_edits = library::edits_of(&viewer.conn, &edited_path).map_err(|e| e.to_string());
                viewer.start_reading(edited_path, quarter_turns_to_match, load_number, saved_edits);
            }
        });
    }

    fn start_reading(
        self: &Rc<Self>,
        path: PathBuf,
        quarter_turns_to_match: Option<u32>,
        load_number: u64,
        saved_edits: Result<Option<SavedEdits>, String>,
    ) {
        let turns_at_edits =
            matches!(saved_edits, Ok(Some(_))).then(|| self.organiser.turn_log.turns_now(&path)).flatten();
        let (part_sender, part_receiver) = async_channel::bounded(2);
        let (read_path, screen_size) = (path.clone(), screen_size());
        let turn_log = self.organiser.turn_log.clone();
        gio::spawn_blocking(move || {
            send_picture_parts(
                &read_path,
                quarter_turns_to_match,
                saved_edits,
                turns_at_edits,
                screen_size,
                &turn_log,
                &part_sender,
            )
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            // The frames come first, then the smaller picture. Whether the frames are kept then depends
            // on whether this is still the shown picture.
            while let Ok(part) = part_receiver.recv().await {
                let Some(viewer) = weak.upgrade() else { return };
                if viewer.load_numbers.borrow().get(&path) != Some(&load_number) {
                    return; // The viewer was left meanwhile, or the picture is read again.
                }
                viewer.add_read_part(&path, part, quarter_turns_to_match);
            }
            let Some(viewer) = weak.upgrade() else { return };
            if viewer.load_numbers.borrow().get(&path) != Some(&load_number) {
                return;
            }
            viewer.load_numbers.borrow_mut().remove(&path);
            // Nothing was sent: the reading thread panicked.
            if viewer.wanted_paths().contains(&path) && !viewer.cache.borrow().contains_key(&path) {
                viewer.add_read_part(
                    &path,
                    ReadPart::Failed(t!("viewer.decoder_stopped"), PictureInfo::default()),
                    None,
                );
            }
            viewer.load_next();
        });
    }

    /// Puts a part that has been read into the cache, and on screen if it is the shown picture's.
    fn add_read_part(self: &Rc<Self>, path: &Path, part: ReadPart, quarter_turns_to_match: Option<u32>) {
        let is_current = self.current_path().as_deref() == Some(path);
        if !is_current && !self.wanted_paths().iter().any(|wanted_path| wanted_path == path) {
            return;
        }
        let entry = match part {
            ReadPart::Frames { is_turned_since_edits: true, .. } => {
                self.load_numbers.borrow_mut().remove(path);
                return self.load_next();
            }
            ReadPart::Frames { frames, size, turns, stamp, .. } if quarter_turns_to_match.is_some() => {
                let (true, Some(fitted_picture)) = (is_current, self.loaded_picture(path)) else { return };
                // Another program has changed the file since: read all of it again.
                if size != fitted_picture.size
                    || turns == fitted_picture.turns && stamp != fitted_picture.stamp
                {
                    return self.reload_current_picture(path);
                }
                CacheEntry::Ready(Rc::new(LoadedPicture { frames, ..LoadedPicture::clone(&fitted_picture) }))
            }
            ReadPart::Frames {
                frames,
                is_long_animation,
                size,
                format,
                mut info,
                turns,
                stamp,
                has_edits,
                edits_note,
                ..
            } => {
                // Its file has been turned since it was read, or is being turned: read it once more.
                let is_turning_file = is_current && self.is_turning_file();
                if is_turning_file || self.organiser.turn_log.turns_now(path) != Some(turns) {
                    self.load_numbers.borrow_mut().remove(path);
                    if !is_turning_file {
                        self.load_next();
                    }
                    return;
                }
                info.insert_after("size", "dimensions", format!("{} × {}", size.0, size.1));
                if let Some(format) = format {
                    info.insert_after("dimensions", "format", format);
                }
                if frames.len() > 1 {
                    info.insert_after("format", "frames", frames.len().to_string());
                }
                CacheEntry::Ready(Rc::new(LoadedPicture {
                    frames,
                    is_long_animation,
                    fitted_texture: None,
                    size,
                    info,
                    turns,
                    stamp,
                    has_edits,
                    edits_note: RefCell::new(edits_note),
                }))
            }
            ReadPart::Fitted(fitted_texture) => {
                let Some(picture) = self.loaded_picture(path) else { return };
                CacheEntry::Ready(Rc::new(LoadedPicture { fitted_texture, ..LoadedPicture::clone(&picture) }))
            }
            ReadPart::Failed(e, info) => CacheEntry::Failed(e, info),
        };
        self.cache.borrow_mut().insert(path.to_path_buf(), entry);
        self.tidy_cache();
        if !is_current {
            return;
        }
        if self.on_screen_showing_id.get() != self.showing_id.get() {
            self.reset_file_turns();
            self.display_picture(path);
        } else {
            self.show_every_pixel();
        }
    }

    /// Gives the canvas the picture with all its pixels, if the view needs them (it is zoomed, or on a
    /// larger screen than when it was read). If they aren't there, they are read.
    pub(super) fn show_every_pixel(self: &Rc<Self>) {
        if self.canvas.has_every_pixel() || !self.is_zoomed() && self.canvas.has_enough_pixels() {
            return;
        }
        let Some(path) = self.current_path() else { return };
        let frame = match self.cache.borrow().get(&path) {
            Some(CacheEntry::Ready(picture)) => picture.frames.first().map(|frame| frame.0.clone()),
            _ => return,
        };
        match frame {
            Some(texture) => self.canvas.set_texture(Some(&texture)),
            None => self.load_next(),
        }
    }

    /// The view has grown, perhaps onto a larger screen: keeps the picture sharp. (This may be called in
    /// the middle of the layout, so it is done afterwards.)
    pub(super) fn show_enough_pixels_soon(self: &Rc<Self>) {
        if self.canvas.has_enough_pixels() {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(viewer) = weak.upgrade() {
                viewer.show_every_pixel();
            }
        });
    }

    /// Reads all the pixels of the shown picture once it has been on screen for a moment, ready for
    /// zooming (not in a slideshow, which steps on by itself).
    fn read_every_pixel_soon(self: &Rc<Self>) {
        let (weak, showing_id) = (Rc::downgrade(self), self.showing_id.get());
        glib::timeout_add_local_once(READ_EVERY_PIXEL_DELAY, move || {
            let Some(viewer) = weak.upgrade().filter(|viewer| viewer.showing_id.get() == showing_id) else {
                return;
            };
            if !viewer.is_slideshow_on() {
                viewer.looked_at_showing_id.set(showing_id);
                viewer.load_next();
            }
        });
    }

    pub(super) fn display_picture(self: &Rc<Self>, path: &Path) {
        let cache = self.cache.borrow();
        let Some(entry) = cache.get(path) else { return };
        match entry {
            CacheEntry::Ready(picture) => {
                let picture = picture.clone();
                drop(cache);
                self.on_screen_showing_id.set(self.showing_id.get());
                if let Some(requested_at) = self.show_requested_at.take() {
                    glib::g_debug!("apertiph", "on screen after {} ms", requested_at.elapsed().as_millis());
                }
                match (&picture.fitted_texture, picture.frames.first()) {
                    (Some(fitted_texture), _) => self.canvas.set_fitted_texture(fitted_texture, picture.size),
                    (None, frame) => self.canvas.set_texture(frame.map(|frame| &frame.0)),
                }
                self.begin_animation(&picture, path);
                self.read_every_pixel_soon();
                if let Some(dimensions) = picture.info.get("dimensions") {
                    let is_animated = picture.is_animated();
                    let description = if is_animated {
                        t!("animation.described", size = dimensions)
                    } else {
                        dimensions.to_string()
                    };
                    self.canvas.update_property(&[gtk::accessible::Property::Description(&description)]);
                }
                // The focus stays where it is (a button of the bar, a menu, the info panel). The picture
                // takes it only when just opened, or from what it replaces (the spinner, the error page).
                let had_focus = self.is_focus_in_stack();
                self.stack.set_visible_child_name("picture");
                self.set_picture_actions_enabled(true);
                let takes_focus = had_focus || self.wants_focus.get() || !self.is_focus_on_screen();
                if takes_focus && !self.canvas.has_focus() && !self.canvas.grab_focus() {
                    // Try again when the picture is on screen (a widget that isn't shown can't take it).
                    let canvas = self.canvas.clone();
                    let wants_focus = self.wants_focus.clone();
                    glib::idle_add_local_once(move || {
                        if canvas.grab_focus() {
                            wants_focus.set(false);
                        }
                    });
                }
                if self.canvas.has_focus() {
                    self.wants_focus.set(false);
                }
                self.update_info_panel(Some(&picture.info));
                self.show_list_position(picture.has_edits);
                if let Some(edits_note) = picture.edits_note.take() {
                    self.organiser.tell_user(&edits_note);
                }
                self.update_zoom_label();
            }
            CacheEntry::Failed(e, info) => {
                let (e, info) = (e.clone(), info.clone());
                drop(cache);
                self.on_screen_showing_id.set(self.showing_id.get());
                self.canvas.set_texture(None);
                self.explain_error(&t!("viewer.cant_show"), &e);
                self.update_info_panel(Some(&info));
            }
        }
    }
}

/// The file's date and size now (see `FileStamp`).
fn stamp_of(path: &Path) -> FileStamp {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

/// Reads a picture and sends its parts (see `ReadPart`), on a worker thread. `match_quarter_turns`: see
/// `load`. `turns_at_edits`: the turns its file had had when `saved_edits` was read.
fn send_picture_parts(
    path: &Path,
    quarter_turns_to_match: Option<u32>,
    saved_edits: Result<Option<SavedEdits>, String>,
    turns_at_edits: Option<Turns>,
    screen_size: (u32, u32),
    turn_log: &TurnLog,
    part_sender: &async_channel::Sender<ReadPart>,
) {
    let started_at = Instant::now();
    let ((stamp, decoded, mut info), turns) =
        turn_log.read_between_turns(path, || (stamp_of(path), decode::decode(path), info::read(path)));
    let is_turned_since_edits = turns_at_edits.is_some_and(|turns_before| turns_before != turns);
    let (mut decoded, has_edits, edits_note) =
        match decoded.and_then(|decoded| apply_edits(decoded, saved_edits, path)) {
            Ok(with_edits) => with_edits,
            Err(e) => return drop(part_sender.send_blocking(ReadPart::Failed(e, std::mem::take(&mut info)))),
        };
    if let (Some(quarter_turns_to_match), [frame]) = (quarter_turns_to_match, &mut decoded.frames[..]) {
        turn_back(&mut frame.image, turns.quarter_turns + 4 - quarter_turns_to_match);
    }
    let (size, format, is_long_animation) = (decoded.size(), decoded.format, decoded.is_long_animation);
    glib::g_debug!("apertiph", "decoded {} in {} ms", path.display(), started_at.elapsed().as_millis());
    let frames: Vec<_> =
        decoded.frames.into_iter().map(|frame| (Pixels::from(frame.image), frame.delay_ms)).collect();
    let pixels_to_fit = if quarter_turns_to_match.is_none() && frames.len() == 1 && !is_long_animation {
        Some(frames[0].0.clone())
    } else {
        None
    };
    let frames = frames.iter().map(|(pixels, delay_ms)| (pixels.texture(), *delay_ms)).collect();
    if part_sender
        .send_blocking(ReadPart::Frames {
            frames,
            is_long_animation,
            size,
            format,
            info,
            turns,
            stamp,
            has_edits,
            edits_note,
            is_turned_since_edits,
        })
        .is_err()
    {
        return;
    }
    if let Some(fitted_pixels) = pixels_to_fit.and_then(|pixels| pixels.make_fitted(screen_size)) {
        let _ = part_sender.send_blocking(ReadPart::Fitted(Some(fitted_pixels.texture())));
        glib::g_debug!("apertiph", "fitted {} after {} ms", path.display(), started_at.elapsed().as_millis());
    }
}

/// Turns the image counterclockwise by `quarter_turns`.
fn turn_back(image: &mut RgbaImage, quarter_turns: u32) {
    use image::imageops::{rotate90, rotate180_in_place, rotate270};
    match quarter_turns % 4 {
        1 => *image = rotate270(image),
        2 => rotate180_in_place(image),
        3 => *image = rotate90(image),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    /// A picture is read, and its file is turned before the main thread gets it: it is read once more, and
    /// is never shown as it was.
    #[test]
    fn window_viewer_a_picture_turned_since_it_was_read_is_read_again() {
        use crate::testutil::{TempDir, in_a_window};
        let folder = TempDir::new("loading");
        in_a_window(async move |app| {
            let (viewer, files) = crate::viewer::window_tests::open_viewer(app, folder.path(), 1).await;
            let path = &files[0];
            let turns = viewer.organiser.turn_log.turn_and_log(path, 1, || Ok::<_, ()>(())).1;
            viewer.cache.borrow_mut().clear();
            let frames_part = |turns, is_turned_since_edits| ReadPart::Frames {
                frames: vec![(Pixels::from(RgbaImage::new(30, 20)).texture(), 0)],
                is_long_animation: false,
                size: (30, 20),
                format: None,
                info: PictureInfo::default(),
                turns,
                stamp: stamp_of(path),
                has_edits: false,
                edits_note: None,
                is_turned_since_edits,
            };
            viewer.add_read_part(path, frames_part(Turns::default(), false), None);
            assert!(viewer.loaded_picture(path).is_none(), "as it was before the turn");
            assert!(viewer.load_numbers.borrow().contains_key(path), "it is read again");
            viewer.add_read_part(path, frames_part(turns, true), None);
            assert!(viewer.loaded_picture(path).is_none(), "its edits are from before the turn");
            assert!(viewer.load_numbers.borrow().contains_key(path), "it is read again");
            viewer.add_read_part(path, frames_part(turns, false), None);
            assert_eq!(viewer.loaded_picture(path).map(|picture| picture.turns), Some(turns));
        });
    }

    #[test]
    fn turned_back_is_as_before() {
        let image = RgbaImage::from_fn(3, 2, |x, y| Rgba([x as u8, y as u8, 0, 255]));
        for quarter_turns in 0..4 {
            let mut turned = image.clone();
            for _ in 0..quarter_turns {
                turned = image::imageops::rotate90(&turned);
            }
            turn_back(&mut turned, quarter_turns);
            assert_eq!(turned, image, "{quarter_turns} turns");
        }
    }
}
