//! Loading pictures off the main thread and putting them on screen. The picture shown is read
//! first, then its neighbours, one at a time: they are kept only as large as the screen shows them
//! (`fitted`), which takes a fraction of the memory, and shows at once. The shown one's every pixel
//! is read again when it is zoomed, or has been looked at for a moment.

use image::{ImageBuffer, Rgba, RgbaImage};

use super::*;
use crate::edits::Edits;
use crate::library::SavedEdits;

/// The picture with its quick edits, if it has any; whether it does, and what to say about them.
/// Edits that can't be read or don't fit are left out, and that is said; ones that can't be drawn
/// are an error.
fn with_edits(
    mut d: decode::Decoded,
    saved: Result<Option<SavedEdits>, String>,
    path: &Path,
) -> Result<(decode::Decoded, bool, Option<String>), String> {
    let not_shown = |e: String| t!("edit.not_shown", error = e);
    let saved = match saved {
        Ok(Some(s)) => s,
        Ok(None) => return Ok((d, false, None)),
        Err(e) => return Ok((d, false, Some(not_shown(e)))),
    };
    let [frame] = &mut d.frames[..] else { return Ok((d, false, None)) };
    let edits = match Edits::read(&saved, frame.image.dimensions()) {
        Ok(e) => e,
        Err(e) => return Ok((d, false, Some(not_shown(e.to_string())))),
    };
    frame.image = edits.draw(std::mem::take(&mut frame.image)).map_err(|e| e.to_string())?;
    let changed = library::fingerprint_now(path) != saved.fingerprint;
    Ok((d, true, changed.then(|| t!("edit.file_changed"))))
}

/// How long a picture is looked at before its every pixel is read, for zooming at once.
const LOOKED_AT_FOR: Duration = Duration::from_millis(600);
/// Pictures read at the same time while stepping quickly: more would only take memory.
const READ_AT_ONCE: usize = 3;
/// A picture is kept smaller only if that saves enough: to under this part of its width.
const WORTH_FITTING: f64 = 0.75;

/// What a worker thread has read of a picture's file.
enum Read {
    /// Its frames; for a still picture also what its smaller one is to be made of.
    Whole {
        frames: Vec<(gdk::Texture, u32)>,
        size: (u32, u32),
        format: Option<&'static str>,
        info: Info,
        turns: Turns,
        stamp: Stamp,
        /// Shown with its quick edits, and what to say about them.
        edited: bool,
        note: Option<String>,
        /// Its file has been turned since its edits were read: they may lie wrong on it.
        is_turned_since_edits: bool,
    },
    /// The smaller one for the fitted view.
    Fitted(Option<gdk::Texture>),
    Failed(String, Info),
}

impl Viewer {
    /// Pictures worth keeping decoded: the one shown, then its neighbours, the way one steps first.
    pub(super) fn wanted(&self) -> Vec<PathBuf> {
        let files = self.files.borrow();
        let i = self.index.get();
        let (before, after) = (i.checked_sub(1), Some(i + 1));
        let (first, then) = if self.last_step.get() < 0 { (before, after) } else { (after, before) };
        [Some(i), first, then].into_iter().flatten().filter_map(|j| files.get(j).cloned()).collect()
    }

    /// Lets go of what isn't wanted any more: other pictures, and the neighbours' every pixel.
    pub(super) fn tidy_cache(&self) {
        let wanted = self.wanted();
        let mut cache = self.cache.borrow_mut();
        cache.retain(|k, _| wanted.contains(k));
        for (_, entry) in cache.iter_mut().filter(|(k, _)| Some(*k) != wanted.first()) {
            if let Entry::Ready(l) = entry {
                if l.fitted.is_some() && !l.frames.is_empty() {
                    *l = Rc::new(Loaded { frames: vec![], ..Loaded::clone(l) });
                }
            }
        }
    }

