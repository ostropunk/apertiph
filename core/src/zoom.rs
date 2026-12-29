//! Zoom arithmetic, kept apart from the widgets so it can be tested.

pub const MIN_SCALE: f64 = 0.01;
pub const MAX_SCALE: f64 = 32.0;

/// The scales that zooming in and out steps through.
const SCALE_STEPS: [f64; 23] = [
    0.01, 0.02, 0.05, 0.1, 0.15, 0.2, 0.25, 0.33, 0.5, 0.67, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0,
    12.0, 16.0, 24.0, 32.0,
];

pub fn clamp(scale: f64) -> f64 {
    scale.clamp(MIN_SCALE, MAX_SCALE)
}

/// The scale that fits a picture into the view, never above 1: small pictures are shown at
/// their own size, not blown up.
pub fn fit_scale(picture_w: f64, picture_h: f64, view_w: f64, view_h: f64) -> f64 {
    if picture_w <= 0.0 || picture_h <= 0.0 || view_w <= 0.0 || view_h <= 0.0 {
        return 1.0;
    }
    (view_w / picture_w).min(view_h / picture_h).min(1.0)
}

pub fn step_in(current_scale: f64) -> f64 {
    SCALE_STEPS.iter().copied().find(|&scale| scale > current_scale * 1.001).unwrap_or(MAX_SCALE)
}

pub fn step_out(current_scale: f64) -> f64 {
    SCALE_STEPS.iter().rev().copied().find(|&scale| scale < current_scale * 0.999).unwrap_or(MIN_SCALE)
}

/// Where to scroll, along one axis, when the scale changes from `old_scale` to `new_scale`, so that the
/// same point of the picture stays under `anchor` (in view coordinates).
///
/// `scroll` is the scroll position now and `canvas_len` the canvas's length now. `picture_len` is the
/// picture's length in pixels and `view_len` the visible length. The canvas is never shorter than the
/// view, and the picture is centred in it.
pub fn scroll_to_keep_anchor(
    anchor: f64,
    scroll: f64,
    canvas_len: f64,
    picture_len: f64,
    old_scale: f64,
    new_scale: f64,
    view_len: f64,
) -> f64 {
    let picture_start = ((canvas_len - picture_len * old_scale) / 2.0).max(0.0);
    let picture_point = ((scroll + anchor - picture_start) / old_scale).clamp(0.0, picture_len);
    let new_canvas_len = (picture_len * new_scale).max(view_len);
    let new_picture_start = (new_canvas_len - picture_len * new_scale) / 2.0;
    (new_picture_start + picture_point * new_scale - anchor).clamp(0.0, (new_canvas_len - view_len).max(0.0))
}

pub fn format_percent(scale: f64) -> String {
    format!("{}%", (scale * 100.0).round())
}

/// Whether a texture `texture_width` pixels wide has enough pixels for a picture shown `shown_width`
/// units wide, on a screen with `pixels_per_unit`. (One pixel too few can't be seen.)
pub fn has_enough_pixels(texture_width: u32, shown_width: f64, pixels_per_unit: f64) -> bool {
    texture_width as f64 + 1.0 >= shown_width * pixels_per_unit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_larger_screen_needs_more_pixels() {
        assert!(has_enough_pixels(1920, 1920.0, 1.0));
        assert!(has_enough_pixels(1920, 1920.4, 1.0));
        assert!(!has_enough_pixels(1920, 2560.0, 1.0));
        assert!(!has_enough_pixels(1920, 1920.0, 2.0));
        assert!(has_enough_pixels(3840, 1920.0, 2.0));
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
        assert_eq!(step_in(MAX_SCALE), MAX_SCALE);
        assert_eq!(step_out(MIN_SCALE), MIN_SCALE);
    }

    #[test]
    fn anchor_stays_put() {
        // Fit: 2000 px picture at 0.5 in a 1000 px view; zoom to 1.0 around the view's centre.
        let scroll = scroll_to_keep_anchor(500.0, 0.0, 1000.0, 2000.0, 0.5, 1.0, 1000.0);
        assert_eq!(scroll, 500.0); // picture pixel 1000 stays at the centre
        // Around the left edge: nothing moves.
        assert_eq!(scroll_to_keep_anchor(0.0, 0.0, 1000.0, 2000.0, 0.5, 1.0, 1000.0), 0.0);
        // Zooming out below the view: no scrolling left.
        assert_eq!(scroll_to_keep_anchor(300.0, 500.0, 2000.0, 2000.0, 1.0, 0.25, 1000.0), 0.0);
    }

    #[test]
    fn anchor_with_centred_picture() {
        // 400 px picture at 1.0 centred in a 1000 px view (starts at 300); zoom to 4.0
        // around view x 500 = picture x 200 → new picture 1600, starts at 0 → 800 - 500.
        assert_eq!(scroll_to_keep_anchor(500.0, 0.0, 1000.0, 400.0, 1.0, 4.0, 1000.0), 300.0);
    }

    #[test]
    fn percent_rounds() {
        assert_eq!(format_percent(0.333), "33%");
        assert_eq!(format_percent(1.0), "100%");
    }
}
