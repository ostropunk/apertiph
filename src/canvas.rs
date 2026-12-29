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
        /// The picture's size in its own pixels, before turning. The texture may be smaller.
        pub unturned_size: Cell<(u32, u32)>,
        /// None: fit to the view.
        pub zoom: Cell<Option<f64>>,
        /// Quarter turns clockwise.
        pub quarter_turns: Cell<u32>,
        /// Drawings on top of the picture, made for its size: the finished edits, and above them the one
        /// that is being changed.
        pub drawing_layer: RefCell<super::DrawingLayer>,
        pub preview_layer: RefCell<super::DrawingLayer>,
        /// The part that a crop leaves, in the picture's pixels. Everything around it is darkened.
        pub crop_area: Cell<Option<graphene::Rect>>,
        /// This much space (in the widget's units) stays free around a picture that is fitted.
        pub free_margin: Cell<f64>,
        /// The outline around the edit page's chosen item, on top of the drawings.
        pub resize_outline: RefCell<super::ResizeOutline>,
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
            match (self.zoom.get(), self.obj().picture_size()) {
                (Some(zoom), Some((w, h))) => {
                    let length = if orientation == gtk::Orientation::Horizontal { w } else { h };
                    let pixels = (length * zoom).ceil() as i32;
                    (pixels, pixels, -1, -1)
                }
                _ => (0, 0, -1, -1),
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let canvas = self.obj();
            let Some(texture) = self.texture.borrow().clone() else { return };
            let Some((w, h)) = canvas.picture_size() else { return };
            let Some((x, y, scale)) = canvas.placement() else { return };
            let (shown_w, shown_h) = (w * scale, h * scale);
            let (unturned_w, unturned_h) = self.unturned_size.get();
            let (drawn_w, drawn_h) = (unturned_w as f64 * scale, unturned_h as f64 * scale);
            let filter = if scale >= 2.0 && canvas.has_every_pixel() {
                gsk::ScalingFilter::Nearest
            } else if drawn_w < texture.width() as f64 {
                gsk::ScalingFilter::Trilinear
            } else {
                gsk::ScalingFilter::Linear
            };
            snapshot.save();
            snapshot.translate(&graphene::Point::new((x + shown_w / 2.0) as f32, (y + shown_h / 2.0) as f32));
            snapshot.rotate(90.0 * self.quarter_turns.get() as f32);
            let rect = graphene::Rect::new(
                (-drawn_w / 2.0) as f32,
                (-drawn_h / 2.0) as f32,
                drawn_w as f32,
                drawn_h as f32,
            );
            snapshot.append_scaled_texture(&texture, filter, &rect);
            snapshot.restore();
            let picture_area = graphene::Rect::new(x as f32, y as f32, shown_w as f32, shown_h as f32);
            let view_area = graphene::Rect::new(0.0, 0.0, canvas.width() as f32, canvas.height() as f32);
            if let Some(visible_area) = picture_area.intersection(&view_area) {
                let device_scale = canvas
                    .native()
                    .and_then(|native| native.surface())
                    .map_or(1.0, |surface| surface.scale());
                for layer in [&self.drawing_layer, &self.preview_layer] {
                    layer.borrow_mut().draw(snapshot, picture_area, visible_area, device_scale);
                }
            }
            if let Some(crop_area) = self.crop_area.get() {
                let scale_f32 = scale as f32;
                darken_outside_crop(
                    snapshot,
                    &crop_area.scale(scale_f32, scale_f32).offset_r(x as f32, y as f32),
                    &picture_area,
                );
            }
            draw_resize_outline(snapshot, &self.resize_outline.borrow(), (x, y), scale);
        }
    }
}

/// A drawing, and its pixels from the last time it was drawn: drawing it with librsvg is slow.
#[derive(Default)]
pub struct DrawingLayer {
    drawing: Option<Handle>,
    rendered: Option<RenderedDrawing>,
}

struct RenderedDrawing {
    picture_area: graphene::Rect,
    visible_area: graphene::Rect,
    device_scale: f64,
    texture: gdk::Texture,
}

impl DrawingLayer {
    /// `picture_area`: where the whole picture is; `visible_area`: the part of it in view;
    /// `device_scale`: how many of the screen's pixels there are to one of the widget's units.
    fn draw(
        &mut self,
        snapshot: &gtk::Snapshot,
        picture_area: graphene::Rect,
        visible_area: graphene::Rect,
        device_scale: f64,
    ) {
        let Some(drawing) = &self.drawing else { return };
        self.rendered.take_if(|rendered| {
            rendered.picture_area != picture_area
                || rendered.visible_area != visible_area
                || rendered.device_scale != device_scale
        });
        if self.rendered.is_none() {
            match render_drawing(drawing, &picture_area, &visible_area, device_scale) {
                Ok(texture) => {
                    self.rendered =
                        Some(RenderedDrawing { picture_area, visible_area, device_scale, texture })
                }
                Err(e) => glib::g_warning!("apertiph", "the edits can't be drawn: {e}"),
            }
        }
        if let Some(RenderedDrawing { texture, .. }) = &self.rendered {
            let (w, h) =
                (f64::from(texture.width()) / device_scale, f64::from(texture.height()) / device_scale);
            snapshot.append_texture(
                texture,
                &graphene::Rect::new(visible_area.x(), visible_area.y(), w as f32, h as f32),
            );
        }
    }
}

