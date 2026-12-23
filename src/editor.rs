//! The edit page: quick edits on one picture (see `edits`), over the grid or the viewer, whichever
//! opened it. Here: opening, the steps, drawing, and leaving; in editor/: `build` (widgets) and
//! `input` (pointer and keys).

mod build;
mod input;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib, graphene};
use image::RgbaImage;
use rusqlite::Connection;

use crate::canvas::Canvas;
use crate::edits::{self, Colour, Cover, Edits, History, Item, Point, Rect};
use crate::fsx::name_of;
use crate::library::{self, SavedEdits};
use crate::organise::Organiser;
use crate::{decode, keys, ui};

/// The picture being edited.
struct Open {
    path: PathBuf,
    /// As its file is, and the same for the screen.
    original: Arc<RgbaImage>,
    plain: gdk::Texture,
    history: History,
    /// The edits the library has; Done has nothing to do while they are the same, unless
    /// `outdated`: they were made on another file than is there now, or are to be taken away.
    kept: Edits,
    outdated: bool,
    /// The library has some that can't be used here.
    unusable: bool,
    /// The file's, when it was read.
    fingerprint: String,
    /// The library keeps its edits; else they can only be saved in a copy.
    in_library: bool,
    /// The edits last saved in a copy.
    copied: Option<Edits>,
}

impl Open {
    /// Whether leaving would lose something.
    fn unfinished(&self) -> bool {
        let now = self.history.now();
        *now != self.kept && (self.in_library || self.copied.as_ref() != Some(now))
    }
}

pub struct Editor {
    pub page: adw::NavigationPage,
    window: adw::ApplicationWindow,
    nav: adw::NavigationView,
    conn: Rc<Connection>,
    organiser: Rc<Organiser>,
    widgets: build::Widgets,
    actions: gio::SimpleActionGroup,
    open: RefCell<Option<Open>>,
    /// Bumped for each picture opened and each change drawn: what comes late is dropped.
    shown: Cell<u64>,
    /// The edits are being drawn, off the main thread.
    drawing: Cell<bool>,
    /// A key moves the cover: drawn when it rests.
    draw_timer: RefCell<Option<glib::SourceId>>,
    /// The chosen cover: its place among the items.
    chosen: Cell<Option<usize>>,
    /// Hide what is dragged over by covering it, not blurring.
    solid: Cell<bool>,
    /// The last step was a move by the keys, which the next one goes on with.
    nudging: Cell<bool>,
    /// The question about unfinished edits is up.
    asking: Cell<bool>,
}

impl Editor {
    pub fn new(
        window: &adw::ApplicationWindow,
        nav: &adw::NavigationView,
        conn: Rc<Connection>,
        organiser: Rc<Organiser>,
    ) -> Rc<Self> {
        let (page, actions, widgets) = build::widgets();
        let editor = Rc::new(Editor {
            page,
            window: window.clone(),
            nav: nav.clone(),
            conn,
            organiser,
            widgets,
            actions,
            open: RefCell::default(),
            shown: Cell::new(0),
            drawing: Cell::new(false),
            draw_timer: RefCell::default(),
            chosen: Cell::new(None),
            solid: Cell::new(false),
            nudging: Cell::new(false),
            asking: Cell::new(false),
        });
        editor.add_actions();
        editor.connect_input();
        let weak = Rc::downgrade(&editor);
        nav.connect_pushed(move |_| {
            if let Some(e) = weak.upgrade().filter(|e| e.showing()) {
                e.widgets.canvas.grab_focus();
            }
        });
        editor
    }

    pub fn showing(&self) -> bool {
        self.nav.visible_page().as_ref() == Some(&self.page)
    }

    // --- opening -------------------------------------------------------------------------

