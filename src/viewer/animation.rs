//! Animated pictures: their frames in turn, until paused (`p`, the bar's button) or another
//! picture shows. With reduced motion chosen in the system, one stands still until it is started.

use super::*;

/// The animated picture on screen.
pub(super) struct Animation {
    loaded: Rc<Loaded>,
    frame: usize,
    /// The next frame's; None while it stands still.
    timer: Option<glib::SourceId>,
}

impl Viewer {
    /// The picture just put on screen (its first frame): starts it if it is an animated one.
    pub(super) fn begin_animation(self: &Rc<Self>, loaded: &Rc<Loaded>) {
        self.end_animation();
        if loaded.frames.len() > 1 {
            *self.animation.borrow_mut() = Some(Animation { loaded: loaded.clone(), frame: 0, timer: None });
            if !is_motion_reduced(&self.window.settings()) {
                self.schedule_frame();
            }
        }
        self.update_animation_button();
    }

    /// Another picture is about to show, or none.
    pub(super) fn end_animation(&self) {
        if let Some(timer) = self.animation.take().and_then(|a| a.timer) {
            timer.remove();
        }
    }

    /// The next frame, when the one on screen has been there for its time.
    fn schedule_frame(self: &Rc<Self>) {
        let mut animation = self.animation.borrow_mut();
        let Some(a) = animation.as_mut() else { return };
        let weak = Rc::downgrade(self);
        let shown_for = Duration::from_millis(a.loaded.frames[a.frame].1 as u64);
        a.timer = Some(glib::timeout_add_local_once(shown_for, move || {
            let Some(v) = weak.upgrade() else { return };
            if let Some(a) = v.animation.borrow_mut().as_mut() {
                a.timer = None; // Run, so gone: not to be removed again.
                a.frame = (a.frame + 1) % a.loaded.frames.len();
                v.canvas.set_texture(Some(&a.loaded.frames[a.frame].0));
            }
            v.schedule_frame();
        }));
    }

    /// Pauses the animated picture, or lets it go on from the frame on screen.
    pub(super) fn toggle_animation(self: &Rc<Self>) {
        let timer = match self.animation.borrow_mut().as_mut() {
            Some(a) => a.timer.take(),
            None => return,
        };
        let is_playing = timer.is_none();
        match timer {
            Some(timer) => timer.remove(),
            None => self.schedule_frame(),
        }
        self.update_animation_button();
        self.announce(&if is_playing { t!("animation.goes_on") } else { t!("animation.paused") });
    }

    /// The bar's button: only for an animated picture, and it says what it does now.
    pub(super) fn update_animation_button(&self) {
        let animation = self.animation.borrow();
        let is_playing = animation.as_ref().is_some_and(|a| a.timer.is_some());
        let (icon, label) = if is_playing {
            ("snaps-animation-pause-symbolic", t!("animation.pause"))
        } else {
            ("snaps-animation-play-symbolic", t!("animation.play"))
        };
        self.controls.show_animation_button(animation.is_some(), icon, &label);
    }
}

/// The system asks for less motion: no animations at all, or (GTK 4.22 on) reduced motion.
fn is_motion_reduced(settings: &gtk::Settings) -> bool {
    let reduced = settings.find_property("gtk-interface-reduced-motion").is_some_and(|_| {
        let value = settings.property_value("gtk-interface-reduced-motion");
        glib::EnumValue::from_value(&value).is_some_and(|(_, v)| v.nick() == "reduce")
    });
    reduced || !settings.is_gtk_enable_animations()
}
