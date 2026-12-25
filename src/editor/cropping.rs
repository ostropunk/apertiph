//! The Crop tool: while it is in hand, dragging and the arrows are for the crop. The whole picture
//! stays in sight, dark where it is taken away, so it can be had back.

use super::input::Way;
use super::*;

/// What a drag does with the crop.
#[derive(Clone, Copy)]
pub(super) enum CropDrag {
    /// A new one from here.
    New(Point),
    Move(Area),
    /// It is sized by this corner.
    Corner(Area, usize),
}

impl Editor {
    /// The part of the picture that shows, while the Crop tool is in hand.
    pub(super) fn crop_in_hand(&self) -> Option<Area> {
        let is_in_hand = self.style.get().tool == Tool::Crop && self.chosen.get().is_none();
        self.open.borrow().as_ref().filter(|_| is_in_hand).map(|o| o.history.now().shown())
    }

    pub(super) fn spoken_crop(&self, shown: Area) -> String {
        let Area { x, y, w, h } = shown;
        if self.size() == Some((w, h)) {
            t!("edit.spoken_not_cropped", width = w, height = h)
        } else {
            t!("edit.spoken_crop", width = w, height = h, x = x, y = y)
        }
    }

    /// A step: only this part shows from now on.
    fn crop_to(self: &Rc<Self>, shown: Area, nudge: bool) {
        let Some(mut edits) = self.now() else { return };
        edits.set_crop(shown);
        self.change(edits, nudge);
        if !nudge {
            self.organiser.announce(&self.spoken());
        }
    }

    pub(super) fn remove_crop(self: &Rc<Self>) {
        if let Some((w, h)) = self.size() {
            self.crop_to(Area { x: 0, y: 0, w, h }, false);
        }
    }

    /// Return: half of the picture, in its middle, for those who don't drag it out.
    pub(super) fn crop_in_the_middle(self: &Rc<Self>) {
        if let (Some(shown), Some(size)) = (self.crop_in_hand(), self.size()) {
            self.crop_to(shown.middle().cut_to(self.style.get().crop_shape, size), false);
        }
    }

    /// The shape was chosen: the crop takes it. Choosing among shapes doesn't make it smaller each
    /// time.
    pub(super) fn cut_crop(self: &Rc<Self>) {
        let (Some(shown), Some(size)) = (self.crop_in_hand(), self.size()) else { return };
        let from = self.cut_from.get().unwrap_or(shown);
        self.crop_to(from.cut_to(self.style.get().crop_shape, size), false);
        self.cut_from.set(Some(from));
    }

    /// An arrow key: moves the crop by so much, or sizes it by its lower right corner.
    pub(super) fn nudge_crop(self: &Rc<Self>, dx: f64, dy: f64, is_sizing: bool) {
        let (Some(shown), Some(size)) = (self.crop_in_hand(), self.size()) else { return };
        let to = if is_sizing {
            shown.grown_by(dx, dy, self.style.get().crop_shape, size)
        } else {
            shown.moved_by(dx, dy, size)
        };
        self.crop_to(to, true);
    }

    pub(super) fn crop_corner_at(&self, p: Point, reach: f64) -> Option<usize> {
        let near = |c: &Point| (c.x - p.x).abs().max((c.y - p.y).abs()) <= reach;
        self.crop_in_hand()?.corners().iter().rposition(near)
    }

    /// Whether a drag from `p` moves the crop: from inside it, unless it is all of the picture.
    pub(super) fn is_on_crop(&self, p: Point) -> bool {
        let is_whole = |a: Area| self.size() == Some((a.w, a.h));
        self.crop_in_hand().is_some_and(|a| !is_whole(a) && Rect::from(a).contains(p))
    }

    /// `reach`: how near a corner counts as on it, in the picture.
    pub(super) fn crop_drag_from(&self, p: Point, reach: f64) -> Option<CropDrag> {
        let shown = self.crop_in_hand()?;
        Some(match self.crop_corner_at(p, reach) {
            Some(nr) => CropDrag::Corner(shown, nr),
            None if self.is_on_crop(p) => CropDrag::Move(shown),
            None => CropDrag::New(p),
        })
    }

    /// The crop as the drag has it now.
    fn dragged_crop(&self, drag: &CropDrag, way: &Way) -> Option<Area> {
        let (size, shape) = (self.size()?, self.style.get().crop_shape);
        // Shift: a square, as for the other tools.
        let shape = if way.even && shape == CropShape::Free { CropShape::Sides(1, 1) } else { shape };
        Some(match *drag {
            CropDrag::New(from) => Area::dragged_out(from, way.to, shape, size),
            CropDrag::Move(area) => area.moved_by(way.by.0, way.by.1, size),
            CropDrag::Corner(area, nr) => area.with_corner(nr, way.moved(area.corners()[nr]), shape, size),
        })
    }

    pub(super) fn preview_crop(&self, drag: &CropDrag, way: &Way) {
        if let Some(shown) = self.dragged_crop(drag, way) {
            self.previewing.set(true);
            self.show_crop_as(shown, true);
        }
    }

    pub(super) fn end_crop_drag(self: &Rc<Self>, drag: &CropDrag, way: &Way) {
        if let Some(shown) = self.dragged_crop(drag, way) {
            self.crop_to(shown, false);
        }
    }

    pub(super) fn show_crop(&self) {
        let shown = self.open.borrow().as_ref().map(|o| o.history.now().shown());
        if let Some(shown) = shown {
            self.show_crop_as(shown, self.crop_in_hand().is_some());
        }
    }

    fn show_crop_as(&self, shown: Area, is_in_hand: bool) {
        let Some(size) = self.size() else { return };
        let r = graphene::Rect::new(shown.x as f32, shown.y as f32, shown.w as f32, shown.h as f32);
        let canvas = &self.widgets.canvas;
        canvas.set_cropped_to((size != (shown.w, shown.h)).then_some(r));
        self.widgets.show_crop_size(shown);
        if is_in_hand {
            let handles = shown.corners().map(|p| graphene::Point::new(p.x as f32, p.y as f32));
            canvas.set_frame(Frame { around: Some(r), handles: handles.to_vec() });
        }
    }
}
