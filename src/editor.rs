//! The edit page: quick edits on one picture (see `edits`). It lies over the grid or the viewer,
//! whichever opened it. Here: opening, undo and redo, showing, and leaving. In editor/: `build`
//! (widgets), `cropping`, `input` (pointer and keys), `tools` (what they make and how it looks) and
//! `writing` (text).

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

use crate::canvas::{Canvas, ResizeOutline};
use crate::fitted::{make_fitted, screen_size};
use crate::organise::{Change, Organiser};
use crate::{keys, ui};
use apertiph_core::colour_profile::ColourProfile;
use apertiph_core::decode;
use apertiph_core::edits::{
    self, Colour, Cover, CropShape, Edits, History, Item, Outline, Pen, PixelRect, Point, Rect,
};
use apertiph_core::fsx::name_of;
use apertiph_core::library::{self, SavedEdits};
use tools::{Tool, ToolOptions};

/// The picture being edited.
struct OpenPicture {
    path: PathBuf,
    /// The picture as it is in its file, and a texture of it for the screen (see `texture_for`).
    original_image: Arc<RgbaImage>,
    original_texture: gdk::Texture,
    colour_profile: Option<ColourProfile>,
    history: History,
    /// The edits that the library has, as far as this page knows. While the current ones are the same,
    /// Done has nothing to keep.
    library_edits: Edits,
    /// Done keeps the edits even if they are the same: the library's were made on another file than
    /// the one there now, or the library may have got others since.
    are_library_edits_outdated: bool,
    /// The library has edits that can't be used on this picture.
    has_unusable_edits: bool,
    /// The user chose to remove them; Done does it.
    must_remove_unusable_edits: bool,
    /// The file's fingerprint when it was read.
    fingerprint: String,
    /// The library can keep edits of this picture. If not, they can only be saved in a copy.
    is_in_library: bool,
    /// The edits last saved in a copy.
    last_copied_edits: Option<Edits>,
    /// The edits are on their way into the library.
    is_keeping_edits: bool,
}

/// What a copy is made of.
pub struct CopyToSave {
    path: PathBuf,
    original_image: Arc<RgbaImage>,
    colour_profile: Option<ColourProfile>,
    edits: Edits,
}

impl OpenPicture {
    /// Whether leaving would lose something.
    fn has_unfinished_edits(&self) -> bool {
        let current_edits = self.history.current();
        self.must_remove_unusable_edits
            || *current_edits != self.library_edits
                && (self.is_in_library || self.last_copied_edits.as_ref() != Some(current_edits))
    }
}

pub struct Editor {
    pub page: adw::NavigationPage,
    window: adw::ApplicationWindow,
    navigation_view: adw::NavigationView,
    conn: Rc<Connection>,
    pub organiser: Rc<Organiser>,
    widgets: build::Widgets,
    actions: gio::SimpleActionGroup,
    open_picture: RefCell<Option<OpenPicture>>,
    /// Counted up for each picture opened, and each time the hidden areas change. Work on another
    /// thread that was started for an earlier version is dropped when it is done.
    display_version: Cell<u64>,
    /// The hidden areas in the picture on the canvas, or in the one that is being made for it. None:
    /// there is no picture yet.
    canvas_hidden_areas: RefCell<Option<Vec<Item>>>,
    /// Another thread is covering them now.
    is_covering_hidden_areas: Cell<bool>,
    /// Runs while keys move something. When it ends, the page shows all the edits again.
    show_edits_timer: RefCell<Option<glib::SourceId>>,
    /// The chosen item's place among the items.
    chosen_index: Cell<Option<usize>>,
    tool_options: Cell<ToolOptions>,
    text_being_written: RefCell<Option<writing::TextBeingWritten>>,
    /// The crop before a shape was chosen for it. Each shape is cut from this one, so that the crop
    /// doesn't get smaller with every choice. None: the shape is cut from the crop as it is now.
    crop_before_shape: Cell<Option<PixelRect>>,
    /// What the drag under way does. None: there is no drag, or its picture was left.
    drag_action: RefCell<Option<input::DragAction>>,
    /// The pointer drags something. Keys do nothing meanwhile.
    is_dragging: Cell<bool>,
    /// The canvas shows an item or a crop that isn't in the edits yet (`preview_item`,
    /// `preview_crop`).
    is_previewing: Cell<bool>,
    /// The last step was a move by the keys. The next move by the keys becomes a part of it.
    is_last_step_nudge: Cell<bool>,
    /// Keys moved or sized something. The screen reader is told once no key has been pressed for a
    /// moment.
    has_unannounced_nudge: Cell<bool>,
    /// The question about unfinished edits is up.
    is_question_open: Cell<bool>,
}

