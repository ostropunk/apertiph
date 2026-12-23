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
        /// A frame drawn on top, in the picture's pixels (the edit page's chosen item).
        pub frame: Cell<Option<graphene::Rect>>,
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
            let Some((x, y, scale)) = obj.placement() else { return };
            let (dw, dh) = (w * scale, h * scale);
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
            if let Some(f) = self.frame.get() {
                let s = scale as f32;
                draw_frame(snapshot, f.scale(s, s).offset_r(x as f32, y as f32));
            }
        }
    }
}

/// A line around `r` with a square on each corner: amber between black, so it stands out on any
/// picture by its brightness alone.
fn draw_frame(snapshot: &gtk::Snapshot, r: graphene::Rect) {
    let amber = gdk::RGBA::new(1.0, 0.69, 0.0, 1.0);
    let border = |r: &graphene::Rect, width: f32, colour: gdk::RGBA| {
        snapshot.append_border(&gsk::RoundedRect::from_rect(*r, 0.0), &[width; 4], &[colour; 4]);
    };
    border(&r.inset_r(-3.0, -3.0), 4.0, gdk::RGBA::BLACK);
    border(&r.inset_r(-2.0, -2.0), 2.0, amber);
    for (x, y) in [(0.0, 0.0), (r.width(), 0.0), (0.0, r.height()), (r.width(), r.height())] {
        let at = |half: f32| graphene::Rect::new(r.x() + x - half, r.y() + y - half, half * 2.0, half * 2.0);
        snapshot.append_color(&gdk::RGBA::BLACK, &at(6.0));
        snapshot.append_color(&amber, &at(4.0));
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

    /// Where the picture is drawn: its left and top edge in the widget, and its scale.
    pub fn placement(&self) -> Option<(f64, f64, f64)> {
        let (w, h) = self.image_size()?;
        let (vw, vh) = (self.width() as f64, self.height() as f64);
        let scale = self.zoom().unwrap_or_else(|| zoom::fit_scale(w, h, vw, vh));
        // Whole pixels for the picture's corner, so 1:1 stays sharp.
        let edge = |view: f64, length: f64| ((view - length * scale) / 2.0).max(0.0).round();
        Some((edge(vw, w), edge(vh, h), scale))
    }

    pub fn set_frame(&self, frame: Option<graphene::Rect>) {
        self.imp().frame.set(frame);
        self.queue_draw();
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