    /// Reads what is wanted and not there: the shown picture at once; when it is there, one
    /// neighbour at a time. While one steps, the next is read alongside, to keep up.
    pub(super) fn load_next(self: &Rc<Self>) {
        let wanted = self.wanted();
        let running = self.loading.borrow().len();
        let is_missing = |p: &PathBuf| !self.cache.borrow().contains_key(p);
        let is_loading = |p: &PathBuf| self.loading.borrow().contains_key(p);
        let Some(current) = wanted.first() else { return };
        if is_missing(current) {
            if !is_loading(current) && running < READ_AT_ONCE {
                self.load(current.clone(), None);
            }
            if self.last_step.get() == 0 {
                return; // Just opened: that one alone comes sooner.
            }
        }
        if let Some(next) = wanted.get(1).filter(|p| is_missing(p) && !is_loading(p)) {
            if self.loading.borrow().len() < 2 {
                self.load(next.clone(), None);
            }
        }
        if is_missing(current) || !self.loading.borrow().is_empty() {
            return;
        }
        if let Some(next) = wanted.iter().find(|p| is_missing(p)) {
            self.load(next.clone(), None);
        } else if self.wants_every_pixel() {
            let quarters = self.ready(current).map(|l| l.turns.quarters);
            self.load(current.clone(), quarters);
        }
    }

    /// The shown picture is there only as large as the fitted view needs it, and is zoomed or
    /// looked at.
    fn wants_every_pixel(&self) -> bool {
        let Some(path) = self.current() else { return false };
        let is_only_fitted =
            matches!(self.cache.borrow().get(&path), Some(Entry::Ready(l)) if l.frames.is_empty());
        is_only_fitted
            && (self.zoomed() || !self.canvas.has_enough_pixels() || self.looked_at.get() == self.shown.get())
    }

    /// A picture that has been read.
    pub(super) fn ready(&self, path: &Path) -> Option<Rc<Loaded>> {
        match self.cache.borrow().get(path) {
            Some(Entry::Ready(l)) => Some(l.clone()),
            _ => None,
        }
    }

    /// Lets go of a picture whose file has been turned since it was read, or is being turned.
    pub(super) fn forget_if_turned(&self, path: &Path) {
        if self.ready(path).is_some_and(|l| self.organiser.turn_log.now(path) != Some(l.turns)) {
            self.cache.borrow_mut().remove(path);
        }
    }

    /// The shown picture isn't as its file is any more: it is read anew, and what is on screen
    /// stays until then.
    fn read_again(self: &Rc<Self>, path: &Path) {
        self.cache.borrow_mut().remove(path);
        self.loading.borrow_mut().remove(path);
        self.displayed.set(0);
        self.load_next();
    }

    /// Reads a picture. `like`: the shown one again, every pixel; it comes as its smaller one is,
    /// which was read when the file had been turned that far.
    fn load(self: &Rc<Self>, path: PathBuf, like: Option<u32>) {
        let number = self.reads.get() + 1;
        self.reads.set(number);
        self.loading.borrow_mut().insert(path.clone(), number);
        if let Ok(None) = library::edits(&self.conn, &path) {
            return self.start_reading(path, like, number, Ok(None));
        }
        // Edits turn a moment after the file does.
        let (weak, p) = (Rc::downgrade(self), path.clone());
        self.organiser.when_turned(&path, move || {
            if let Some(v) = weak.upgrade().filter(|v| v.loading.borrow().get(&p) == Some(&number)) {
                let saved = library::edits(&v.conn, &p).map_err(|e| e.to_string());
                v.start_reading(p, like, number, saved);
            }
        });
    }

