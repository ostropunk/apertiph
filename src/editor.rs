//! The edit page: quick edits on one picture (see `edits`), over the grid or the viewer, whichever
//! opened it. Here: opening, the steps, drawing, and leaving; in editor/: `build` (widgets), `cropping`,
//! `input` (pointer and keys), `tools` (what they make and how it looks) and `writing` (text).

mod build;
mod cropping;
mod input;
#[cfg(test)]
mod key_tests;
mod tools;
#[cfg(test)]
pub(crate) mod window_tests;
mod writing;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib, graphene};
use image::RgbaImage;
use rusqlite::Connection;

use crate::canvas::{Canvas, Frame};
use crate::fitted::{fitted, screen_size};
use crate::organise::{Change, Organiser};
use crate::{keys, ui};
use apertiph_core::colour_profile::ColourProfile;
use apertiph_core::decode;
use apertiph_core::edits::{
    self, Area, Colour, Cover, CropShape, Edits, History, Item, Outline, Pen, Point, Rect,
};
use apertiph_core::fsx::name_of;
use apertiph_core::library::{self, SavedEdits};
use tools::{Style, Tool};

/// The picture being edited.
struct Open {
    path: PathBuf,
    /// As its file is, and the same for the screen (see `texture_for`).
    original: Arc<RgbaImage>,
    plain: gdk::Texture,
    colours: Option<ColourProfile>,
    history: History,
    /// The edits the library has; Done has nothing to do while they are the same, unless
    /// `outdated`: they were made on another file than is there now, or it may have others since.
    kept: Edits,
    outdated: bool,
    /// The library has some that can't be used here; and they are to be removed.
    unusable: bool,
    removed: bool,
    /// The file's, when it was read.
    fingerprint: String,
    /// The library keeps its edits; else they can only be saved in a copy.
    in_library: bool,
    /// The edits last saved in a copy.
    copied: Option<Edits>,
    /// The edits are on their way into the library.
    keeping: bool,
}

/// What a copy is made of.
pub struct CopyToSave {
    path: PathBuf,
    original: Arc<RgbaImage>,
    colours: Option<ColourProfile>,
    edits: Edits,
}

impl Open {
    /// Whether leaving would lose something.
    fn unfinished(&self) -> bool {
        let now = self.history.now();
        self.removed || *now != self.kept && (self.in_library || self.copied.as_ref() != Some(now))
    }
}