/// Draws the part of the drawing in view, in the screen's own pixels.
fn render_drawing(
    drawing: &Handle,
    picture_area: &graphene::Rect,
    visible_area: &graphene::Rect,
    device_scale: f64,
) -> Result<gdk::Texture, Box<dyn std::error::Error>> {
    let device_pixels = |length: f32| (f64::from(length) * device_scale).ceil().max(1.0) as i32;
    let (w, h) = (device_pixels(visible_area.width()), device_pixels(visible_area.height()));
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h)?;
    {
        let context = cairo::Context::new(&surface)?;
        context.scale(device_scale, device_scale);
        context.translate(-f64::from(visible_area.x()), -f64::from(visible_area.y()));
        let [x, y, w, h] =
            [picture_area.x(), picture_area.y(), picture_area.width(), picture_area.height()].map(f64::from);
        drawing.render_document(&context, &Rectangle::new(x, y, w, h))?;
    }
    let stride = surface.stride() as usize;
    let bytes = glib::Bytes::from(&*surface.data()?);
    // Cairo's pixels are 32-bit numbers: the order of their bytes depends on the machine.
    let format = if cfg!(target_endian = "little") {
        gdk::MemoryFormat::B8g8r8a8Premultiplied
    } else {
        gdk::MemoryFormat::A8r8g8b8Premultiplied
    };
    Ok(gdk::MemoryTexture::new(w, h, format, &bytes, stride).upcast())
}

/// Darkens what a crop takes away, and draws a thin line around what is left, which shows on dark
/// pictures too.
fn darken_outside_crop(snapshot: &gtk::Snapshot, crop_area: &graphene::Rect, picture_area: &graphene::Rect) {
    let (left, top) = (picture_area.x(), picture_area.y());
    let (right, bottom) = (left + picture_area.width(), top + picture_area.height());
    let (crop_right, crop_bottom) = (crop_area.x() + crop_area.width(), crop_area.y() + crop_area.height());
    for (x, y, to_x, to_y) in [
        (left, top, right, crop_area.y()),
        (left, crop_bottom, right, bottom),
        (left, crop_area.y(), crop_area.x(), crop_bottom),
        (crop_right, crop_area.y(), right, crop_bottom),
    ] {
        if to_x > x && to_y > y {
            let area = graphene::Rect::new(x, y, to_x - x, to_y - y);
            snapshot.append_color(&gdk::RGBA::BLACK.with_alpha(0.7), &area);
        }
    }
    let border = gsk::RoundedRect::from_rect(crop_area.inset_r(-1.0, -1.0), 0.0);
    snapshot.append_border(&border, &[1.0; 4], &[gdk::RGBA::WHITE; 4]);
}

/// The outline around something in the picture, and the centres of the square handles that resize it. In
/// the picture's pixels.
#[derive(Default)]
pub struct ResizeOutline {
    pub area: Option<graphene::Rect>,
    pub handles: Vec<graphene::Point>,
}