    fn start_reading(
        self: &Rc<Self>,
        path: PathBuf,
        like: Option<u32>,
        number: u64,
        saved: Result<Option<SavedEdits>, String>,
    ) {
        let edits_turns = matches!(saved, Ok(Some(_))).then(|| self.organiser.turn_log.now(&path)).flatten();
        let (tell, told) = async_channel::bounded(2);
        let (p, screen) = (path.clone(), screen_size());
        let log = self.organiser.turn_log.clone();
        gio::spawn_blocking(move || read(&p, like, saved, edits_turns, screen, &log, &tell));
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            // The frames until the smaller one is there too: whether they are kept depends on
            // whether it is the shown picture then.
            while let Ok(part) = told.recv().await {
                let Some(v) = weak.upgrade() else { return };
                if v.loading.borrow().get(&path) != Some(&number) {
                    return; // The viewer was left meanwhile, or the picture is read again.
                }
                v.loaded(&path, part, like);
            }
            let Some(v) = weak.upgrade() else { return };
            if v.loading.borrow().get(&path) != Some(&number) {
                return;
            }
            v.loading.borrow_mut().remove(&path);
            // Nothing told: the reading stopped by a fault of its own.
            if v.wanted().contains(&path) && !v.cache.borrow().contains_key(&path) {
                v.loaded(&path, Read::Failed(t!("viewer.decoder_stopped"), Info::default()), None);
            }
            v.load_next();
        });
    }

    /// A part of a picture has been read.
    fn loaded(self: &Rc<Self>, path: &Path, part: Read, like: Option<u32>) {
        let is_current = self.current().as_deref() == Some(path);
        if !is_current && !self.wanted().iter().any(|p| p == path) {
            return;
        }
        let entry = match part {
            Read::Whole { is_turned_since_edits: true, .. } => {
                self.loading.borrow_mut().remove(path);
                return self.load_next();
            }
            Read::Whole { frames, size, turns, stamp, .. } if like.is_some() => {
                let (true, Some(before)) = (is_current, self.ready(path)) else { return };
                // Another program changed the file since: it is another picture now.
                if size != before.size || turns == before.turns && stamp != before.stamp {
                    return self.read_again(path);
                }
                Entry::Ready(Rc::new(Loaded { frames, ..Loaded::clone(&before) }))
            }
            Read::Whole { frames, size, format, mut info, turns, stamp, edited, note, .. } => {
                // Its file has been turned since it was read, or is being turned: once more.
                let is_turning = is_current && self.is_turning_file();
                if is_turning || self.organiser.turn_log.now(path) != Some(turns) {
                    self.loading.borrow_mut().remove(path);
                    if !is_turning {
                        self.load_next();
                    }
                    return;
                }
                info.insert_after("size", "dimensions", format!("{} × {}", size.0, size.1));
                if let Some(f) = format {
                    info.insert_after("dimensions", "format", f);
                }
                if frames.len() > 1 {
                    info.insert_after("format", "frames", frames.len().to_string());
                }
                Entry::Ready(Rc::new(Loaded {
                    frames,
                    fitted: None,
                    size,
                    info,
                    turns,
                    stamp,
                    edited,
                    note: RefCell::new(note),
                }))
            }
            Read::Fitted(fitted) => {
                let Some(l) = self.ready(path) else { return };
                Entry::Ready(Rc::new(Loaded { fitted, ..Loaded::clone(&l) }))
            }
            Read::Failed(e, info) => Entry::Failed(e, info),
        };
        self.cache.borrow_mut().insert(path.to_path_buf(), entry);
        self.tidy_cache();
        if !is_current {
            return;
        }
        if self.displayed.get() != self.shown.get() {
            self.starts_unturned();
            self.display(path);
        } else {
            self.show_every_pixel();
        }
    }

    /// The canvas gets the picture with every pixel, if the zoom (or a larger screen than when it was
    /// read) shows them and they are there; else they are read.
    pub(super) fn show_every_pixel(self: &Rc<Self>) {
        if self.canvas.has_every_pixel() || !self.zoomed() && self.canvas.has_enough_pixels() {
            return;
        }
        let Some(path) = self.current() else { return };
        let frame = match self.cache.borrow().get(&path) {
            Some(Entry::Ready(l)) => l.frames.first().map(|f| f.0.clone()),
            _ => return,
        };
        match frame {
            Some(texture) => self.canvas.set_texture(Some(&texture)),
            None => self.load_next(),
        }
    }

    /// The view grew, perhaps onto a larger screen: the picture stays sharp. (Once the layout is
    /// done, which this may be in the middle of.)
    pub(super) fn show_enough_pixels(self: &Rc<Self>) {
        if self.canvas.has_enough_pixels() {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(v) = weak.upgrade() {
                v.show_every_pixel();
            }
        });
    }

    /// The shown picture has been looked at for a moment: its every pixel is read, ready for
    /// zooming (not in a slideshow, which steps on by itself).
    fn read_every_pixel_soon(self: &Rc<Self>) {
        let (weak, shown) = (Rc::downgrade(self), self.shown.get());
        glib::timeout_add_local_once(LOOKED_AT_FOR, move || {
            let Some(v) = weak.upgrade().filter(|v| v.shown.get() == shown) else { return };
            if !v.slideshow_running() {
                v.looked_at.set(shown);
                v.load_next();
            }
        });
    }

    pub(super) fn display(self: &Rc<Self>, path: &Path) {
        let cache = self.cache.borrow();
        let Some(entry) = cache.get(path) else { return };
        match entry {
            Entry::Ready(l) => {
                let l = l.clone();
                drop(cache);
                self.displayed.set(self.shown.get());
                if let Some(since) = self.shown_at.take() {
                    glib::g_debug!("snaps", "on screen after {} ms", since.elapsed().as_millis());
                }
                match (&l.fitted, l.frames.first()) {
                    (Some(small), _) => self.canvas.set_fitted(small, l.size),
                    (None, frame) => self.canvas.set_texture(frame.map(|f| &f.0)),
                }
                self.begin_animation(&l);
                self.read_every_pixel_soon();
                if let Some(dims) = l.info.get("dimensions") {
                    let animated = l.frames.len() > 1;
                    let described =
                        if animated { t!("animation.described", size = dims) } else { dims.to_string() };
                    self.canvas.update_property(&[gtk::accessible::Property::Description(&described)]);
                }
                // The focus stays where it is (a button of the bar, a menu, the info panel): the
                // picture takes it when just opened, and from what the picture replaces.
                let had_focus = self.is_focus_in_stack();
                self.stack.set_visible_child_name("picture");
                self.set_picture_actions(true);
                let takes_focus = had_focus || self.wants_focus.get() || !self.is_focus_on_screen();
                if takes_focus && !self.canvas.has_focus() && !self.canvas.grab_focus() {
                    // Once the picture is on screen (a widget that isn't shown can't take it).
                    let canvas = self.canvas.clone();
                    let wants = self.wants_focus.clone();
                    glib::idle_add_local_once(move || {
                        if canvas.grab_focus() {
                            wants.set(false);
                        }
                    });
                }
                if self.canvas.has_focus() {
                    self.wants_focus.set(false);
                }
                self.set_info(Some(&l.info));
                self.show_count(l.edited);
                if let Some(note) = l.note.take() {
                    self.organiser.tell(&note);
                }
                self.update_zoom_label();
            }
            Entry::Failed(e, info) => {
                let (e, info) = (e.clone(), info.clone());
                drop(cache);
                self.displayed.set(self.shown.get());
                self.canvas.set_texture(None);
                self.explain_error(&t!("viewer.cant_show"), &e);
                self.set_info(Some(&info));
            }
        }
    }
}

