//! The widget that draws one picture: fitted to the view, or at a set scale inside a
//! scrolled window, turned by quarter turns.

use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{cairo, gdk, glib, graphene, gsk};
use librsvg_rebind::{Handle, Rectangle, prelude::HandleExt};

use apertiph_core::edits::Colour;
use apertiph_core::zoom;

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
        /// Drawn on top of the picture, for one of its size: what is written and drawn on it, and
        /// above that what is just being changed.
        pub drawing: RefCell<super::Layer>,
        pub live: RefCell<super::Layer>,
        /// The part that a crop leaves, in the picture's pixels: all around it is dark.
        pub cropped_to: Cell<Option<graphene::Rect>>,
        /// This much (in the widget's pixels) stays free around a picture that is fitted.
        pub free_edge: Cell<f64>,
        /// Around the edit page's chosen item, on top of that.
        pub frame: RefCell<super::Frame>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Canvas {
        const NAME: &'static str = "ApertiphCanvas";
        type Type = super::Canvas;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("apertiph-canvas");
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
            let picture = graphene::Rect::new(x as f32, y as f32, dw as f32, dh as f32);
            let view = graphene::Rect::new(0.0, 0.0, obj.width() as f32, obj.height() as f32);
            if let Some(seen) = picture.intersection(&view) {
                let sharp = obj.native().and_then(|n| n.surface()).map_or(1.0, |s| s.scale());
                for layer in [&self.drawing, &self.live] {
                    layer.borrow_mut().draw(snapshot, picture, seen, sharp);
                }
            }
            if let Some(shown) = self.cropped_to.get() {
                let s = scale as f32;
                shade_around(snapshot, &shown.scale(s, s).offset_r(x as f32, y as f32), &picture);
            }
            draw_frame(snapshot, &self.frame.borrow(), (x, y), scale);
        }
    }
}

/// A drawing, and what it looked like where it was last drawn: librsvg takes its time.
#[derive(Default)]
pub struct Layer {
    drawing: Option<Handle>,
    drawn: Option<Drawn>,
}

struct Drawn {
    picture: graphene::Rect,
    seen: graphene::Rect,
    sharp: f64,
    texture: gdk::Texture,
}

impl Layer {
    /// `picture`: where all of the picture is; `seen`: the part in view; `sharp`: the screen's
    /// pixels to one of the widget's.
    fn draw(&mut self, snapshot: &gtk::Snapshot, picture: graphene::Rect, seen: graphene::Rect, sharp: f64) {
        let Some(drawing) = &self.drawing else { return };
        self.drawn.take_if(|d| d.picture != picture || d.seen != seen || d.sharp != sharp);
        if self.drawn.is_none() {
            match render(drawing, &picture, &seen, sharp) {
                Ok(texture) => self.drawn = Some(Drawn { picture, seen, sharp, texture }),
                Err(e) => glib::g_warning!("apertiph", "the edits can't be drawn: {e}"),
            }
        }
        if let Some(Drawn { texture, .. }) = &self.drawn {
            let (w, h) = (f64::from(texture.width()) / sharp, f64::from(texture.height()) / sharp);
            snapshot.append_texture(texture, &graphene::Rect::new(seen.x(), seen.y(), w as f32, h as f32));
        }
    }
}

/// The part of the drawing in view, in the screen's own pixels.
fn render(
    drawing: &Handle,
    picture: &graphene::Rect,
    seen: &graphene::Rect,
    sharp: f64,
) -> Result<gdk::Texture, Box<dyn std::error::Error>> {
    let pixels = |v: f32| (f64::from(v) * sharp).ceil().max(1.0) as i32;
    let (w, h) = (pixels(seen.width()), pixels(seen.height()));
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h)?;
    {
        let cr = cairo::Context::new(&surface)?;
        cr.scale(sharp, sharp);
        cr.translate(-f64::from(seen.x()), -f64::from(seen.y()));
        let [x, y, w, h] = [picture.x(), picture.y(), picture.width(), picture.height()].map(f64::from);
        drawing.render_document(&cr, &Rectangle::new(x, y, w, h))?;
    }
    let stride = surface.stride() as usize;
    let bytes = glib::Bytes::from(&*surface.data()?);
    // Cairo's pixels are numbers: which byte comes first goes by the machine.
    let format = if cfg!(target_endian = "little") {
        gdk::MemoryFormat::B8g8r8a8Premultiplied
    } else {
        gdk::MemoryFormat::A8r8g8b8Premultiplied
    };
    Ok(gdk::MemoryTexture::new(w, h, format, &bytes, stride).upcast())
}

