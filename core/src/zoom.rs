//! Zoom arithmetic, kept apart from the widgets so it can be tested.

pub const MIN: f64 = 0.01;
pub const MAX: f64 = 32.0;

/// The stops that zoom in and zoom out step through.
const STEPS: [f64; 23] = [
    0.01, 0.02, 0.05, 0.1, 0.15, 0.2, 0.25, 0.33, 0.5, 0.67, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0,
    12.0, 16.0, 24.0, 32.0,
];

pub fn clamp(scale: f64) -> f64 {
    scale.clamp(MIN, MAX)
}

/// The scale that fits a picture into the view, never above 1: small pictures are shown at
/// their own size, not blown up.
pub fn fit_scale(img_w: f64, img_h: f64, view_w: f64, view_h: f64) -> f64 {
    if img_w <= 0.0 || img_h <= 0.0 || view_w <= 0.0 || view_h <= 0.0 {
        return 1.0;
    }
    (view_w / img_w).min(view_h / img_h).min(1.0)
}

pub fn step_in(current: f64) -> f64 {
    STEPS.iter().copied().find(|&s| s > current * 1.001).unwrap_or(MAX)
}

pub fn step_out(current: f64) -> f64 {
    STEPS.iter().rev().copied().find(|&s| s < current * 0.999).unwrap_or(MIN)
}

/// Where to scroll, along one axis, so the point under `anchor` (in view coordinates) stays
/// under it when the scale changes from `old` to `new`.
///
/// `value` is the scroll position now, `canvas` the canvas length now, `img` the picture's
/// length in pixels and `view` the visible length. The canvas is never shorter than the view,
/// and the picture sits centred in it.
pub fn scroll_for(anchor: f64, value: f64, canvas: f64, img: f64, old: f64, new: f64, view: f64) -> f64 {
    let x0 = ((canvas - img * old) / 2.0).max(0.0);
    let point = ((value + anchor - x0) / old).clamp(0.0, img);
    let new_canvas = (img * new).max(view);
    let new_x0 = (new_canvas - img * new) / 2.0;
    (new_x0 + point * new - anchor).clamp(0.0, (new_canvas - view).max(0.0))
}

pub fn percent(scale: f64) -> String {
    format!("{}%", (scale * 100.0).round())
}

/// Whether a texture `texture` pixels wide is enough for a picture shown `shown` wide, on a screen
/// with `per_unit` pixels to each. (A pixel less than one for one can't be seen.)
pub fn is_enough(texture: u32, shown: f64, per_unit: f64) -> bool {
    texture as f64 + 1.0 >= shown * per_unit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_larger_screen_needs_more_pixels() {
        assert!(is_enough(1920, 1920.0, 1.0));
        assert!(is_enough(1920, 1920.4, 1.0));
        assert!(!is_enough(1920, 2560.0, 1.0));
        assert!(!is_enough(1920, 1920.0, 2.0));
        assert!(is_enough(3840, 1920.0, 2.0));
    }

    #[test]
    fn fit_never_enlarges() {
        assert_eq!(fit_scale(100.0, 100.0, 1000.0, 800.0), 1.0);
        assert_eq!(fit_scale(4000.0, 2000.0, 1000.0, 1000.0), 0.25);
        assert_eq!(fit_scale(2000.0, 4000.0, 1000.0, 1000.0), 0.25);
        assert_eq!(fit_scale(0.0, 10.0, 100.0, 100.0), 1.0);
    }

    #[test]
    fn steps_move_one_stop() {
        assert_eq!(step_in(1.0), 1.25);
        assert_eq!(step_in(0.3), 0.33);
        assert_eq!(step_out(1.0), 0.75);
        assert_eq!(step_out(0.3), 0.25);
        assert_eq!(step_in(MAX), MAX);
        assert_eq!(step_out(MIN), MIN);
    }

    #[test]
    fn anchor_stays_put() {
        // Fit: 2000 px picture at 0.5 in a 1000 px view; zoom to 1.0 around the view's centre.
        let v = scroll_for(500.0, 0.0, 1000.0, 2000.0, 0.5, 1.0, 1000.0);
        assert_eq!(v, 500.0); // picture pixel 1000 stays at the centre
        // Around the left edge: nothing moves.
        assert_eq!(scroll_for(0.0, 0.0, 1000.0, 2000.0, 0.5, 1.0, 1000.0), 0.0);
        // Zooming out below the view: no scrolling left.
        assert_eq!(scroll_for(300.0, 500.0, 2000.0, 2000.0, 1.0, 0.25, 1000.0), 0.0);
    }

    #[test]
    fn anchor_with_centred_picture() {
        // 400 px picture at 1.0 centred in a 1000 px view (starts at 300); zoom to 4.0
        // around view x 500 = picture x 200 → new picture 1600, starts at 0 → 800 - 500.
        assert_eq!(scroll_for(500.0, 0.0, 1000.0, 400.0, 1.0, 4.0, 1000.0), 300.0);
    }

    #[test]
    fn percent_rounds() {
        assert_eq!(percent(0.333), "33%");
        assert_eq!(percent(1.0), "100%");
    }
}
