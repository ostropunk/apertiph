//! Zoom, and moving a zoomed picture.

use super::*;

impl Viewer {
    pub(super) fn fit_scale(&self) -> f64 {
        let Some((w, h)) = self.canvas.picture_size() else { return 1.0 };
        zoom::fit_scale(w, h, self.scroller.width() as f64, self.scroller.height() as f64)
    }

    pub(super) fn current_scale(&self) -> f64 {
        self.canvas.zoom().unwrap_or_else(|| self.fit_scale())
    }

    pub(super) fn is_zoomed(&self) -> bool {
        self.canvas.zoom().is_some()
    }

    /// Zooms to `scale` (None: fit). The point at `anchor` (view coordinates; default the centre) stays
    /// where it is.
    pub(super) fn zoom_to(self: &Rc<Self>, scale: Option<f64>, anchor: Option<(f64, f64)>) {
        let Some((picture_w, picture_h)) = self.canvas.picture_size() else { return };
        let (view_w, view_h) = (self.scroller.width() as f64, self.scroller.height() as f64);
        let fit_scale = self.fit_scale();
        // Zooming out past the fit goes back to fit.
        let scale = scale
            .map(zoom::clamp)
            .filter(|&scale| scale > fit_scale + 1e-6 || (scale - 1.0).abs() < 1e-6 && fit_scale >= 1.0);
        let (old_scale, new_scale) = (self.current_scale(), scale.unwrap_or(fit_scale));
        let (anchor_x, anchor_y) = anchor.unwrap_or((view_w / 2.0, view_h / 2.0));
        let (horizontal, vertical) = (self.scroller.hadjustment(), self.scroller.vadjustment());
        let (canvas_w, canvas_h) = (self.canvas.width() as f64, self.canvas.height() as f64);
        let x = zoom::scroll_to_keep_anchor(
            anchor_x,
            horizontal.value(),
            canvas_w.max(view_w),
            picture_w,
            old_scale,
            new_scale,
            view_w,
        );
        let y = zoom::scroll_to_keep_anchor(
            anchor_y,
            vertical.value(),
            canvas_h.max(view_h),
            picture_h,
            old_scale,
            new_scale,
            view_h,
        );
        self.canvas.set_zoom(scale);
        if scale.is_some() {
            self.pending_scroll.set((Some(x), Some(y)));
            horizontal.set_value(x);
            vertical.set_value(y);
        }
        self.update_zoom_label();
        self.show_every_pixel();
    }

    pub(super) fn update_zoom_label(&self) {
        let percent = zoom::format_percent(self.current_scale());
        self.zoom_button.set_label(&percent);
        let description = if self.is_zoomed() {
            t!("zoom.zoomed", percent = percent)
        } else {
            t!("zoom.fitted", percent = percent)
        };
        self.zoom_button.set_tooltip_text(Some(&description));
        self.zoom_button.update_property(&[gtk::accessible::Property::Label(&description)]);
    }

    pub(super) fn pan(&self, dx: f64, dy: f64) {
        let (horizontal, vertical) = (self.scroller.hadjustment(), self.scroller.vadjustment());
        horizontal.set_value(horizontal.value() + dx * horizontal.page_size() * 0.1);
        vertical.set_value(vertical.value() + dy * vertical.page_size() * 0.1);
    }
}