/// The file as it is now (see `Stamp`).
fn stamp_of(path: &Path) -> Stamp {
    let about = std::fs::metadata(path).ok()?;
    Some((about.modified().ok()?, about.len()))
}

/// Reads a picture and tells its parts (see `Read`), on a worker thread. `like`: see `load`.
/// `edits_turns`: the turns its file had had when `saved` was read.
fn read(
    path: &Path,
    like: Option<u32>,
    saved: Result<Option<SavedEdits>, String>,
    edits_turns: Option<Turns>,
    screen: (u32, u32),
    log: &TurnLog,
    tell: &async_channel::Sender<Read>,
) {
    let started = Instant::now();
    let ((stamp, decoded, mut info), turns) =
        log.read(path, || (stamp_of(path), decode::decode(path), info::read(path)));
    let is_turned_since_edits = edits_turns.is_some_and(|before| before != turns);
    let (mut decoded, edited, note) = match decoded.and_then(|d| with_edits(d, saved, path)) {
        Ok(read) => read,
        Err(e) => return drop(tell.send_blocking(Read::Failed(e, std::mem::take(&mut info)))),
    };
    if let (Some(like), [frame]) = (like, &mut decoded.frames[..]) {
        turn_back(&mut frame.image, turns.quarters + 4 - like);
    }
    let (size, format) = (decoded.size(), decoded.format);
    glib::g_debug!("snaps", "decoded {} in {} ms", path.display(), started.elapsed().as_millis());
    let frames: Vec<_> = decoded.frames.into_iter().map(|f| (Pixels::from(f.image), f.delay_ms)).collect();
    let still = if like.is_none() && frames.len() == 1 { Some(frames[0].0.clone()) } else { None };
    let frames = frames.iter().map(|(p, delay)| (p.texture(), *delay)).collect();
    if tell
        .send_blocking(Read::Whole {
            frames,
            size,
            format,
            info,
            turns,
            stamp,
            edited,
            note,
            is_turned_since_edits,
        })
        .is_err()
    {
        return;
    }
    if let Some(small) = still.and_then(|p| p.fitted(screen)) {
        let _ = tell.send_blocking(Read::Fitted(Some(small.texture())));
        glib::g_debug!("snaps", "fitted {} after {} ms", path.display(), started.elapsed().as_millis());
    }
}

