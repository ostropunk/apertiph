//! Loading pictures off the main thread, keeping the shown one and its neighbours decoded,
//! and putting the loaded one on screen (animated ones frame by frame).

use super::*;
use crate::edits::Edits;

/// The picture with its quick edits, if it has any; whether it does, and what to say about them.
/// Edits that can't be read or don't fit are left out, and that is said; ones that can't be drawn
/// are an error.
fn with_edits(
    mut d: decode::Decoded,
    saved: Result<Option<library::SavedEdits>, String>,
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

impl Viewer {
    /// Pictures worth keeping decoded: the one shown and its neighbours.
    pub(super) fn wanted(&self) -> Vec<PathBuf> {
        let files = self.files.borrow();
        let i = self.index.get();
        [i.checked_sub(1), Some(i), Some(i + 1)]
            .into_iter()
            .flatten()
            .filter_map(|j| files.get(j).cloned())
            .collect()
    }

    pub(super) fn preload(self: &Rc<Self>) {
        let wanted = self.wanted();
        self.cache.borrow_mut().retain(|k, _| wanted.contains(k));
        for p in wanted {
            if !self.cache.borrow().contains_key(&p) {
                self.load(p);
            }
        }
    }

    pub(super) fn load(self: &Rc<Self>, path: PathBuf) {
        if self.loading.borrow().contains_key(&path) {
            return;
        }
        let nr = self.loads.get() + 1;
        self.loads.set(nr);
        self.loading.borrow_mut().insert(path.clone(), nr);
        let weak = Rc::downgrade(self);
        self.organiser.when_turned(&path.clone(), move || {
            if let Some(v) = weak.upgrade() {
                v.read(path, nr);
            }
        });
    }

    fn read(self: &Rc<Self>, path: PathBuf, nr: u64) {
        let weak = Rc::downgrade(self);
        let saved = library::edits(&self.conn, &path).map_err(|e| e.to_string());
        glib::spawn_future_local(async move {
            let p = path.clone();
            let res = gio::spawn_blocking(move || {
                let t = std::time::Instant::now();
                let decoded = decode::decode(&p).and_then(|d| with_edits(d, saved, &p));
                let out = (decoded, info::read(&p));
                glib::g_debug!("snaps", "decoded {} in {} ms", p.display(), t.elapsed().as_millis());
                out
            })
            .await;
            let Some(v) = weak.upgrade() else { return };
            if v.loading.borrow().get(&path) != Some(&nr) {
                return;
            }
            v.loading.borrow_mut().remove(&path);
            if !v.wanted().contains(&path) {
                return;
            }
            let entry = match res {
                Ok((Ok((d, edited, note)), mut info)) => {
                    let (w, h) = d.size();
                    info.insert_after("size", "dimensions", format!("{w} × {h}"));
                    if let Some(f) = d.format {
                        info.insert_after("dimensions", "format", f);
                    }
                    if d.frames.len() > 1 {
                        info.insert_after("format", "frames", d.frames.len().to_string());
                    }
                    let frames = d.frames.into_iter().map(|f| (ui::texture(f.image), f.delay_ms)).collect();
                    Entry::Ready(Rc::new(Loaded { frames, info, edited, note: RefCell::new(note) }))
                }
                Ok((Err(e), info)) => Entry::Failed(e, info),
                Err(_) => Entry::Failed(t!("viewer.decoder_stopped"), Info::default()),
            };
            v.cache.borrow_mut().insert(path.clone(), entry);
            if v.current().as_ref() == Some(&path) {
                v.display(&path);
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
                self.canvas.set_texture(Some(&l.frames[0].0));
                let name = name_of(path);
                self.canvas.update_property(&[gtk::accessible::Property::Label(&name)]);
                if let Some(dims) = l.info.get("dimensions") {
                    self.canvas.update_property(&[gtk::accessible::Property::Description(dims)]);
                }
                let had_focus = self.focus_in_page();
                self.stack.set_visible_child_name("picture");
                self.set_picture_actions(true);
                if (had_focus || self.wants_focus.get()) && !self.canvas.has_focus() {
                    // Once the picture is on screen (a widget that isn't shown can't take it).
                    let canvas = self.canvas.clone();
                    let wants = self.wants_focus.clone();
                    glib::idle_add_local_once(move || {
                        if canvas.grab_focus() {
                            wants.set(false);
                        }
                    });
                }
                self.set_info(Some(&l.info));
                self.show_count(l.edited);
                if let Some(note) = l.note.take() {
                    self.organiser.tell(&note);
                }
                self.update_zoom_label();
                if l.frames.len() > 1 {
                    self.animate(self.shown.get(), l, 0);
                }
            }
            Entry::Failed(e, info) => {
                let (e, info) = (e.clone(), info.clone());
                drop(cache);
                self.canvas.set_texture(None);
                self.error_page.set_title(&t!("viewer.cant_show"));
                self.error_page.set_description(Some(&glib::markup_escape_text(&e)));
                self.stack.set_visible_child_name("error");
                self.set_picture_actions(false);
                self.set_info(Some(&info));
            }
        }
    }

    pub(super) fn animate(self: &Rc<Self>, shown: u64, l: Rc<Loaded>, frame: usize) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(l.frames[frame].1 as u64), move || {
            let Some(v) = weak.upgrade().filter(|v| v.shown.get() == shown) else { return };
            let next = (frame + 1) % l.frames.len();
            v.canvas.set_texture(Some(&l.frames[next].0));
            v.animate(shown, l, next);
        });
    }
}
