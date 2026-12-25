//! Loading pictures off the main thread, keeping the shown one and its neighbours decoded,
//! and putting the loaded one on screen (animated ones frame by frame).

use super::*;

/// The most a picture beside the one shown may take to be kept ready: 134 megapixels.
const MAX_NEIGHBOUR: u64 = 512 * 1024 * 1024;

fn texture(image: image::RgbaImage) -> gdk::Texture {
    let (w, h) = image.dimensions();
    let bytes = glib::Bytes::from_owned(image.into_raw());
    gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8a8, &bytes, w as usize * 4).upcast()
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
        if !self.loading.borrow_mut().insert(path.clone()) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let p = path.clone();
            let res = gio::spawn_blocking(move || {
                let t = std::time::Instant::now();
                let out = (decode::decode(&p), info::read(&p));
                glib::g_debug!("snaps", "decoded {} in {} ms", p.display(), t.elapsed().as_millis());
                out
            })
            .await;
            let Some(v) = weak.upgrade() else { return };
            v.loading.borrow_mut().remove(&path);
            if !v.wanted().contains(&path) {
                return;
            }
            let entry = match res {
                // A neighbour this big is read when it is shown, not kept ready.
                Ok((Ok(d), _)) if d.bytes() > MAX_NEIGHBOUR && v.current().as_ref() != Some(&path) => return,
                Ok((Ok(d), mut info)) => {
                    let long = d.long;
                    let (w, h) = d.size();
                    info.insert_after("size", "dimensions", format!("{w} × {h}"));
                    if let Some(f) = d.format {
                        info.insert_after("dimensions", "format", f);
                    }
                    if d.frames.len() > 1 {
                        info.insert_after("format", "frames", d.frames.len().to_string());
                    }
                    let frames = d.frames.into_iter().map(|f| (texture(f.image), f.delay_ms)).collect();
                    Entry::Ready(Rc::new(Loaded { frames, long, info }))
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
                self.update_zoom_label();
                if l.long {
                    self.play(self.shown.get(), path);
                } else if l.frames.len() > 1 {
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

    /// Plays a long animation, its frames read as they are needed, until another picture shows.
    fn play(self: &Rc<Self>, shown: u64, path: &Path) {
        let frames = decode::play(path.to_path_buf());
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(f) = frames.recv().await {
                let Some(v) = weak.upgrade().filter(|v| v.shown.get() == shown) else { return };
                v.canvas.set_texture(Some(&texture(f.image)));
                drop(v);
                glib::timeout_future(Duration::from_millis(f.delay_ms as u64)).await;
            }
        });
    }
}
