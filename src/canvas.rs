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
            let filter = if scale >= 2.0 {
                gsk::ScalingFilter::Nearest
            } else if scale < 1.0 {
                gsk::ScalingFilter::Trilinear
            } else {
                gsk::ScalingFilter::Linear
            };
            let (tw, th) = (tex.width() as f64 * scale, tex.height() as f64 * scale);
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
        let tex = imp.texture.borrow();
        let tex = tex.as_ref()?;
        let (w, h) = (tex.width() as f64, tex.height() as f64);
        Some(if imp.turns.get() % 2 == 1 { (h, w) } else { (w, h) })
    }

    pub fn set_texture(&self, texture: Option<&gdk::Texture>) {
        let same_size = {
            let old = self.imp().texture.borrow();
            match (old.as_ref(), texture) {
                (Some(a), Some(b)) => a.width() == b.width() && a.height() == b.height(),
                _ => false,
            }
        };
        self.imp().texture.replace(texture.cloned());
        if same_size { self.queue_draw() } else { self.queue_resize() }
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