/// Takes back `turns` quarter turns clockwise.
fn turn_back(image: &mut RgbaImage, turns: u32) {
    use image::imageops::{rotate90, rotate180_in_place, rotate270};
    match turns % 4 {
        1 => *image = rotate270(image),
        2 => rotate180_in_place(image),
        3 => *image = rotate90(image),
        _ => {}
    }
}

/// A picture's pixels, shared by its texture and what a smaller one is made of.
#[derive(Clone)]
struct Pixels {
    bytes: glib::Bytes,
    size: (u32, u32),
}

impl From<RgbaImage> for Pixels {
    fn from(image: RgbaImage) -> Pixels {
        Pixels { size: image.dimensions(), bytes: glib::Bytes::from_owned(image.into_raw()) }
    }
}

impl Pixels {
    fn texture(&self) -> gdk::Texture {
        let (w, h) = self.size;
        let format = gdk::MemoryFormat::R8g8b8a8;
        gdk::MemoryTexture::new(w as i32, h as i32, format, &self.bytes, w as usize * 4).upcast()
    }

    /// As large as a screen of `screen` pixels shows it when it is fitted, turned either way. None
    /// if that saves too little, or for a picture that can be seen through (whose colours the
    /// average of pixels would mix with those of clear ones).
    fn fitted(&self, screen: (u32, u32)) -> Option<Pixels> {
        let (w, h) = self.size;
        let fit = |w: u32, h: u32| zoom::fit_scale(w as f64, h as f64, screen.0 as f64, screen.1 as f64);
        let scale = fit(w, h).max(fit(h, w));
        if scale > WORTH_FITTING || self.bytes.iter().skip(3).step_by(4).any(|&alpha| alpha != 255) {
            return None;
        }
        let side = |len: u32| ((len as f64 * scale).ceil() as u32).max(1);
        let image = ImageBuffer::<Rgba<u8>, &[u8]>::from_raw(w, h, &self.bytes[..])?;
        Some(image::imageops::thumbnail(&image, side(w), side(h)).into())
    }
}