/// What a crop takes away is dark, and a thin line shows where, on dark pictures too.
fn shade_around(snapshot: &gtk::Snapshot, shown: &graphene::Rect, picture: &graphene::Rect) {
    let (left, top) = (picture.x(), picture.y());
    let (right, bottom) = (left + picture.width(), top + picture.height());
    let (shown_right, shown_bottom) = (shown.x() + shown.width(), shown.y() + shown.height());
    for (x, y, to_x, to_y) in [
        (left, top, right, shown.y()),
        (left, shown_bottom, right, bottom),
        (left, shown.y(), shown.x(), shown_bottom),
        (shown_right, shown.y(), right, shown_bottom),
    ] {
        if to_x > x && to_y > y {
            let area = graphene::Rect::new(x, y, to_x - x, to_y - y);
            snapshot.append_color(&gdk::RGBA::BLACK.with_alpha(0.7), &area);
        }
    }
    let line = gsk::RoundedRect::from_rect(shown.inset_r(-1.0, -1.0), 0.0);
    snapshot.append_border(&line, &[1.0; 4], &[gdk::RGBA::WHITE; 4]);
}

/// A line around something in the picture and the squares to size it by, in the picture's pixels.
#[derive(Default)]
pub struct Frame {
    pub around: Option<graphene::Rect>,
    pub handles: Vec<graphene::Point>,
}

/// Amber between black, so it stands out on any picture by its brightness alone.
fn draw_frame(snapshot: &gtk::Snapshot, frame: &Frame, (x, y): (f64, f64), scale: f64) {
    let (x, y, s) = (x as f32, y as f32, scale as f32);
    let [r, g, b] = Colour::AMBER.0.map(|v| f32::from(v) / 255.0);
    let amber = gdk::RGBA::new(r, g, b, 1.0);
    let border = |r: &graphene::Rect, width: f32, colour: gdk::RGBA| {
        snapshot.append_border(&gsk::RoundedRect::from_rect(*r, 0.0), &[width; 4], &[colour; 4]);
    };
    if let Some(r) = frame.around {
        let r = r.scale(s, s).offset_r(x, y);
        border(&r.inset_r(-3.0, -3.0), 4.0, gdk::RGBA::BLACK);
        border(&r.inset_r(-2.0, -2.0), 2.0, amber);
    }
    for p in &frame.handles {
        let (x, y) = (p.x() * s + x, p.y() * s + y);
        let square = |half: f32| graphene::Rect::new(x - half, y - half, half * 2.0, half * 2.0);
        snapshot.append_color(&gdk::RGBA::BLACK, &square(6.0));
        snapshot.append_color(&amber, &square(4.0));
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

    /// Where the picture is drawn: its left and top edge in the widget, and its scale.
    pub fn placement(&self) -> Option<(f64, f64, f64)> {
        let (w, h) = self.image_size()?;
        let (vw, vh) = (self.width() as f64, self.height() as f64);
        let free = 2.0 * self.imp().free_edge.get();
        let fitted = || zoom::fit_scale(w, h, (vw - free).max(1.0), (vh - free).max(1.0));
        let scale = self.zoom().unwrap_or_else(fitted);
        // Whole pixels for the picture's corner, so 1:1 stays sharp.
        let edge = |view: f64, length: f64| ((view - length * scale) / 2.0).max(0.0).round();
        Some((edge(vw, w), edge(vh, h), scale))
    }

    pub fn set_drawing(&self, drawing: Option<Handle>) {
        self.imp().drawing.replace(Layer { drawing, drawn: None });
        self.queue_draw();
    }

    /// Above that, what is just being changed.
    pub fn set_live(&self, drawing: Option<Handle>) {
        self.imp().live.replace(Layer { drawing, drawn: None });
        self.queue_draw();
    }

    /// Shows that only this part is left; None: all of it.
    pub fn set_cropped_to(&self, shown: Option<graphene::Rect>) {
        self.imp().cropped_to.set(shown);
        self.queue_draw();
    }

    pub fn set_free_edge(&self, pixels: f64) {
        self.imp().free_edge.set(pixels);
        self.queue_draw();
    }

    pub fn set_frame(&self, frame: Frame) {
        self.imp().frame.replace(frame);
        self.queue_draw();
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
