//! The widget that draws one picture: fitted to the view, or at a set scale inside a
//! scrolled window, turned by quarter turns.

use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

use crate::zoom;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Canvas {
        pub texture: RefCell<Option<gdk::Texture>>,
        /// The picture's size in its own pixels: the texture may be a smaller one of it.
        pub size: Cell<(u32, u32)>,
        /// None: fit to the view.
        pub zoom: Cell<Option<f64>>,
        /// Quarter turns clockwise.
        pub turns: Cell<u32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Canvas {
        const NAME: &'static str = "SnapsCanvas";
        type Type = super::Canvas;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("snaps-canvas");
            klass.set_accessible_role(gtk::AccessibleRole::Img);
        }
    }

    impl ObjectImpl for Canvas {}

    impl WidgetImpl for Canvas {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            match (self.zoom.get(), self.obj().image_size()) {
                (Some(z), Some((w, h))) => {
                    let len = if orientation == gtk::Orientation::Horizontal { w } else { h };
                    let px = (len * z).ceil() as i32;
                    (px, px, -1, -1)
                }
                _ => (0, 0, -1, -1),
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let Some(tex) = self.texture.borrow().clone() else { return };
            let Some((w, h)) = obj.image_size() else { return };
            let (vw, vh) = (obj.width() as f64, obj.height() as f64);
            let scale = self.zoom.get().unwrap_or_else(|| zoom::fit_scale(w, h, vw, vh));
            let (dw, dh) = (w * scale, h * scale);
            // Whole pixels for the picture's corner, so 1:1 stays sharp.
            let x = ((vw - dw) / 2.0).max(0.0).round();
            let y = ((vh - dh) / 2.0).max(0.0).round();
            let (iw, ih) = self.size.get();
            let (tw, th) = (iw as f64 * scale, ih as f64 * scale);
            let filter = if scale >= 2.0 && obj.has_every_pixel() {
                gsk::ScalingFilter::Nearest
            } else if tw < tex.width() as f64 {
                gsk::ScalingFilter::Trilinear
            } else {
                gsk::ScalingFilter::Linear
            };
            snapshot.save();
            snapshot.translate(&graphene::Point::new((x + dw / 2.0) as f32, (y + dh / 2.0) as f32));
            snapshot.rotate(90.0 * self.turns.get() as f32);
            let rect = graphene::Rect::new((-tw / 2.0) as f32, (-th / 2.0) as f32, tw as f32, th as f32);
            snapshot.append_scaled_texture(&tex, filter, &rect);
            snapshot.restore();
        }
    }
}

glib::wrapper! {
    pub struct Canvas(ObjectSubclass<imp::Canvas>) @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Canvas {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl Canvas {
    /// The picture's size as shown, after turning; None without a picture.
    pub fn image_size(&self) -> Option<(f64, f64)> {
        let imp = self.imp();
        imp.texture.borrow().as_ref()?;
        let (w, h) = imp.size.get();
        let (w, h) = (w as f64, h as f64);
        Some(if imp.turns.get() % 2 == 1 { (h, w) } else { (w, h) })
    }

    pub fn set_texture(&self, texture: Option<&gdk::Texture>) {
        self.replace(texture, texture.map_or((0, 0), |t| (t.width() as u32, t.height() as u32)));
    }

    /// A picture of `size` pixels, by a smaller texture of it: enough for the fitted view.
    pub fn set_fitted(&self, texture: &gdk::Texture, size: (u32, u32)) {
        self.replace(Some(texture), size);
    }

    fn replace(&self, texture: Option<&gdk::Texture>, size: (u32, u32)) {
        let imp = self.imp();
        let had_one = imp.texture.replace(texture.cloned()).is_some();
        let is_same_size = imp.size.replace(size) == size && had_one && texture.is_some();
        if is_same_size { self.queue_draw() } else { self.queue_resize() }
    }

    /// The texture holds the picture's every pixel.
    pub fn has_every_pixel(&self) -> bool {
        let imp = self.imp();
        imp.texture.borrow().as_ref().is_some_and(|t| t.width() as u32 == imp.size.get().0)
    }

    /// Whether the texture has as many pixels as the view shows now. A smaller one was made for the
    /// screens there were then: a larger one may have come since.
    pub fn has_enough_pixels(&self) -> bool {
        let (Some(tex), Some((w, h))) = (self.imp().texture.borrow().clone(), self.image_size()) else {
            return true;
        };
        if self.width() == 0 || self.height() == 0 {
            return true; // Not on screen yet.
        }
        let scale =
            self.zoom().unwrap_or_else(|| zoom::fit_scale(w, h, self.width() as f64, self.height() as f64));
        let per_unit = self.native().and_then(|n| n.surface()).map_or(1.0, |s| s.scale());
        self.has_every_pixel()
            || zoom::is_enough(tex.width() as u32, self.imp().size.get().0 as f64 * scale, per_unit)
    }

    pub fn zoom(&self) -> Option<f64> {
        self.imp().zoom.get()
    }

    pub fn set_zoom(&self, zoom: Option<f64>) {
        self.imp().zoom.set(zoom.map(zoom::clamp));
        self.queue_resize();
    }

    pub fn turns(&self) -> u32 {
        self.imp().turns.get()
    }

    pub fn set_turns(&self, turns: u32) {
        self.imp().turns.set(turns % 4);
        self.queue_resize();
    }
}