impl Editor {
    pub fn new(
        window: &adw::ApplicationWindow,
        navigation_view: &adw::NavigationView,
        conn: Rc<Connection>,
        organiser: Rc<Organiser>,
    ) -> Rc<Self> {
        let (page, actions, widgets) = build::build_widgets();
        let editor = Rc::new(Editor {
            page,
            window: window.clone(),
            navigation_view: navigation_view.clone(),
            conn,
            organiser,
            widgets,
            actions,
            open_picture: RefCell::default(),
            display_version: Cell::new(0),
            canvas_hidden_areas: RefCell::default(),
            is_covering_hidden_areas: Cell::new(false),
            show_edits_timer: RefCell::default(),
            chosen_index: Cell::new(None),
            tool_options: Cell::default(),
            text_being_written: RefCell::default(),
            crop_before_shape: Cell::new(None),
            drag_action: RefCell::default(),
            is_dragging: Cell::new(false),
            is_previewing: Cell::new(false),
            is_last_step_nudge: Cell::new(false),
            has_unannounced_nudge: Cell::new(false),
            is_question_open: Cell::new(false),
        });
        editor.add_actions();
        editor.connect_input();
        let weak = Rc::downgrade(&editor);
        navigation_view.connect_pushed(move |_| {
            if let Some(editor) = weak.upgrade().filter(|editor| editor.is_page_showing()) {
                editor.widgets.canvas.grab_focus();
            }
        });
        let weak = Rc::downgrade(&editor);
        editor.organiser.connect_changed(move |change| {
            if let Some(editor) = weak.upgrade() {
                editor.follow_change(change);
            }
        });
        editor
    }

    /// Follows a change made elsewhere: the open picture's file has another name, or the library may have
    /// other edits of it. Done then keeps the edits on this page, for the file as it is now.
    fn follow_change(&self, change: &Change) {
        let mut borrowed = self.open_picture.borrow_mut();
        let Some(open_picture) = borrowed.as_mut() else { return };
        match change {
            Change::Files { moved, .. } | Change::Undone { moved, .. } => {
                let Some((_, new_path)) = moved.iter().find(|(old_path, _)| *old_path == open_picture.path)
                else {
                    return;
                };
                open_picture.path = new_path.clone();
                drop(borrowed);
                self.show_name(&name_of(new_path));
            }
            Change::Edited(path) if *path == open_picture.path => {
                open_picture.are_library_edits_outdated = true
            }
            Change::LibraryReplaced => open_picture.are_library_edits_outdated = true,
            _ => {}
        }
    }

    fn show_name(&self, name: &str) {
        self.widgets.title.set_subtitle(name);
        self.widgets.canvas.update_property(&[gtk::accessible::Property::Label(name)]);
        self.page.set_title(&t!("edit.page", name = name));
    }

    pub fn is_page_showing(&self) -> bool {
        self.navigation_view.visible_page().as_ref() == Some(&self.page)
    }

    /// The picture takes the focus.
    pub fn focus_page(&self) {
        self.widgets.canvas.grab_focus();
    }

    // --- opening -------------------------------------------------------------------------

    pub fn open(self: &Rc<Self>, path: PathBuf) {
        if self.is_page_showing() {
            return;
        }
        self.show_name(&name_of(&path));
        self.widgets.stack.set_visible_child_name("loading");
        self.chosen_index.set(None);
        self.update_controls();
        self.navigation_view.push(&self.page);

        let version = self.display_version.get() + 1;
        self.display_version.set(version);
        let weak = Rc::downgrade(self);
        self.organiser.when_not_busy(&path.clone(), move || {
            if let Some(editor) = weak.upgrade().filter(|editor| editor.display_version.get() == version) {
                // The toast that says that the file was turned.
                editor.organiser.dismiss_toasts();
                editor.read_picture(path, version);
            }
        });
    }