/// Draws the outline: amber between black, so its brightness alone makes it stand out on any picture.
fn draw_resize_outline(snapshot: &gtk::Snapshot, outline: &ResizeOutline, (x, y): (f64, f64), scale: f64) {
    let (x, y, scale_f32) = (x as f32, y as f32, scale as f32);
    let [r, g, b] = Colour::AMBER.0.map(|channel| f32::from(channel) / 255.0);
    let amber = gdk::RGBA::new(r, g, b, 1.0);
    let append_border = |area: &graphene::Rect, width: f32, colour: gdk::RGBA| {
        snapshot.append_border(&gsk::RoundedRect::from_rect(*area, 0.0), &[width; 4], &[colour; 4]);
    };
    if let Some(area) = outline.area {
        let area = area.scale(scale_f32, scale_f32).offset_r(x, y);
        append_border(&area.inset_r(-3.0, -3.0), 4.0, gdk::RGBA::BLACK);
        append_border(&area.inset_r(-2.0, -2.0), 2.0, amber);
    }
    for handle in &outline.handles {
        let (x, y) = (handle.x() * scale_f32 + x, handle.y() * scale_f32 + y);
        let square = |half_side: f32| {
            graphene::Rect::new(x - half_side, y - half_side, half_side * 2.0, half_side * 2.0)
        };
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
    pub fn picture_size(&self) -> Option<(f64, f64)> {
        let imp = self.imp();
        imp.texture.borrow().as_ref()?;
        let (w, h) = imp.unturned_size.get();
        let (w, h) = (w as f64, h as f64);
        Some(if imp.quarter_turns.get() % 2 == 1 { (h, w) } else { (w, h) })
    }

    /// Where the picture is drawn: its left and top edge in the widget, and its scale.
    pub fn placement(&self) -> Option<(f64, f64, f64)> {
        let (w, h) = self.picture_size()?;
        let (view_w, view_h) = (self.width() as f64, self.height() as f64);
        let both_margins = 2.0 * self.imp().free_margin.get();
        let fit_scale =
            || zoom::fit_scale(w, h, (view_w - both_margins).max(1.0), (view_h - both_margins).max(1.0));
        let scale = self.zoom().unwrap_or_else(fit_scale);
        // Whole pixels for the picture's corner, so 1:1 stays sharp.
        let picture_start =
            |view_len: f64, picture_len: f64| ((view_len - picture_len * scale) / 2.0).max(0.0).round();
        Some((picture_start(view_w, w), picture_start(view_h, h), scale))
    }

    pub fn set_drawing(&self, drawing: Option<Handle>) {
        self.imp().drawing_layer.replace(DrawingLayer { drawing, rendered: None });
        self.queue_draw();
    }

    /// Sets the drawing of the edit that is being changed, on top of the other.
    pub fn set_preview_drawing(&self, drawing: Option<Handle>) {
        self.imp().preview_layer.replace(DrawingLayer { drawing, rendered: None });
        self.queue_draw();
    }

    /// Darkens everything but this part (None: nothing is darkened).
    pub fn set_crop_area(&self, crop_area: Option<graphene::Rect>) {
        self.imp().crop_area.set(crop_area);
        self.queue_draw();
    }

    pub fn set_free_margin(&self, pixels: f64) {
        self.imp().free_margin.set(pixels);
        self.queue_draw();
    }

    pub fn set_resize_outline(&self, outline: ResizeOutline) {
        self.imp().resize_outline.replace(outline);
        self.queue_draw();
    }

    pub fn set_texture(&self, texture: Option<&gdk::Texture>) {
        self.replace_texture(
            texture,
            texture.map_or((0, 0), |texture| (texture.width() as u32, texture.height() as u32)),
        );
    }

    /// Shows a picture of `size` pixels through a smaller texture of it, which is enough for the fitted view.
    pub fn set_fitted_texture(&self, texture: &gdk::Texture, size: (u32, u32)) {
        self.replace_texture(Some(texture), size);
    }

    fn replace_texture(&self, texture: Option<&gdk::Texture>, size: (u32, u32)) {
        let imp = self.imp();
        let had_texture = imp.texture.replace(texture.cloned()).is_some();
        let is_same_size = imp.unturned_size.replace(size) == size && had_texture && texture.is_some();
        if is_same_size { self.queue_draw() } else { self.queue_resize() }
    }

    /// Whether the texture holds all the picture's pixels.
    pub fn has_every_pixel(&self) -> bool {
        let imp = self.imp();
        imp.texture
            .borrow()
            .as_ref()
            .is_some_and(|texture| texture.width() as u32 == imp.unturned_size.get().0)
    }

    /// Whether the texture has as many pixels as the view shows now. A smaller texture was made for the
    /// screens that were there then; a larger screen may have been connected since.
    pub fn has_enough_pixels(&self) -> bool {
        let (Some(texture), Some((w, h))) = (self.imp().texture.borrow().clone(), self.picture_size()) else {
            return true;
        };
        if self.width() == 0 || self.height() == 0 {
            return true; // Not on screen yet.
        }
        let scale =
            self.zoom().unwrap_or_else(|| zoom::fit_scale(w, h, self.width() as f64, self.height() as f64));
        let device_scale =
            self.native().and_then(|native| native.surface()).map_or(1.0, |surface| surface.scale());
        self.has_every_pixel()
            || zoom::has_enough_pixels(
                texture.width() as u32,
                self.imp().unturned_size.get().0 as f64 * scale,
                device_scale,
            )
    }

    pub fn zoom(&self) -> Option<f64> {
        self.imp().zoom.get()
    }

    pub fn set_zoom(&self, zoom: Option<f64>) {
        self.imp().zoom.set(zoom.map(zoom::clamp));
        self.queue_resize();
    }

    pub fn quarter_turns(&self) -> u32 {
        self.imp().quarter_turns.get()
    }

    pub fn set_quarter_turns(&self, quarter_turns: u32) {
        self.imp().quarter_turns.set(quarter_turns % 4);
        self.queue_resize();
    }
}