pub struct Editor {
    pub page: adw::NavigationPage,
    window: adw::ApplicationWindow,
    nav: adw::NavigationView,
    conn: Rc<Connection>,
    pub organiser: Rc<Organiser>,
    widgets: build::Widgets,
    actions: gio::SimpleActionGroup,
    open: RefCell<Option<Open>>,
    /// Bumped for each picture opened and each time what is hidden changes: what comes late is
    /// dropped.
    shown: Cell<u64>,
    /// The covers the canvas's picture has, or is about to; None: no picture yet.
    covered: RefCell<Option<Vec<Item>>>,
    /// They are being put on it, off the main thread.
    covering: Cell<bool>,
    /// A key moves something: all is shown when it rests.
    show_timer: RefCell<Option<glib::SourceId>>,
    /// The chosen item's place among the items.
    chosen: Cell<Option<usize>>,
    style: Cell<Style>,
    writing: RefCell<Option<writing::Writing>>,
    /// The crop as last made by hand, which the shapes are cut from; None: as it is now.
    cut_from: Cell<Option<Area>>,
    /// What the pointer drags; None once the picture it was begun on is left.
    drag: RefCell<Option<input::Drag>>,
    /// The pointer drags something: the keys wait.
    dragging: Cell<bool>,
    /// The canvas shows something as it would be (`preview`), not the edits as they are.
    previewing: Cell<bool>,
    /// The last step was a move by the keys, which the next one goes on with.
    nudging: Cell<bool>,
    /// Keys moved or sized something, which is said when they rest.
    nudged: Cell<bool>,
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
            covered: RefCell::default(),
            covering: Cell::new(false),
            show_timer: RefCell::default(),
            chosen: Cell::new(None),
            style: Cell::default(),
            writing: RefCell::default(),
            cut_from: Cell::new(None),
            drag: RefCell::default(),
            dragging: Cell::new(false),
            previewing: Cell::new(false),
            nudging: Cell::new(false),
            nudged: Cell::new(false),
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
        let weak = Rc::downgrade(&editor);
        editor.organiser.connect_changed(move |change| {
            if let Some(e) = weak.upgrade() {
                e.follow(change);
            }
        });
        editor
    }

    /// The open picture's file has another name, or the library has other edits of it: Done keeps the
    /// ones here for the file as it is now.
    fn follow(&self, change: &Change) {
        let mut open = self.open.borrow_mut();
        let Some(o) = open.as_mut() else { return };
        match change {
            Change::Files { moved, .. } | Change::Undone { moved, .. } => {
                let Some((_, to)) = moved.iter().find(|(from, _)| *from == o.path) else { return };
                o.path = to.clone();
                drop(open);
                self.show_name(&name_of(to));
            }
            Change::Edited(path) if *path == o.path => o.outdated = true,
            Change::Library => o.outdated = true,
            _ => {}
        }
    }

    fn show_name(&self, name: &str) {
        self.widgets.title.set_subtitle(name);
        self.widgets.canvas.update_property(&[gtk::accessible::Property::Label(name)]);
        self.page.set_title(&t!("edit.page", name = name));
    }

    pub fn showing(&self) -> bool {
        self.nav.visible_page().as_ref() == Some(&self.page)
    }

    /// The picture takes the focus.
    pub fn focus_page(&self) {
        self.widgets.canvas.grab_focus();
    }

    // --- opening -------------------------------------------------------------------------

    pub fn open(self: &Rc<Self>, path: PathBuf) {
        if self.showing() {
            return;
        }
        self.show_name(&name_of(&path));
        self.widgets.stack.set_visible_child_name("loading");
        self.chosen.set(None);
        self.update();
        self.nav.push(&self.page);

        let shown = self.shown.get() + 1;
        self.shown.set(shown);
        let weak = Rc::downgrade(self);
        self.organiser.when_turned(&path.clone(), move || {
            if let Some(e) = weak.upgrade().filter(|e| e.shown.get() == shown) {
                // The one that says the file was turned.
                e.organiser.dismiss_toasts();
                e.read(path, shown);
            }
        });
    }

    fn read(self: &Rc<Self>, path: PathBuf, shown: u64) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let (p, screen) = (path.clone(), screen_size());
            let read = gio::spawn_blocking(move || {
                let fingerprint = library::whole_fingerprint_now(&p);
                let mut decoded = decode::decode(&p)?;
                if decoded.frames.len() != 1 || decoded.long {
                    return Err(t!("edit.animated"));
                }
                let image = Arc::new(decoded.frames.remove(0).image);
                Ok((texture_for(&image, screen), image, decoded.colours, fingerprint))
            })
            .await
            .unwrap_or_else(|_| Err(t!("viewer.decoder_stopped")));
            let Some(e) = weak.upgrade().filter(|e| e.shown.get() == shown) else { return };
            match read {
                Ok((plain, image, colours, fingerprint)) => {
                    e.opened(path, plain, image, colours, fingerprint)
                }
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
        colours: Option<ColourProfile>,
        fingerprint: String,
    ) {
        let size = original.dimensions();
        let read = library::can_have_marks(&self.conn, &path)
            .and_then(|inside| library::edits(&self.conn, &path).map(|saved| (inside, saved)));
        let (in_library, saved) = match read {
            Ok(r) => r,
            // It may have edits: better not to start over without them.
            Err(e) => {
                self.nav.pop();
                return self.organiser.tell(&t!("error.library", error = e));
            }
        };
        let (mut kept, mut outdated, mut unusable) = (Edits::new(size), false, false);
        if let Some(saved) = saved {
            match Edits::read(&saved, size) {
                Ok(edits) => {
                    kept = edits;
                    outdated = !saved.are_made_on(&fingerprint);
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
            colours,
            history: History::new(kept.clone()),
            kept,
            outdated,
            unusable,
            removed: false,
            fingerprint,
            in_library,
            copied: None,
            keeping: false,
        });
        self.show_now();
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
        self.cut_from.set(None);
        self.nudging.set(nudge);
        if nudge {
            if let Some((i, item)) = self.chosen_item() {
                self.preview(Some(i), &item);
            }
        } else {
            self.show_now();
        }
        self.update();
    }

    fn step(self: &Rc<Self>, step: fn(&mut History) -> bool) {
        let done = self.open.borrow_mut().as_mut().is_some_and(|o| step(&mut o.history));
        if !done {
            return;
        }
        self.cut_from.set(None);
        self.choose(None);
        self.show_now();
    }

    /// The chosen item and its place.
    fn chosen_item(&self) -> Option<(usize, Item)> {
        let i = self.chosen.get()?;
        self.open.borrow().as_ref()?.history.now().items.get(i).map(|item| (i, item.clone()))
    }

    fn choose(&self, item: Option<usize>) {
        self.chosen.set(item);
        // The keys and the handles are for the item now, not for the crop.
        if item.is_some() && self.style.get().tool == Tool::Crop {
            self.style.set(Style { tool: Tool::Select, ..self.style.get() });
        }
        self.nudging.set(false);
        if let (Some((_, item)), Some(size)) = (self.chosen_item(), self.size()) {
            let mut style = self.style.get();
            style.learn(&item, size);
            self.style.set(style);
        }
        self.update();
        self.organiser.announce(&self.spoken());
    }

    /// The chosen item, or the crop while it is sized, in words.
    fn spoken(&self) -> String {
        if let Some(shown) = self.crop_in_hand() {
            return self.spoken_crop(shown);
        }
        let Some((i, item)) = self.chosen_item() else { return t!("edit.spoken_none") };
        let what = match &item {
            Item::Hide { cover: Cover::Blur(_), .. } => t!("edit.a_blur"),
            Item::Hide { cover: Cover::Solid(_), .. } => t!("edit.a_solid"),
            Item::Text { text, .. } => t!("edit.a_text", text = text),
            Item::Draw { .. } => t!("edit.a_drawing"),
            Item::Arrow { .. } => t!("edit.an_arrow"),
            Item::Shape { outline: Outline::Box(_), .. } => t!("edit.a_box"),
            Item::Shape { outline: Outline::Ellipse(_), .. } => t!("edit.an_ellipse"),
            Item::Shape { outline: Outline::Line(..), .. } => t!("edit.a_line"),
            Item::Other(_) => return t!("edit.spoken_none"),
        };
        let own = self.own_items();
        let index = own.iter().position(|o| *o == i).map_or(0, |n| n + 1);
        let r = item.bounds().unwrap_or(Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 });
        let [width, height, x, y] = [r.w, r.h, r.x, r.y].map(f64::round);
        t!(
            "edit.spoken",
            what = what,
            index = index,
            count = own.len(),
            width = width,
            height = height,
            x = x,
            y = y
        )
    }

    /// The places of the items that are Apertiph's to edit.
    fn own_items(&self) -> Vec<usize> {
        let open = self.open.borrow();
        let items = open.as_ref().map_or(&[][..], |o| &o.history.now().items);
        (0..items.len()).filter(|&i| !matches!(items[i], Item::Other(_))).collect()
    }

    /// Puts a new item on top.
    fn push(self: &Rc<Self>, item: Item) {
        let Some(mut edits) = self.now() else { return };
        edits.items.push(item);
        self.change(edits, false);
    }

    /// The same, and chooses it.
    fn add(self: &Rc<Self>, item: Item) {
        self.push(item);
        self.choose(self.now().and_then(|e| e.items.len().checked_sub(1)));
    }

    /// `item` instead of the chosen one.
    fn replace(self: &Rc<Self>, item: Item, nudge: bool) {
        let (Some(i), Some(mut edits)) = (self.chosen.get(), self.now()) else { return };
        if let Some(old) = edits.items.get_mut(i) {
            *old = item;
            self.change(edits, nudge);
        }
    }

    fn delete(self: &Rc<Self>) {
        if self.crop_in_hand().is_some() {
            return self.remove_crop();
        }
        let (Some((i, _)), Some(mut edits)) = (self.chosen_item(), self.now()) else { return };
        edits.items.remove(i);
        self.change(edits, false);
        self.choose(None);
    }

    fn choose_next(&self) {
        let own = self.own_items();
        let next = own.iter().copied().find(|i| self.chosen.get().is_none_or(|now| *i > now));
        if let Some(next) = next.or(own.first().copied()) {
            self.choose(Some(next));
        }
    }

    /// The tool in hand, for the next item.
    fn take_tool(&self, tool: Tool) {
        self.style.set(Style { tool, ..self.style.get() });
        self.choose(None);
        // Its keys (Return: one in the middle) work from there.
        self.widgets.canvas.grab_focus();
    }

    /// A choice in the bar: for the chosen item, and the next ones.
    fn set_style(self: &Rc<Self>, what: &str, to: &str) {
        let Some(size) = self.size() else { return };
        let mut style = self.style.get();
        let mut chosen = self.chosen_item().map(|(_, item)| item);
        style.set(what, to, chosen.as_mut(), size);
        self.style.set(style);
        if what == "crop-shape" {
            self.cut_crop();
        }
        if let Some(item) = chosen {
            self.replace(item, false);
        }
        self.update();
    }

    /// Return: writes in the chosen text, or puts what the tool makes in the middle, for those who
    /// don't drag it there.
    fn put(self: &Rc<Self>) {
        if self.write_chosen() {
            return;
        }
        let (Some(size), style) = (self.size(), self.style.get()) else { return };
        if style.tool == Tool::Crop {
            return self.crop_in_the_middle();
        }
        let (w, h) = (f64::from(size.0), f64::from(size.1));
        if style.tool == Tool::Text {
            return self.write(None, style.text(Point::new(w * 0.375, h / 2.0), size));
        }
        let (across, down) = ((w / 4.0).round().max(1.0), (h / 4.0).round().max(1.0));
        let a = Point::new(((w - across) / 2.0).round(), ((h - down) / 2.0).round());
        if let Some(item) = style.item(a, Point::new(a.x + across, a.y + down), size) {
            self.add(item);
        }
    }

    /// Takes all edits away, also ones that can't be used.
    fn remove_all(self: &Rc<Self>) {
        let size = {
            let mut open = self.open.borrow_mut();
            let Some(o) = open.as_mut() else { return };
            o.removed |= std::mem::take(&mut o.unusable);
            o.history.now().size
        };
        self.chosen.set(None);
        self.change(Edits::new(size), false);
        self.update();
    }

    // --- showing -------------------------------------------------------------------------

    /// The picture's size.
    fn size(&self) -> Option<(u32, u32)> {
        self.open.borrow().as_ref().map(|o| o.history.now().size)
    }

    /// The edits as they are now.
    fn show_now(self: &Rc<Self>) {
        if let Some(now) = self.now() {
            self.stop_timer();
            self.previewing.set(false);
            self.widgets.canvas.set_live(None);
            self.show_drawing(&now);
            self.cover();
        }
    }

    /// The same, if what shows is something else.
    fn end_preview(self: &Rc<Self>) {
        if self.previewing.get() {
            self.show_now();
            self.update();
        }
    }

    /// What lies on top of the picture.
    fn show_drawing(&self, edits: &Edits) {
        match edits.drawing() {
            Ok(drawing) => self.widgets.canvas.set_drawing(drawing),
            Err(e) => self.organiser.tell(&e.to_string()),
        }
    }

    /// `item` as it would be at that place (None: a new one), while it is dragged, written or moved
    /// by the keys: above all others meanwhile, which needn't be drawn again. What is hidden shows
    /// only as its frame.
    fn preview(&self, place: Option<usize>, item: &Item) {
        self.frame(Some(item));
        let first = !self.previewing.replace(true);
        let Some(mut edits) = self.now().filter(|_| !matches!(item, Item::Hide { .. })) else { return };
        if first && place.is_some_and(|i| i < edits.items.len()) {
            place.map(|i| edits.items.remove(i));
            self.show_drawing(&edits);
        }
        edits.items = vec![item.clone()];
        match edits.drawing() {
            Ok(drawing) => self.widgets.canvas.set_live(drawing),
            Err(e) => self.organiser.tell(&e.to_string()),
        }
    }

    /// Shows the edits once the keys rest a moment.
    fn show_soon(self: &Rc<Self>) {
        self.stop_timer();
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(150), move || {
            let Some(e) = weak.upgrade() else { return };
            e.show_timer.take();
            if e.nudged.take() {
                e.organiser.announce(&e.spoken());
            }
            // Else it shows them itself in the end.
            if !e.dragging.get() && e.writing.borrow().is_none() {
                e.show_now();
            }
        });
        *self.show_timer.borrow_mut() = Some(id);
    }

    fn stop_timer(&self) {
        self.nudged.set(false);
        if let Some(id) = self.show_timer.take() {
            id.remove();
        }
    }

    /// Hides what is to be hidden in the picture shown, if that has changed.
    fn cover(self: &Rc<Self>) {
        let Some(mut edits) = self.now() else { return };
        edits.items.retain(|i| matches!(i, Item::Hide { .. }));
        if self.covered.borrow().as_ref() == Some(&edits.items) {
            return;
        }
        *self.covered.borrow_mut() = Some(edits.items);
        self.shown.set(self.shown.get() + 1);
        self.put_covers();
    }

    /// Off the main thread, one at a time, then the latest.
    fn put_covers(self: &Rc<Self>) {
        let (Some(covers), Some((original, plain))) = (
            self.covered.borrow().clone(),
            self.open.borrow().as_ref().map(|o| (o.original.clone(), o.plain.clone())),
        ) else {
            return;
        };
        if covers.is_empty() {
            return self.show(&plain);
        }
        if self.covering.replace(true) {
            return;
        }
        let shown = self.shown.get();
        let mut edits = Edits::new(original.dimensions());
        edits.items = covers;
        let (weak, screen) = (Rc::downgrade(self), screen_size());
        glib::spawn_future_local(async move {
            let covered = gio::spawn_blocking(move || {
                let mut picture = (*original).clone();
                edits.cover(&mut picture);
                texture_for(&Arc::new(picture), screen)
            })
            .await;
            let Some(e) = weak.upgrade() else { return };
            e.covering.set(false);
            if e.shown.get() != shown {
                return e.put_covers(); // changed since
            }
            match covered {
                Ok(texture) => e.show(&texture),
                Err(_) => {
                    // The covers from before would say more is hidden than is.
                    *e.covered.borrow_mut() = None;
                    e.show(&plain);
                    e.organiser.tell(&t!("error.stumbled"));
                }
            }
        });
    }

    fn show(&self, texture: &gdk::Texture) {
        let w = &self.widgets;
        if let Some(size) = self.size() {
            w.canvas.set_fitted(texture, size);
        }
        if w.stack.visible_child_name().as_deref() != Some("picture") {
            w.stack.set_visible_child_name("picture");
            w.canvas.grab_focus();
        }
    }

    /// The frame around `item`, or none.
    fn frame(&self, item: Option<&Item>) {
        let around = item.filter(|i| !i.is_line()).and_then(Item::bounds);
        let handles = item.map(Item::handles).unwrap_or_default();
        self.widgets.canvas.set_frame(Frame {
            around: around.map(|r| graphene::Rect::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32)),
            handles: handles.iter().map(|p| graphene::Point::new(p.x as f32, p.y as f32)).collect(),
        });
    }

    /// Only what can be done now shows.
    fn update(&self) {
        let chosen = self.chosen_item().map(|(_, item)| item);
        let (writing, style) = (self.writing.borrow().is_some(), self.style.get());
        if !writing {
            self.frame(chosen.as_ref());
        }
        self.show_crop();
        self.widgets.canvas.update_property(&[gtk::accessible::Property::Description(&self.spoken())]);
        let open = self.open.borrow();
        let o = open.as_ref();
        let history = o.map(|o| &o.history);
        let in_library = o.is_some_and(|o| o.in_library);
        let edited = history.is_some_and(|h| !h.now().is_empty());
        let removable = edited || o.is_some_and(|o| o.unusable);
        if !edited {
            self.widgets.leave_save();
        }
        // Not while writing, which has its own keys.
        let on = |name: &str, on: bool| ui::enable(&self.actions, name, on && !writing);
        on("undo", history.is_some_and(History::can_undo));
        on("redo", history.is_some_and(History::can_redo));
        let is_cropped = history.is_some_and(|h| h.now().crop.is_some());
        let is_cropping = style.tool == Tool::Crop;
        on("delete", chosen.is_some() || is_cropping && is_cropped);
        let makes = !matches!(style.tool, Tool::Select | Tool::Draw) && !(is_cropping && is_cropped);
        on("put", o.is_some() && (makes || matches!(chosen, Some(Item::Text { .. }))));
        for (tool, _) in tools::TOOLS {
            on(tool, o.is_some());
        }
        on("next", !self.own_items().is_empty());
        on("save-copy", edited);
        on("remove", removable);
        on("done", in_library);
        for (what, now) in style.names() {
            self.actions.change_action_state(what, &now.to_variant());
        }
        // The chosen item's choices, else the tool's.
        self.widgets.show_choices(o.map(|_| chosen.as_ref().map_or(style.tool, tools::tool_for)));
        self.widgets.update(build::Showing { open: o.is_some(), in_library, edited, removable });
    }

    // --- leaving -------------------------------------------------------------------------

    pub fn unfinished(&self) -> bool {
        let writing = self.writing.borrow().is_some();
        self.showing() && (writing || self.open.borrow().as_ref().is_some_and(Open::unfinished))
    }

    /// Keeps the edits in the library, off the main thread, those made meanwhile too, and leaves the
    /// page; then `then` is told whether it was left. (If they couldn't be kept, that was said.)
    fn keep_and_leave(self: &Rc<Self>, then: impl FnOnce(bool) + 'static) {
        let (path, edits, original, kept) = {
            let mut open = self.open.borrow_mut();
            let Some(o) = open.as_mut() else { return then(!self.showing()) };
            if o.keeping {
                return then(false); // the one before leaves the page
            }
            let now = o.history.now().clone();
            if now == o.kept && !o.outdated && !o.removed {
                drop(open);
                self.nav.pop();
                return then(true);
            }
            o.keeping = true;
            let saved = SavedEdits { svg: now.to_svg(None), fingerprint: o.fingerprint.clone() };
            (o.path.clone(), (!now.is_empty()).then_some(saved), Arc::downgrade(&o.original), now)
        };
        let weak = Rc::downgrade(self);
        self.organiser.keep_edits(&path, edits, move |is_kept| {
            let Some(e) = weak.upgrade() else { return then(is_kept) };
            {
                let mut open = e.open.borrow_mut();
                // The page may have been left meanwhile, and show another picture now: not for that one.
                let same = open.as_mut().filter(|o| Arc::as_ptr(&o.original) == original.as_ptr());
                let Some(o) = same else {
                    drop(open);
                    return then(!e.showing());
                };
                o.keeping = false;
                if is_kept {
                    (o.kept, o.outdated, o.removed) = (kept, false, false);
                }
            }
            if is_kept { e.keep_and_leave(then) } else { then(false) }
        });
    }

    fn done(self: &Rc<Self>) {
        self.keep_and_leave(|_| {});
    }

    /// Leaves the page, asking first if edits would be lost; then `then` is told whether it was
    /// left. At once if it isn't up.
    pub fn finish_first(self: &Rc<Self>, then: impl FnOnce(bool) + 'static) {
        if !self.showing() {
            return then(true);
        }
        self.finish_writing();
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
        ui::whole_buttons(&dialog);
        let e = self.clone();
        glib::spawn_future_local(async move {
            let answer = dialog.choose_future(Some(&e.window)).await;
            e.asking.set(false);
            let end = {
                let e = e.clone();
                move |left: bool| {
                    if !left && e.showing() {
                        e.widgets.canvas.grab_focus();
                    }
                    then(left);
                }
            };
            match answer.as_str() {
                "keep" => e.keep_and_leave(end),
                "discard" => {
                    if e.showing() {
                        e.nav.pop();
                    }
                    end(true);
                }
                _ => end(false),
            }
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

    /// The page was left: the picture is let go of, with all that was about it. (The looks chosen for
    /// what is drawn stay for the next one.)
    pub fn leave(&self) {
        self.shown.set(self.shown.get() + 1);
        self.stop_timer();
        if let Some(popover) = self.writing.take().map(|w| w.popover) {
            popover.unparent();
        }
        *self.open.borrow_mut() = None;
        *self.covered.borrow_mut() = None;
        self.chosen.set(None);
        self.widgets.canvas.set_texture(None);
        self.widgets.canvas.set_drawing(None);
        self.widgets.canvas.set_live(None);
        self.widgets.canvas.set_cropped_to(None);
        self.drag.take();
        self.dragging.set(false);
        self.previewing.set(false);
        self.cut_from.set(None);
        self.nudging.set(false);
        let Style { tool, crop_shape, .. } = Style::default();
        self.style.set(Style { tool, crop_shape, ..self.style.get() });
        self.frame(None);
    }

    // --- a copy --------------------------------------------------------------------------

    fn save_copy(self: &Rc<Self>) {
        let Some(copy) = self.copy_to_save() else { return };
        let path = &copy.path;
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let ending = edits::copy_ending(path);
        let name = format!("{}.{ending}", t!("edit.copy_name", name = stem));
        let dialog = gtk::FileDialog::builder()
            .title(t!("edit.save_title"))
            .modal(true)
            .initial_file(&gio::File::for_path(path.with_file_name(name)))
            .build();
        let e = self.clone();
        glib::spawn_future_local(async move {
            if let Some(to) = dialog.save_future(Some(&e.window)).await.ok().and_then(|f| f.path()) {
                e.save_copy_as(copy, to);
            }
        });
    }

    /// The picture and its edits as they are now.
    pub fn copy_to_save(&self) -> Option<CopyToSave> {
        self.open.borrow().as_ref().map(|o| CopyToSave {
            path: o.path.clone(),
            original: o.original.clone(),
            colours: o.colours.clone(),
            edits: o.history.now().clone(),
        })
    }

    pub fn save_copy_as(self: &Rc<Self>, copy: CopyToSave, to: PathBuf) {
        let CopyToSave { path, original, colours, edits } = copy;
        if same_file(&path, &to) {
            return self.organiser.tell(&t!("edit.same_file"));
        }
        let e = self.clone();
        self.organiser.run_to_end(|organiser| async move {
            let (target, drawn) = (to.clone(), edits.clone());
            let done = gio::spawn_blocking(move || save_drawn((*original).clone(), colours, &drawn, &target))
                .await
                .unwrap_or_else(|_| Err(t!("error.stumbled")));
            let name = name_of(&to);
            match done {
                Ok(()) => {
                    organiser.tell(&t!("edit.saved", name = name));
                    if let Some(o) = e.open.borrow_mut().as_mut().filter(|o| o.path == path) {
                        o.copied = Some(edits);
                    }
                }
                Err(error) => organiser.tell(&t!("error.file", name = name, error = error)),
            }
        });
    }
}

/// The picture for a screen of `screen` pixels: a large one no larger than it shows there, which takes
/// GTK a fraction of the time to draw.
fn texture_for(picture: &Arc<RgbaImage>, screen: (u32, u32)) -> gdk::Texture {
    match fitted(picture.dimensions(), picture.as_raw(), screen) {
        Some(smaller) => ui::texture(smaller),
        None => ui::texture(picture.clone()),
    }
}

/// The picture with its edits, in a file of its own.
fn save_drawn(
    mut picture: RgbaImage,
    colours: Option<ColourProfile>,
    edits: &Edits,
    to: &Path,
) -> Result<(), String> {
    if let Some(colours) = colours {
        colours.convert_to_srgb(&mut picture);
    }
    edits::save(&edits.draw(picture).map_err(|e| e.to_string())?, to)
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}