/// The largest of the screens' widths and heights, in their own pixels.
fn screen_size() -> (u32, u32) {
    let monitors = gdk::Display::default().map(|d| d.monitors());
    let sizes = monitors.iter().flat_map(|m| m.iter::<gdk::Monitor>()).flatten().map(|m| {
        let (area, scale) = (m.geometry(), m.scale());
        ((area.width() as f64 * scale).ceil() as u32, (area.height() as f64 * scale).ceil() as u32)
    });
    let largest = sizes.fold((0, 0), |(w, h), (mw, mh)| (w.max(mw), h.max(mh)));
    if largest.0 == 0 || largest.1 == 0 { (3840, 2160) } else { largest }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32, alpha: u8) -> Pixels {
        // Squares of black and white, two pixels wide.
        RgbaImage::from_fn(w, h, |x, y| {
            let v = if (x / 2 + y / 2) % 2 == 0 { 0 } else { 255 };
            Rgba([v, v, v, alpha])
        })
        .into()
    }

    #[test]
    fn fitted_covers_the_screen_either_way_turned() {
        let small = picture(6000, 4000, 255).fitted((2000, 1000)).unwrap();
        // Lying down it is 1500 × 1000 there, standing 667 × 1000.
        assert_eq!(small.size, (1500, 1000));
        // The average of the squares, not one pixel of each.
        assert!(small.bytes.iter().enumerate().all(|(i, &v)| i % 4 == 3 || (120..136).contains(&v)));
    }

    #[test]
    fn fitted_only_when_it_saves_and_is_not_seen_through() {
        assert!(picture(1000, 800, 255).fitted((1000, 800)).is_none());
        assert!(picture(1000, 800, 255).fitted((900, 700)).is_none());
        assert!(picture(6000, 4000, 254).fitted((2000, 1000)).is_none());
    }

    /// Read, and its file turned before that was told: it is read once more, and is never shown as
    /// it was.
    #[test]
    fn window_viewer_a_picture_turned_since_it_was_read_is_read_again() {
        use crate::testutil::{TempDir, in_a_window};
        let folder = TempDir::new("loading");
        in_a_window(async move |app| {
            let (v, files) = crate::viewer::window_tests::open(app, folder.path(), 1).await;
            let path = &files[0];
            let turns = v.organiser.turn_log.turn(path, 1, || Ok::<_, ()>(())).1;
            v.cache.borrow_mut().clear();
            let read = |turns, is_turned_since_edits| Read::Whole {
                frames: vec![(picture(30, 20, 255).texture(), 0)],
                size: (30, 20),
                format: None,
                info: Info::default(),
                turns,
                stamp: stamp_of(path),
                edited: false,
                note: None,
                is_turned_since_edits,
            };
            v.loaded(path, read(Turns::default(), false), None);
            assert!(v.ready(path).is_none(), "as it was before the turn");
            assert!(v.loading.borrow().contains_key(path), "it is read again");
            v.loaded(path, read(turns, true), None);
            assert!(v.ready(path).is_none(), "its edits are from before the turn");
            assert!(v.loading.borrow().contains_key(path), "it is read again");
            v.loaded(path, read(turns, false), None);
            assert_eq!(v.ready(path).map(|l| l.turns), Some(turns));
        });
    }

    #[test]
    fn turned_back_is_as_before() {
        let image = RgbaImage::from_fn(3, 2, |x, y| Rgba([x as u8, y as u8, 0, 255]));
        for turns in 0..4 {
            let mut turned = image.clone();
            for _ in 0..turns {
                turned = image::imageops::rotate90(&turned);
            }
            turn_back(&mut turned, turns);
            assert_eq!(turned, image, "{turns} turns");
        }
    }
}
