//! The Crop tool. While it is chosen, dragging and the arrow keys change the crop. The whole picture
//! stays visible, dark where it is cropped away, so that the user can bring that part back.

use super::input::DragMotion;
use super::*;

/// What a drag does with the crop.
#[derive(Clone, Copy)]
pub(super) enum CropDragAction {
    /// A new one from here.
    New(Point),
    Move(PixelRect),
    /// It is sized by this corner.
    MoveCorner(PixelRect, usize),
}

impl Editor {
    /// The crop (the whole picture, if there is none) while the Crop tool is chosen and no item is; else
    /// None.
    pub(super) fn active_crop(&self) -> Option<PixelRect> {
        let is_crop_active = self.tool_options.get().tool == Tool::Crop && self.chosen_index.get().is_none();
        self.open_picture
            .borrow()
            .as_ref()
            .filter(|_| is_crop_active)
            .map(|open_picture| open_picture.history.current().visible_area())
    }

    pub(super) fn spoken_crop_description(&self, visible_area: PixelRect) -> String {
        let PixelRect { x, y, w, h } = visible_area;
        if self.picture_size() == Some((w, h)) {
            t!("edit.spoken_not_cropped", width = w, height = h)
        } else {
            t!("edit.spoken_crop", width = w, height = h, x = x, y = y)
        }
    }

    /// Adds a step: only this part of the picture shows from now on.
    fn crop_to(self: &Rc<Self>, visible_area: PixelRect, is_nudge: bool) {
        let Some(mut edits) = self.current_edits() else { return };
        edits.set_crop(visible_area);
        self.change_edits(edits, is_nudge);
        if !is_nudge {
            self.organiser.announce(&self.spoken_description());
        }
    }

    pub(super) fn remove_crop(self: &Rc<Self>) {
        if let Some((w, h)) = self.picture_size() {
            self.crop_to(PixelRect { x: 0, y: 0, w, h }, false);
        }
    }

    /// Return: crops to the middle, half as wide and high as what shows now, for those who don't use a
    /// pointer.
    pub(super) fn crop_to_middle_half(self: &Rc<Self>) {
        if let (Some(visible_area), Some(picture_size)) = (self.active_crop(), self.picture_size()) {
            self.crop_to(
                visible_area.middle_half().cut_to_shape(self.tool_options.get().crop_shape, picture_size),
                false,
            );
        }
    }

    /// Gives the crop the chosen shape. Each shape is cut from the crop as it was before the first one,
    /// so that trying several doesn't make it smaller each time.
    pub(super) fn cut_crop_to_shape(self: &Rc<Self>) {
        let (Some(visible_area), Some(picture_size)) = (self.active_crop(), self.picture_size()) else {
            return;
        };
        let uncut_crop = self.crop_before_shape.get().unwrap_or(visible_area);
        self.crop_to(uncut_crop.cut_to_shape(self.tool_options.get().crop_shape, picture_size), false);
        self.crop_before_shape.set(Some(uncut_crop));
    }

    /// An arrow key: moves the crop by so much, or sizes it by its lower right corner.
    pub(super) fn nudge_crop(self: &Rc<Self>, dx: f64, dy: f64, is_sizing: bool) {
        let (Some(visible_area), Some(picture_size)) = (self.active_crop(), self.picture_size()) else {
            return;
        };
        let new_area = if is_sizing {
            visible_area.grown_by(dx, dy, self.tool_options.get().crop_shape, picture_size)
        } else {
            visible_area.moved_by(dx, dy, picture_size)
        };
        self.crop_to(new_area, true);
    }

    pub(super) fn crop_corner_index_at(&self, point: Point, reach: f64) -> Option<usize> {
        let is_near = |corner: &Point| (corner.x - point.x).abs().max((corner.y - point.y).abs()) <= reach;
        self.active_crop()?.corners().iter().rposition(is_near)
    }

    /// Whether a drag from `point` moves the crop. It does from inside the crop, unless that is the whole
    /// picture.
    pub(super) fn can_move_crop_from(&self, point: Point) -> bool {
        let is_whole_picture = |area: PixelRect| self.picture_size() == Some((area.w, area.h));
        self.active_crop().is_some_and(|area| !is_whole_picture(area) && Rect::from(area).contains(point))
    }

    /// `reach`: how near a corner counts as on it, in the picture.
    pub(super) fn crop_drag_action_from(&self, point: Point, reach: f64) -> Option<CropDragAction> {
        let visible_area = self.active_crop()?;
        Some(match self.crop_corner_index_at(point, reach) {
            Some(corner_index) => CropDragAction::MoveCorner(visible_area, corner_index),
            None if self.can_move_crop_from(point) => CropDragAction::Move(visible_area),
            None => CropDragAction::New(point),
        })
    }

    /// The crop as the drag has it now.
    fn dragged_crop(&self, drag: &CropDragAction, motion: &DragMotion) -> Option<PixelRect> {
        let (picture_size, shape) = (self.picture_size()?, self.tool_options.get().crop_shape);
        // Shift: a square, as for the other tools.
        let shape =
            if motion.is_constrained && shape == CropShape::Free { CropShape::Ratio(1, 1) } else { shape };
        Some(match *drag {
            CropDragAction::New(from) => PixelRect::dragged_out(from, motion.position, shape, picture_size),
            CropDragAction::Move(area) => area.moved_by(motion.offset.0, motion.offset.1, picture_size),
            CropDragAction::MoveCorner(area, corner_index) => area.with_corner_at(
                corner_index,
                motion.move_point(area.corners()[corner_index]),
                shape,
                picture_size,
            ),
        })
    }

    pub(super) fn preview_crop(&self, drag: &CropDragAction, motion: &DragMotion) {
        if let Some(visible_area) = self.dragged_crop(drag, motion) {
            self.is_previewing.set(true);
            self.show_crop_area(visible_area, true);
        }
    }

    pub(super) fn end_crop_drag(self: &Rc<Self>, drag: &CropDragAction, motion: &DragMotion) {
        if let Some(visible_area) = self.dragged_crop(drag, motion) {
            self.crop_to(visible_area, false);
        }
    }

    pub(super) fn show_crop(&self) {
        let visible_area = self
            .open_picture
            .borrow()
            .as_ref()
            .map(|open_picture| open_picture.history.current().visible_area());
        if let Some(visible_area) = visible_area {
            self.show_crop_area(visible_area, self.active_crop().is_some());
        }
    }

    fn show_crop_area(&self, visible_area: PixelRect, is_active: bool) {
        let Some(picture_size) = self.picture_size() else { return };
        let rect = graphene::Rect::new(
            visible_area.x as f32,
            visible_area.y as f32,
            visible_area.w as f32,
            visible_area.h as f32,
        );
        let canvas = &self.widgets.canvas;
        canvas.set_crop_area((picture_size != (visible_area.w, visible_area.h)).then_some(rect));
        self.widgets.show_crop_size(visible_area);
        if is_active {
            let handles =
                visible_area.corners().map(|point| graphene::Point::new(point.x as f32, point.y as f32));
            canvas.set_resize_outline(ResizeOutline { area: Some(rect), handles: handles.to_vec() });
        }
    }
}