    pub fn open(self: &Rc<Self>, path: PathBuf) {
        if self.showing() {
            return;
        }
        let name = name_of(&path);
        let w = &self.widgets;
        w.title.set_subtitle(&name);
        w.canvas.update_property(&[gtk::accessible::Property::Label(&name)]);
        w.stack.set_visible_child_name("loading");
        self.page.set_title(&t!("edit.page", name = name));
        self.chosen.set(None);
        self.update();
        self.nav.push(&self.page);

        let shown = self.shown.get() + 1;
        self.shown.set(shown);
        let weak = Rc::downgrade(self);
        self.organiser.when_turned(&path.clone(), move || {
            if let Some(e) = weak.upgrade().filter(|e| e.shown.get() == shown) {
                e.read(path, shown);
            }
        });
    }

    fn read(self: &Rc<Self>, path: PathBuf, shown: u64) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let p = path.clone();
            let read = gio::spawn_blocking(move || {
                let fingerprint = library::fingerprint_now(&p);
                let mut frames = decode::decode(&p)?.frames;
                if frames.len() != 1 {
                    return Err(t!("edit.animated"));
                }
                let image = Arc::new(frames.remove(0).image);
                Ok((ui::texture(image.clone()), image, fingerprint))
            })
            .await
            .unwrap_or_else(|_| Err(t!("viewer.decoder_stopped")));
            let Some(e) = weak.upgrade().filter(|e| e.shown.get() == shown) else { return };
            match read {
                Ok((plain, image, fingerprint)) => e.opened(path, plain, image, fingerprint),
                Err(error) => {
                    e.nav.pop();
                    e.organiser.tell(&error);
                }
            }
        });
    }

    fn opened(
        self: &Rc<Self>,
        path: PathBuf,
        plain: gdk::Texture,
        original: Arc<RgbaImage>,
        fingerprint: String,
    ) {
        let size = original.dimensions();
        let read = library::in_library(&self.conn, &path)
            .and_then(|inside| library::edits(&self.conn, &path).map(|saved| (inside, saved)));
        let (in_library, saved) = match read {
            Ok(r) => r,
            // It may have edits: better not to start over without them.
            Err(e) => {
                self.nav.pop();
                return self.organiser.tell(&t!("bring.library_error", error = e));
            }
        };
        let (mut kept, mut outdated, mut unusable) = (Edits::new(size), false, false);
        if let Some(saved) = saved {
            match Edits::read(&saved, size) {
                Ok(edits) => {
                    kept = edits;
                    outdated = saved.fingerprint != fingerprint;
                    if outdated {
                        self.organiser.tell(&t!("edit.file_changed"));
                    }
                }
                Err(e) => {
                    unusable = true;
                    self.organiser.tell(&t!("edit.earlier_dont_fit", error = e));
                }
            }
        }
        *self.open.borrow_mut() = Some(Open {
            path,
            original,
            plain,
            history: History::new(kept.clone()),
            kept,
            outdated,
            unusable,
            fingerprint,
            in_library,
            copied: None,
        });
        self.draw();
        self.update();
    }

    // --- the steps -----------------------------------------------------------------------

    /// The edits as they are now; None while nothing is open.
    fn now(&self) -> Option<Edits> {
        self.open.borrow().as_ref().map(|o| o.history.now().clone())
    }

    /// A step: `edits` from now on. `nudge`: by a key that may be held down, which makes one step
    /// of them all.
    fn change(self: &Rc<Self>, edits: Edits, nudge: bool) {
        {
            let mut open = self.open.borrow_mut();
            let Some(o) = open.as_mut().filter(|o| *o.history.now() != edits) else { return };
            if nudge && self.nudging.get() { o.history.amend(edits) } else { o.history.change(edits) }
        }
        self.nudging.set(nudge);
        if nudge {
            self.draw_soon()
        } else {
            self.draw()
        }
        self.update();
    }

    fn step(self: &Rc<Self>, step: fn(&mut History) -> bool) {
        let done = self.open.borrow_mut().as_mut().is_some_and(|o| step(&mut o.history));
        if !done {
            return;
        }
        self.choose(None);
        self.draw();
    }

    /// The chosen cover, and where it is.
    fn chosen_cover(&self) -> Option<(usize, Rect, Cover)> {
        let i = self.chosen.get()?;
        match self.open.borrow().as_ref()?.history.now().items.get(i)? {
            Item::Hide { area, cover } => Some((i, *area, *cover)),
            _ => None,
        }
    }

    fn choose(&self, item: Option<usize>) {
        self.chosen.set(item);
        self.nudging.set(false);
        if let Some((_, _, cover)) = self.chosen_cover() {
            self.solid.set(matches!(cover, Cover::Solid(_)));
        }
        self.update();
        self.organiser.announce(&self.spoken());
    }

    /// The chosen cover in words.
    fn spoken(&self) -> String {
        let Some((i, area, cover)) = self.chosen_cover() else { return t!("edit.spoken_none") };
        let covers = self.covers();
        let index = covers.iter().position(|c| *c == i).map_or(0, |n| n + 1);
        let (count, width, height, x, y) = (covers.len(), area.w, area.h, area.x, area.y);
        // Written out for each: a test looks for the texts' names in the code.
        match cover {
            Cover::Blur(_) => {
                t!(
                    "edit.spoken_blur",
                    index = index,
                    count = count,
                    width = width,
                    height = height,
                    x = x,
                    y = y
                )
            }
            Cover::Solid(_) => {
                t!(
                    "edit.spoken_solid",
                    index = index,
                    count = count,
                    width = width,
                    height = height,
                    x = x,
                    y = y
                )
            }
        }
    }

    /// The covers' places among the items.
    fn covers(&self) -> Vec<usize> {
        let open = self.open.borrow();
        let items = open.as_ref().map_or(&[][..], |o| &o.history.now().items);
        (0..items.len()).filter(|&i| matches!(items[i], Item::Hide { .. })).collect()
    }

    fn cover_for(&self, area: Rect) -> Cover {
        if self.solid.get() { Cover::Solid(Colour::BLACK) } else { Cover::blur_for(area) }
    }

    /// Puts a cover on `area` and chooses it.
    fn hide(self: &Rc<Self>, area: Rect) {
        let Some(mut edits) = self.now() else { return };
        edits.items.push(Item::Hide { area, cover: self.cover_for(area) });
        let last = edits.items.len() - 1;
        self.change(edits, false);
        self.choose(Some(last));
    }

    /// The chosen cover goes to `area`.
    fn place(self: &Rc<Self>, area: Rect, nudge: bool) {
        let (Some((i, ..)), Some(mut edits)) = (self.chosen_cover(), self.now()) else { return };
        edits.items[i] = Item::Hide { area, cover: self.cover_for(area) };
        self.change(edits, nudge);
    }

    fn set_solid(self: &Rc<Self>, solid: bool) {
        self.solid.set(solid);
        if let Some((_, area, _)) = self.chosen_cover() {
            self.place(area, false);
        }
        self.update();
    }

    fn delete(self: &Rc<Self>) {
        let (Some((i, ..)), Some(mut edits)) = (self.chosen_cover(), self.now()) else { return };
        edits.items.remove(i);
        self.change(edits, false);
        self.choose(None);
    }

    fn choose_next(&self) {
        let covers = self.covers();
        let next = covers.iter().copied().find(|c| self.chosen.get().is_none_or(|now| *c > now));
        if let Some(next) = next.or(covers.first().copied()) {
            self.choose(Some(next));
        }
    }

    /// A cover in the middle, for those who don't drag one.
    fn hide_middle(self: &Rc<Self>) {
        let Some(edits) = self.now() else { return };
        let (w, h) = (f64::from(edits.size.0), f64::from(edits.size.1));
        let (cw, ch) = ((w / 4.0).round().max(1.0), (h / 4.0).round().max(1.0));
        self.hide(Rect { x: ((w - cw) / 2.0).round(), y: ((h - ch) / 2.0).round(), w: cw, h: ch });
    }

    // --- showing -------------------------------------------------------------------------

    /// Takes all edits away, also ones that can't be used.
    fn remove_all(self: &Rc<Self>) {
        let size = {
            let mut open = self.open.borrow_mut();
            let Some(o) = open.as_mut() else { return };
            o.outdated |= std::mem::take(&mut o.unusable);
            o.history.now().size
        };
        self.chosen.set(None);
        self.change(Edits::new(size), false);
        self.update();
    }

    /// Draws once the keys rest a moment; the frame shows the way meanwhile.
    fn draw_soon(self: &Rc<Self>) {
        self.stop_draw_timer();
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(150), move || {
            if let Some(e) = weak.upgrade() {
                e.draw_timer.take();
                e.draw();
            }
        });
        *self.draw_timer.borrow_mut() = Some(id);
    }

    fn stop_draw_timer(&self) {
        if let Some(id) = self.draw_timer.take() {
            id.remove();
        }
    }

    /// The whole picture with the edits as they are now, drawn off the main thread; one drawing at
    /// a time, then the latest.
    fn draw(self: &Rc<Self>) {
        self.stop_draw_timer();
        let Some((mut edits, original, plain)) = self
            .open
            .borrow()
            .as_ref()
            .map(|o| (o.history.now().clone(), o.original.clone(), o.plain.clone()))
        else {
            return;
        };
        let shown = self.shown.get() + 1;
        self.shown.set(shown);
        edits.crop = None;
        if edits.is_empty() {
            return self.show(&plain);
        }
        if self.drawing.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let drawn = gio::spawn_blocking(move || edits.draw((*original).clone()).map(ui::texture))
                .await
                .map_err(|_| t!("error.stumbled"))
                .and_then(|r| r.map_err(|e| e.to_string()));
            let Some(e) = weak.upgrade() else { return };
            e.drawing.set(false);
            if e.shown.get() != shown {
                return e.draw(); // changed since
            }
            match drawn {
                Ok(texture) => e.show(&texture),
                Err(error) => e.organiser.tell(&error),
            }
        });
    }

    fn show(&self, texture: &gdk::Texture) {
        let w = &self.widgets;
        w.canvas.set_texture(Some(texture));
        if w.stack.visible_child_name().as_deref() != Some("picture") {
            w.stack.set_visible_child_name("picture");
            w.canvas.grab_focus();
        }
    }

    /// The frame around `area`, or none.
    fn frame(&self, area: Option<Rect>) {
        self.widgets
            .canvas
            .set_frame(area.map(|r| graphene::Rect::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32)));
    }

    /// Only what can be done now shows.
    fn update(&self) {
        let chosen = self.chosen_cover();
        self.frame(chosen.map(|(_, area, _)| area));
        self.widgets.canvas.update_property(&[gtk::accessible::Property::Description(&self.spoken())]);
        let open = self.open.borrow();
        let o = open.as_ref();
        let history = o.map(|o| &o.history);
        let in_library = o.is_some_and(|o| o.in_library);
        let edited = history.is_some_and(|h| !h.now().is_empty());
        let removable = edited || o.is_some_and(|o| o.unusable);
        let on = |name: &str, on: bool| ui::enable(&self.actions, name, on);
        on("undo", history.is_some_and(History::can_undo));
        on("redo", history.is_some_and(History::can_redo));
        on("delete", chosen.is_some());
        on("hide", o.is_some());
        on("next", !self.covers().is_empty());
        on("save-copy", edited);
        on("remove", removable);
        on("done", in_library);
        let cover = if self.solid.get() { "solid" } else { "blur" };
        self.actions.change_action_state("cover", &cover.to_variant());
        self.widgets.update(build::Showing { open: o.is_some(), in_library, edited, removable });
    }

    // --- leaving -------------------------------------------------------------------------

    pub fn unfinished(&self) -> bool {
        self.showing() && self.open.borrow().as_ref().is_some_and(Open::unfinished)
    }

    /// Keeps the edits in the library. False: that failed (and was said).
    fn keep(&self) -> bool {
        let (path, edits) = {
            let open = self.open.borrow();
            let Some(o) = open.as_ref() else { return true };
            let now = o.history.now();
            if *now == o.kept && !o.outdated {
                return true;
            }
            let saved = SavedEdits { svg: now.to_svg(None), fingerprint: o.fingerprint.clone() };
            (o.path.clone(), (!now.is_empty()).then_some(saved))
        };
        self.organiser.keep_edits(&path, edits)
    }

    fn done(&self) {
        if self.keep() {
            self.nav.pop();
        }
    }

    /// Leaves the page, asking first if edits would be lost; then `then` is told whether it was
    /// left. At once if it isn't up.
    pub fn finish_first(self: &Rc<Self>, then: impl FnOnce(bool) + 'static) {
        if !self.showing() {
            return then(true);
        }
        if !self.unfinished() {
            self.nav.pop();
            return then(true);
        }
        if self.asking.replace(true) {
            return then(false);
        }
        let in_library = self.open.borrow().as_ref().is_some_and(|o| o.in_library);
        let (title, body) = if in_library {
            (t!("edit.leave_title"), t!("edit.leave_body_keep"))
        } else {
            (t!("edit.leave_title_copy"), t!("edit.leave_body_copy"))
        };
        let dialog = adw::AlertDialog::new(Some(&title), Some(&body));
        dialog.add_responses(&[("stay", &t!("edit.keep_editing")), ("discard", &t!("edit.discard"))]);
        dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("stay"));
        dialog.set_close_response("stay");
        if in_library {
            dialog.add_response("keep", &t!("edit.keep"));
            dialog.set_response_appearance("keep", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("keep"));
        }
        let e = self.clone();
        glib::spawn_future_local(async move {
            let answer = dialog.choose_future(Some(&e.window)).await;
            e.asking.set(false);
            let leave = match answer.as_str() {
                "keep" => e.keep(),
                "discard" => true,
                _ => false,
            };
            if leave {
                e.nav.pop();
            } else {
                e.widgets.canvas.grab_focus();
            }
            then(leave);
        });
    }

    /// The same, but `then` runs only if the page was left.
    pub fn leave_then(self: &Rc<Self>, then: impl FnOnce() + 'static) {
        self.finish_first(|left| {
            if left {
                then();
            }
        });
    }

    /// The page was left: the picture is let go of.
    pub fn leave(&self) {
        self.shown.set(self.shown.get() + 1);
        self.stop_draw_timer();
        *self.open.borrow_mut() = None;
        self.chosen.set(None);
        self.widgets.canvas.set_texture(None);
        self.frame(None);
    }

    // --- a copy --------------------------------------------------------------------------

    fn save_copy(self: &Rc<Self>) {
        let Some((path, original, edits)) = self
            .open
            .borrow()
            .as_ref()
            .map(|o| (o.path.clone(), o.original.clone(), o.history.now().clone()))
        else {
            return;
        };
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        // A photo stays small as JPEG; a screenshot stays sharp as PNG.
        let photo = matches!(decode::name_by_path(&path), Some("JPEG" | "HEIC" | "AVIF"))
            || crate::raw::is_raw(&path);
        let ending = if photo { "jpg" } else { "png" };
        let name = format!("{}.{ending}", t!("edit.copy_name", name = stem));
        let dialog = gtk::FileDialog::builder()
            .title(t!("edit.save_title"))
            .modal(true)
            .initial_file(&gio::File::for_path(path.with_file_name(name)))
            .build();
        let e = self.clone();
        glib::spawn_future_local(async move {
            let Some(to) = dialog.save_future(Some(&e.window)).await.ok().and_then(|f| f.path()) else {
                return;
            };
            if same_file(&path, &to) {
                return e.organiser.tell(&t!("edit.same_file"));
            }
            let (target, drawn) = (to.clone(), edits.clone());
            let done = gio::spawn_blocking(move || {
                let picture = drawn.draw((*original).clone()).map_err(|e| e.to_string())?;
                edits::save(&picture, &target)
            })
            .await
            .unwrap_or_else(|_| Err(t!("error.stumbled")));
            let name = name_of(&to);
            match done {
                Ok(()) => {
                    e.organiser.tell(&t!("edit.saved", name = name));
                    if let Some(o) = e.open.borrow_mut().as_mut().filter(|o| o.path == path) {
                        o.copied = Some(edits);
                    }
                }
                Err(error) => e.organiser.tell(&t!("bring.file_error", name = name, error = error)),
            }
        });
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}