    fn read_picture(self: &Rc<Self>, path: PathBuf, version: u64) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let (picture_path, screen) = (path.clone(), screen_size());
            let read_result = gio::spawn_blocking(move || {
                let fingerprint = library::whole_file_fingerprint(&picture_path);
                let mut decoded = decode::decode(&picture_path)?;
                if decoded.frames.len() != 1 || decoded.is_long_animation {
                    return Err(t!("edit.animated"));
                }
                let image = Arc::new(decoded.frames.remove(0).image);
                Ok((texture_for(&image, screen), image, decoded.colour_profile, fingerprint))
            })
            .await
            .unwrap_or_else(|_| Err(t!("viewer.decoder_stopped")));
            let Some(editor) = weak.upgrade().filter(|editor| editor.display_version.get() == version) else {
                return;
            };
            match read_result {
                Ok((original_texture, image, colour_profile, fingerprint)) => {
                    editor.set_open_picture(path, original_texture, image, colour_profile, fingerprint)
                }
                Err(error) => {
                    editor.navigation_view.pop();
                    editor.organiser.tell_user(&error);
                }
            }
        });
    }

    fn set_open_picture(
        self: &Rc<Self>,
        path: PathBuf,
        original_texture: gdk::Texture,
        original_image: Arc<RgbaImage>,
        colour_profile: Option<ColourProfile>,
        fingerprint: String,
    ) {
        let picture_size = original_image.dimensions();
        let library_result = library::can_have_marks(&self.conn, &path).and_then(|is_in_library| {
            library::edits_of(&self.conn, &path).map(|saved_edits| (is_in_library, saved_edits))
        });
        let (is_in_library, saved_edits) = match library_result {
            Ok(found) => found,
            // It may have edits: better not to start over without them.
            Err(e) => {
                self.navigation_view.pop();
                return self.organiser.tell_user(&t!("error.library", error = e));
            }
        };
        let (mut library_edits, mut are_library_edits_outdated, mut has_unusable_edits) =
            (Edits::new(picture_size), false, false);
        if let Some(saved_edits) = saved_edits {
            match Edits::from_saved(&saved_edits, picture_size) {
                Ok(edits) => {
                    library_edits = edits;
                    are_library_edits_outdated = !saved_edits.were_made_on(&fingerprint);
                    if are_library_edits_outdated {
                        self.organiser.tell_user(&t!("edit.file_changed"));
                    }
                }
                Err(e) => {
                    has_unusable_edits = true;
                    self.organiser.tell_user(&t!("edit.earlier_dont_fit", error = e));
                }
            }
        }
        *self.open_picture.borrow_mut() = Some(OpenPicture {
            path,
            original_image,
            original_texture,
            colour_profile,
            history: History::new(library_edits.clone()),
            library_edits,
            are_library_edits_outdated,
            has_unusable_edits,
            must_remove_unusable_edits: false,
            fingerprint,
            is_in_library,
            last_copied_edits: None,
            is_keeping_edits: false,
        });
        self.show_current_edits();
        self.update_controls();
    }

    // --- the steps -----------------------------------------------------------------------

    /// The edits as they are now; None while nothing is open.
    fn current_edits(&self) -> Option<Edits> {
        self.open_picture.borrow().as_ref().map(|open_picture| open_picture.history.current().clone())
    }

    /// Adds a step: `edits` are the current ones from now on. `is_nudge`: a key moved or sized something.
    /// Such changes one after the other make one step.
    fn change_edits(self: &Rc<Self>, edits: Edits, is_nudge: bool) {
        {
            let mut borrowed = self.open_picture.borrow_mut();
            let Some(open_picture) =
                borrowed.as_mut().filter(|open_picture| *open_picture.history.current() != edits)
            else {
                return;
            };
            if is_nudge && self.is_last_step_nudge.get() {
                open_picture.history.replace_current(edits)
            } else {
                open_picture.history.add_step(edits)
            }
        }
        self.crop_before_shape.set(None);
        self.is_last_step_nudge.set(is_nudge);
        if is_nudge {
            if let Some((index, item)) = self.chosen_item() {
                self.preview_item(Some(index), &item);
            }
        } else {
            self.show_current_edits();
        }
        self.update_controls();
    }

    fn step_history(self: &Rc<Self>, undo_or_redo: fn(&mut History) -> bool) {
        let has_stepped = self
            .open_picture
            .borrow_mut()
            .as_mut()
            .is_some_and(|open_picture| undo_or_redo(&mut open_picture.history));
        if !has_stepped {
            return;
        }
        self.crop_before_shape.set(None);
        self.choose_item(None);
        self.show_current_edits();
    }

    /// The chosen item and its index.
    fn chosen_item(&self) -> Option<(usize, Item)> {
        let index = self.chosen_index.get()?;
        self.open_picture
            .borrow()
            .as_ref()?
            .history
            .current()
            .items
            .get(index)
            .map(|item| (index, item.clone()))
    }

    fn choose_item(&self, index: Option<usize>) {
        self.chosen_index.set(index);
        // The keys and the handles are now for the item, not for the crop, so the Crop tool is put away.
        if index.is_some() && self.tool_options.get().tool == Tool::Crop {
            self.tool_options.set(ToolOptions { tool: Tool::Select, ..self.tool_options.get() });
        }
        self.is_last_step_nudge.set(false);
        if let (Some((_, item)), Some(picture_size)) = (self.chosen_item(), self.picture_size()) {
            let mut options = self.tool_options.get();
            options.copy_from(&item, picture_size);
            self.tool_options.set(options);
        }
        self.update_controls();
        self.organiser.announce(&self.spoken_description());
    }

    /// The chosen item, or the crop while the Crop tool is chosen, in words for a screen reader.
    fn spoken_description(&self) -> String {
        if let Some(visible_area) = self.active_crop() {
            return self.spoken_crop_description(visible_area);
        }
        let Some((index, item)) = self.chosen_item() else { return t!("edit.spoken_none") };
        let item_name = match &item {
            Item::HiddenArea { cover: Cover::Blur(_), .. } => t!("edit.a_blur"),
            Item::HiddenArea { cover: Cover::Solid(_), .. } => t!("edit.a_solid"),
            Item::Text { text, .. } => t!("edit.a_text", text = text),
            Item::Freehand { .. } => t!("edit.a_drawing"),
            Item::Arrow { .. } => t!("edit.an_arrow"),
            Item::Shape { outline: Outline::Box(_), .. } => t!("edit.a_box"),
            Item::Shape { outline: Outline::Ellipse(_), .. } => t!("edit.an_ellipse"),
            Item::Shape { outline: Outline::Line(..), .. } => t!("edit.a_line"),
            Item::ForeignSvg(_) => return t!("edit.spoken_none"),
        };
        let editable_indices = self.editable_item_indices();
        let index = editable_indices
            .iter()
            .position(|editable_index| *editable_index == index)
            .map_or(0, |position| position + 1);
        let bounds = item.bounds().unwrap_or(Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 });
        let [width, height, x, y] = [bounds.w, bounds.h, bounds.x, bounds.y].map(f64::round);
        t!(
            "edit.spoken",
            what = item_name,
            index = index,
            count = editable_indices.len(),
            width = width,
            height = height,
            x = x,
            y = y
        )
    }

    /// The indices of the items that can be edited: all but another program's.
    fn editable_item_indices(&self) -> Vec<usize> {
        let borrowed = self.open_picture.borrow();
        let items = borrowed.as_ref().map_or(&[][..], |open_picture| &open_picture.history.current().items);
        (0..items.len()).filter(|&index| !matches!(items[index], Item::ForeignSvg(_))).collect()
    }

    /// Puts a new item on top.
    fn add_item(self: &Rc<Self>, item: Item) {
        let Some(mut edits) = self.current_edits() else { return };
        edits.items.push(item);
        self.change_edits(edits, false);
    }

    /// Puts a new item on top and chooses it.
    fn add_and_choose_item(self: &Rc<Self>, item: Item) {
        self.add_item(item);
        self.choose_item(self.current_edits().and_then(|edits| edits.items.len().checked_sub(1)));
    }

    /// Puts `item` in the place of the chosen one.
    fn replace_chosen_item(self: &Rc<Self>, item: Item, is_nudge: bool) {
        let (Some(index), Some(mut edits)) = (self.chosen_index.get(), self.current_edits()) else { return };
        if let Some(old_item) = edits.items.get_mut(index) {
            *old_item = item;
            self.change_edits(edits, is_nudge);
        }
    }

    fn delete_chosen(self: &Rc<Self>) {
        if self.active_crop().is_some() {
            return self.remove_crop();
        }
        let (Some((index, _)), Some(mut edits)) = (self.chosen_item(), self.current_edits()) else { return };
        edits.items.remove(index);
        self.change_edits(edits, false);
        self.choose_item(None);
    }

    fn choose_next_item(&self) {
        let editable_indices = self.editable_item_indices();
        let next_index = editable_indices
            .iter()
            .copied()
            .find(|index| self.chosen_index.get().is_none_or(|chosen_index| *index > chosen_index));
        if let Some(next_index) = next_index.or(editable_indices.first().copied()) {
            self.choose_item(Some(next_index));
        }
    }

    /// Chooses the tool that makes the next item.
    fn choose_tool(&self, tool: Tool) {
        self.tool_options.set(ToolOptions { tool, ..self.tool_options.get() });
        self.choose_item(None);
        // The tool's keys work from the canvas, such as Return, which puts a new item in the middle.
        self.widgets.canvas.grab_focus();
    }

    /// A choice in the bar, such as a colour: for the chosen item and the ones made after it.
    fn set_tool_option(self: &Rc<Self>, option: &str, choice: &str) {
        let Some(picture_size) = self.picture_size() else { return };
        let mut options = self.tool_options.get();
        let mut chosen_item = self.chosen_item().map(|(_, item)| item);
        options.set_option(option, choice, chosen_item.as_mut(), picture_size);
        self.tool_options.set(options);
        if option == "crop-shape" {
            self.cut_crop_to_shape();
        }
        if let Some(item) = chosen_item {
            self.replace_chosen_item(item, false);
        }
        self.update_controls();
    }

    /// Return: opens the chosen text for writing, or else puts what the tool makes in the middle of the
    /// picture, for those who don't use a pointer.
    fn place_in_middle(self: &Rc<Self>) {
        if self.write_in_chosen_text() {
            return;
        }
        let (Some(picture_size), options) = (self.picture_size(), self.tool_options.get()) else { return };
        if options.tool == Tool::Crop {
            return self.crop_to_middle_half();
        }
        let (w, h) = (f64::from(picture_size.0), f64::from(picture_size.1));
        if options.tool == Tool::Text {
            return self
                .open_text_field(None, options.new_text(Point::new(w * 0.375, h / 2.0), picture_size));
        }
        let (item_width, item_height) = ((w / 4.0).round().max(1.0), (h / 4.0).round().max(1.0));
        let top_left = Point::new(((w - item_width) / 2.0).round(), ((h - item_height) / 2.0).round());
        if let Some(item) = options.new_item(
            top_left,
            Point::new(top_left.x + item_width, top_left.y + item_height),
            picture_size,
        ) {
            self.add_and_choose_item(item);
        }
    }

    /// Takes all edits away, also ones that can't be used.
    fn remove_all_edits(self: &Rc<Self>) {
        let picture_size = {
            let mut borrowed = self.open_picture.borrow_mut();
            let Some(open_picture) = borrowed.as_mut() else { return };
            open_picture.must_remove_unusable_edits |= std::mem::take(&mut open_picture.has_unusable_edits);
            open_picture.history.current().picture_size
        };
        self.chosen_index.set(None);
        self.change_edits(Edits::new(picture_size), false);
        self.update_controls();
    }

    // --- showing -------------------------------------------------------------------------

    /// The size of the open picture, in pixels; None while nothing is open.
    fn picture_size(&self) -> Option<(u32, u32)> {
        self.open_picture.borrow().as_ref().map(|open_picture| open_picture.history.current().picture_size)
    }

    /// Shows the edits as they are now, and ends a preview.
    fn show_current_edits(self: &Rc<Self>) {
        if let Some(edits) = self.current_edits() {
            self.stop_show_edits_timer();
            self.is_previewing.set(false);
            self.widgets.canvas.set_preview_drawing(None);
            self.show_overlay(&edits);
            self.update_hidden_areas();
        }
    }

    /// If a preview is showing, ends it and shows the edits as they are now.
    fn end_preview(self: &Rc<Self>) {
        if self.is_previewing.get() {
            self.show_current_edits();
            self.update_controls();
        }
    }

    /// Shows the items that lie on top of the picture.
    fn show_overlay(&self, edits: &Edits) {
        match edits.overlay_drawing() {
            Ok(drawing) => self.widgets.canvas.set_drawing(drawing),
            Err(e) => self.organiser.tell_user(&e.to_string()),
        }
    }

    /// Shows `item` as it is so far, while it is dragged, written or moved by the keys. `index`: the item
    /// that it replaces; None: a new one. It lies above all the others meanwhile, so that they needn't be
    /// drawn again. A hidden area shows only as its frame.
    fn preview_item(&self, index: Option<usize>, item: &Item) {
        self.show_resize_outline(Some(item));
        let is_first_preview = !self.is_previewing.replace(true);
        let Some(mut edits) = self.current_edits().filter(|_| !matches!(item, Item::HiddenArea { .. }))
        else {
            return;
        };
        if is_first_preview && index.is_some_and(|index| index < edits.items.len()) {
            index.map(|index| edits.items.remove(index));
            self.show_overlay(&edits);
        }
        edits.items = vec![item.clone()];
        match edits.overlay_drawing() {
            Ok(drawing) => self.widgets.canvas.set_preview_drawing(drawing),
            Err(e) => self.organiser.tell_user(&e.to_string()),
        }
    }

    /// Shows the edits once no key has moved anything for a moment.
    fn show_edits_after_last_nudge(self: &Rc<Self>) {
        self.stop_show_edits_timer();
        let weak = Rc::downgrade(self);
        let timer_id = glib::timeout_add_local_once(Duration::from_millis(150), move || {
            let Some(editor) = weak.upgrade() else { return };
            editor.show_edits_timer.take();
            if editor.has_unannounced_nudge.take() {
                editor.organiser.announce(&editor.spoken_description());
            }
            // A drag, or the writing of a text, shows the edits itself when it ends.
            if !editor.is_dragging.get() && editor.text_being_written.borrow().is_none() {
                editor.show_current_edits();
            }
        });
        *self.show_edits_timer.borrow_mut() = Some(timer_id);
    }

    fn stop_show_edits_timer(&self) {
        self.has_unannounced_nudge.set(false);
        if let Some(timer_id) = self.show_edits_timer.take() {
            timer_id.remove();
        }
    }

    /// Covers the hidden areas in the picture on the canvas, if they have changed.
    fn update_hidden_areas(self: &Rc<Self>) {
        let Some(mut edits) = self.current_edits() else { return };
        edits.items.retain(|item| matches!(item, Item::HiddenArea { .. }));
        if self.canvas_hidden_areas.borrow().as_ref() == Some(&edits.items) {
            return;
        }
        *self.canvas_hidden_areas.borrow_mut() = Some(edits.items);
        self.display_version.set(self.display_version.get() + 1);
        self.cover_hidden_areas();
    }

    /// Covers `canvas_hidden_areas` in the picture, off the main thread. Only one thread does this at a time.
    /// If they have changed when it is done, it is done again with the latest.
    fn cover_hidden_areas(self: &Rc<Self>) {
        let (Some(hidden_areas), Some((original_image, original_texture))) = (
            self.canvas_hidden_areas.borrow().clone(),
            self.open_picture.borrow().as_ref().map(|open_picture| {
                (open_picture.original_image.clone(), open_picture.original_texture.clone())
            }),
        ) else {
            return;
        };
        if hidden_areas.is_empty() {
            return self.show_texture(&original_texture);
        }
        if self.is_covering_hidden_areas.replace(true) {
            return;
        }
        let version = self.display_version.get();
        let mut edits = Edits::new(original_image.dimensions());
        edits.items = hidden_areas;
        let (weak, screen) = (Rc::downgrade(self), screen_size());
        glib::spawn_future_local(async move {
            let covering_result = gio::spawn_blocking(move || {
                let mut image = (*original_image).clone();
                edits.cover_hidden_areas(&mut image);
                texture_for(&Arc::new(image), screen)
            })
            .await;
            let Some(editor) = weak.upgrade() else { return };
            editor.is_covering_hidden_areas.set(false);
            if editor.display_version.get() != version {
                return editor.cover_hidden_areas(); // changed since
            }
            match covering_result {
                Ok(texture) => editor.show_texture(&texture),
                Err(_) => {
                    // The covers from before would say more is hidden than is.
                    *editor.canvas_hidden_areas.borrow_mut() = None;
                    editor.show_texture(&original_texture);
                    editor.organiser.tell_user(&t!("error.stumbled"));
                }
            }
        });
    }

    fn show_texture(&self, texture: &gdk::Texture) {
        let widgets = &self.widgets;
        if let Some(picture_size) = self.picture_size() {
            widgets.canvas.set_fitted_texture(texture, picture_size);
        }
        if widgets.stack.visible_child_name().as_deref() != Some("picture") {
            widgets.stack.set_visible_child_name("picture");
            widgets.canvas.grab_focus();
        }
    }

    /// The frame around `item`, or none.
    fn show_resize_outline(&self, item: Option<&Item>) {
        let bounds = item.filter(|item| !item.is_line()).and_then(Item::bounds);
        let handles = item.map(Item::handles).unwrap_or_default();
        self.widgets.canvas.set_resize_outline(ResizeOutline {
            area: bounds
                .map(|rect| graphene::Rect::new(rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32)),
            handles: handles
                .iter()
                .map(|point| graphene::Point::new(point.x as f32, point.y as f32))
                .collect(),
        });
    }

    /// Brings the frame, the crop, the actions and the buttons up to date. Only what can be done now
    /// shows.
    fn update_controls(&self) {
        let chosen_item = self.chosen_item().map(|(_, item)| item);
        let (is_writing_text, options) =
            (self.text_being_written.borrow().is_some(), self.tool_options.get());
        if !is_writing_text {
            self.show_resize_outline(chosen_item.as_ref());
        }
        self.show_crop();
        self.widgets
            .canvas
            .update_property(&[gtk::accessible::Property::Description(&self.spoken_description())]);
        let borrowed = self.open_picture.borrow();
        let open_picture = borrowed.as_ref();
        let history = open_picture.map(|open_picture| &open_picture.history);
        let is_in_library = open_picture.is_some_and(|open_picture| open_picture.is_in_library);
        let has_edits = history.is_some_and(|history| !history.current().is_empty());
        let has_removable_edits =
            has_edits || open_picture.is_some_and(|open_picture| open_picture.has_unusable_edits);
        if !has_edits {
            self.widgets.move_focus_from_save();
        }
        // Not while writing, which has its own keys.
        let set_enabled = |name: &str, is_possible: bool| {
            ui::set_action_enabled(&self.actions, name, is_possible && !is_writing_text)
        };
        set_enabled("undo", history.is_some_and(History::can_undo));
        set_enabled("redo", history.is_some_and(History::can_redo));
        let is_cropped = history.is_some_and(|history| history.current().crop.is_some());
        let is_cropping = options.tool == Tool::Crop;
        set_enabled("delete", chosen_item.is_some() || is_cropping && is_cropped);
        let can_place_item =
            !matches!(options.tool, Tool::Select | Tool::Draw) && !(is_cropping && is_cropped);
        set_enabled(
            "put",
            open_picture.is_some() && (can_place_item || matches!(chosen_item, Some(Item::Text { .. }))),
        );
        for (tool_name, _) in tools::TOOLS {
            set_enabled(tool_name, open_picture.is_some());
        }
        set_enabled("next", !self.editable_item_indices().is_empty());
        set_enabled("save-copy", has_edits);
        set_enabled("remove", has_removable_edits);
        set_enabled("done", is_in_library);
        for (option, choice) in options.chosen_names() {
            self.actions.change_action_state(option, &choice.to_variant());
        }
        // The chosen item's choices, else the tool's.
        self.widgets
            .show_choices(open_picture.map(|_| chosen_item.as_ref().map_or(options.tool, tools::tool_for)));
        self.widgets.update(build::PageState {
            is_open: open_picture.is_some(),
            is_in_library,
            has_edits,
            has_removable_edits,
        });
    }

    // --- leaving -------------------------------------------------------------------------

    pub fn has_unfinished_edits(&self) -> bool {
        let is_writing_text = self.text_being_written.borrow().is_some();
        self.is_page_showing()
            && (is_writing_text
                || self.open_picture.borrow().as_ref().is_some_and(OpenPicture::has_unfinished_edits))
    }

    /// Keeps the edits in the library, off the main thread, and leaves the page. Edits made while it is
    /// at work are kept too. Then calls `then` with whether the page was left. (If the edits couldn't be
    /// kept, the user was told.)
    fn keep_edits_and_leave(self: &Rc<Self>, then: impl FnOnce(bool) + 'static) {
        let (path, saved_edits, weak_original_image, kept_edits) = {
            let mut borrowed = self.open_picture.borrow_mut();
            let Some(open_picture) = borrowed.as_mut() else { return then(!self.is_page_showing()) };
            if open_picture.is_keeping_edits {
                return then(false); // the call before this one leaves the page
            }
            let current_edits = open_picture.history.current().clone();
            if current_edits == open_picture.library_edits
                && !open_picture.are_library_edits_outdated
                && !open_picture.must_remove_unusable_edits
            {
                drop(borrowed);
                self.navigation_view.pop();
                return then(true);
            }
            open_picture.is_keeping_edits = true;
            let saved_edits =
                SavedEdits { svg: current_edits.to_svg(None), fingerprint: open_picture.fingerprint.clone() };
            (
                open_picture.path.clone(),
                (!current_edits.is_empty()).then_some(saved_edits),
                Arc::downgrade(&open_picture.original_image),
                current_edits,
            )
        };
        let weak = Rc::downgrade(self);
        self.organiser.save_edits(&path, saved_edits, move |is_kept| {
            let Some(editor) = weak.upgrade() else { return then(is_kept) };
            {
                let mut borrowed = editor.open_picture.borrow_mut();
                // The page may have been left meanwhile, and may show another picture now. That one
                // isn't touched.
                let same_picture = borrowed.as_mut().filter(|open_picture| {
                    Arc::as_ptr(&open_picture.original_image) == weak_original_image.as_ptr()
                });
                let Some(open_picture) = same_picture else {
                    drop(borrowed);
                    return then(!editor.is_page_showing());
                };
                open_picture.is_keeping_edits = false;
                if is_kept {
                    (
                        open_picture.library_edits,
                        open_picture.are_library_edits_outdated,
                        open_picture.must_remove_unusable_edits,
                    ) = (kept_edits, false, false);
                }
            }
            if is_kept { editor.keep_edits_and_leave(then) } else { then(false) }
        });
    }

    fn finish_editing(self: &Rc<Self>) {
        self.keep_edits_and_leave(|_| {});
    }

    /// Leaves the page, but asks first if edits would be lost. Then calls `then` with whether the page
    /// was left: at once, with true, if it wasn't showing.
    pub fn ask_and_leave(self: &Rc<Self>, then: impl FnOnce(bool) + 'static) {
        if !self.is_page_showing() {
            return then(true);
        }
        self.finish_text();
        if !self.has_unfinished_edits() {
            self.navigation_view.pop();
            return then(true);
        }
        if self.is_question_open.replace(true) {
            return then(false);
        }
        let is_in_library =
            self.open_picture.borrow().as_ref().is_some_and(|open_picture| open_picture.is_in_library);
        let (title, body) = if is_in_library {
            (t!("edit.leave_title"), t!("edit.leave_body_keep"))
        } else {
            (t!("edit.leave_title_copy"), t!("edit.leave_body_copy"))
        };
        let dialog = adw::AlertDialog::new(Some(&title), Some(&body));
        dialog.add_responses(&[("stay", &t!("edit.keep_editing")), ("discard", &t!("edit.discard"))]);
        dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("stay"));
        dialog.set_close_response("stay");
        if is_in_library {
            dialog.add_response("keep", &t!("edit.keep"));
            dialog.set_response_appearance("keep", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("keep"));
        }
        ui::wrap_button_labels(&dialog);
        let editor = self.clone();
        glib::spawn_future_local(async move {
            let answer = dialog.choose_future(Some(&editor.window)).await;
            editor.is_question_open.set(false);
            let finish_leaving = {
                let editor = editor.clone();
                move |was_left: bool| {
                    if !was_left && editor.is_page_showing() {
                        editor.widgets.canvas.grab_focus();
                    }
                    then(was_left);
                }
            };
            match answer.as_str() {
                "keep" => editor.keep_edits_and_leave(finish_leaving),
                "discard" => {
                    if editor.is_page_showing() {
                        editor.navigation_view.pop();
                    }
                    finish_leaving(true);
                }
                _ => finish_leaving(false),
            }
        });
    }

    /// As `ask_and_leave`, but calls `then` only if the page was left.
    pub fn leave_and_then(self: &Rc<Self>, then: impl FnOnce() + 'static) {
        self.ask_and_leave(|was_left| {
            if was_left {
                then();
            }
        });
    }

    /// For when the page has been left: frees the picture, and forgets all that belonged to it. (The
    /// chosen colour, size and the like stay for the next picture.)
    pub fn release_picture(&self) {
        self.display_version.set(self.display_version.get() + 1);
        self.stop_show_edits_timer();
        if let Some(popover) =
            self.text_being_written.take().map(|text_being_written| text_being_written.popover)
        {
            popover.unparent();
        }
        *self.open_picture.borrow_mut() = None;
        *self.canvas_hidden_areas.borrow_mut() = None;
        self.chosen_index.set(None);
        self.widgets.canvas.set_texture(None);
        self.widgets.canvas.set_drawing(None);
        self.widgets.canvas.set_preview_drawing(None);
        self.widgets.canvas.set_crop_area(None);
        self.drag_action.take();
        self.is_dragging.set(false);
        self.is_previewing.set(false);
        self.crop_before_shape.set(None);
        self.is_last_step_nudge.set(false);
        let ToolOptions { tool, crop_shape, .. } = ToolOptions::default();
        self.tool_options.set(ToolOptions { tool, crop_shape, ..self.tool_options.get() });
        self.show_resize_outline(None);
    }

    // --- a copy --------------------------------------------------------------------------

    fn ask_where_to_save_copy(self: &Rc<Self>) {
        let Some(copy) = self.copy_to_save() else { return };
        let path = &copy.path;
        let stem = apertiph_core::fsx::stem_of(path);
        let extension = edits::copy_extension(path);
        let suggested_name = format!("{}.{extension}", t!("edit.copy_name", name = stem));
        let dialog = gtk::FileDialog::builder()
            .title(t!("edit.save_title"))
            .modal(true)
            .initial_file(&gio::File::for_path(path.with_file_name(suggested_name)))
            .build();
        let editor = self.clone();
        glib::spawn_future_local(async move {
            if let Some(copy_path) =
                dialog.save_future(Some(&editor.window)).await.ok().and_then(|file| file.path())
            {
                editor.save_copy_as(copy, copy_path);
            }
        });
    }

    /// The picture and its edits as they are now.
    pub fn copy_to_save(&self) -> Option<CopyToSave> {
        self.open_picture.borrow().as_ref().map(|open_picture| CopyToSave {
            path: open_picture.path.clone(),
            original_image: open_picture.original_image.clone(),
            colour_profile: open_picture.colour_profile.clone(),
            edits: open_picture.history.current().clone(),
        })
    }

    pub fn save_copy_as(self: &Rc<Self>, copy: CopyToSave, copy_path: PathBuf) {
        let CopyToSave { path, original_image, colour_profile, edits } = copy;
        if is_same_file(&path, &copy_path) {
            return self.organiser.tell_user(&t!("edit.same_file"));
        }
        let editor = self.clone();
        self.organiser.run_to_end(|organiser| async move {
            let (target, edits_to_draw) = (copy_path.clone(), edits.clone());
            let save_result = gio::spawn_blocking(move || {
                save_with_edits((*original_image).clone(), colour_profile, &edits_to_draw, &target)
            })
            .await
            .unwrap_or_else(|_| Err(t!("error.stumbled")));
            let name = name_of(&copy_path);
            match save_result {
                Ok(()) => {
                    organiser.tell_user(&t!("edit.saved", name = name));
                    if let Some(open_picture) = editor
                        .open_picture
                        .borrow_mut()
                        .as_mut()
                        .filter(|open_picture| open_picture.path == path)
                    {
                        open_picture.last_copied_edits = Some(edits);
                    }
                }
                Err(error) => organiser.tell_user(&t!("error.file", name = name, error = error)),
            }
        });
    }
}

/// A texture of `image` for a screen of `screen` pixels. A large picture is made no larger than it shows
/// there: GTK then draws it in a fraction of the time.
fn texture_for(image: &Arc<RgbaImage>, screen: (u32, u32)) -> gdk::Texture {
    match make_fitted(image.dimensions(), image.as_raw(), screen) {
        Some(smaller) => ui::texture(smaller),
        None => ui::texture(image.clone()),
    }
}

/// The picture with its edits, in a file of its own.
fn save_with_edits(
    mut image: RgbaImage,
    colour_profile: Option<ColourProfile>,
    edits: &Edits,
    target: &Path,
) -> Result<(), String> {
    if let Some(colour_profile) = colour_profile {
        colour_profile.convert_to_srgb(&mut image);
    }
    edits::save_copy(&edits.draw_on(image).map_err(|e| e.to_string())?, target)
}

fn is_same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}
