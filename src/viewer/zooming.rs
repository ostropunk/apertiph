//! Zoom, moving a zoomed picture, and turning the view.

use super::*;

impl Viewer {
    pub(super) fn fit_scale(&self) -> f64 {
        let Some((w, h)) = self.canvas.image_size() else { return 1.0 };
        zoom::fit_scale(w, h, self.scroller.width() as f64, self.scroller.height() as f64)
    }

    pub(super) fn scale(&self) -> f64 {
        self.canvas.zoom().unwrap_or_else(|| self.fit_scale())
    }

    pub(super) fn zoomed(&self) -> bool {
        self.canvas.zoom().is_some()
    }

    /// Zooms to `to` (None: fit), keeping the point at `anchor` (view coordinates; default the
    /// centre) where it is.
    pub(super) fn zoom_to(&self, to: Option<f64>, anchor: Option<(f64, f64)>) {
        let Some((iw, ih)) = self.canvas.image_size() else { return };
        let (vw, vh) = (self.scroller.width() as f64, self.scroller.height() as f64);
        let fit = self.fit_scale();
        // Zooming out past the fit goes back to fit.
        let to = to.map(zoom::clamp).filter(|&s| s > fit + 1e-6 || (s - 1.0).abs() < 1e-6 && fit >= 1.0);
        let (old, new) = (self.scale(), to.unwrap_or(fit));
        let (ax, ay) = anchor.unwrap_or((vw / 2.0, vh / 2.0));
        let (h, v) = (self.scroller.hadjustment(), self.scroller.vadjustment());
        let (cw, ch) = (self.canvas.width() as f64, self.canvas.height() as f64);
        let x = zoom::scroll_for(ax, h.value(), cw.max(vw), iw, old, new, vw);
        let y = zoom::scroll_for(ay, v.value(), ch.max(vh), ih, old, new, vh);
        self.canvas.set_zoom(to);
        if to.is_some() {
            self.pending_scroll.set((Some(x), Some(y)));
            h.set_value(x);
            v.set_value(y);
        }
        self.update_zoom_label();
    }

    pub(super) fn update_zoom_label(&self) {
        let pct = zoom::percent(self.scale());
        self.zoom_button.set_label(&pct);
        let what = if self.zoomed() {
            format!("Zoom {pct}. Press to fit the window")
        } else {
            format!("Zoom {pct}, fitted to the window. Press for 100%")
        };
        self.zoom_button.set_tooltip_text(Some(&what));
        self.zoom_button.update_property(&[gtk::accessible::Property::Label(&what)]);
    }

    pub(super) fn pan(&self, dx: f64, dy: f64) {
        let (h, v) = (self.scroller.hadjustment(), self.scroller.vadjustment());
        h.set_value(h.value() + dx * h.page_size() * 0.1);
        v.set_value(v.value() + dy * v.page_size() * 0.1);
    }

    pub(super) fn turn(&self, by: u32) {
        if self.canvas.image_size().is_none() {
            return;
        }
        self.canvas.set_turns(self.canvas.turns() + by);
        self.canvas.set_zoom(None);
        self.update_zoom_label();
        self.announce(&format!("Turned {} degrees", self.canvas.turns() * 90));
    }
}
