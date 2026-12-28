//! Animated pictures: their frames in turn, until paused (`p`, the bar's button) or another
//! picture shows. With reduced motion chosen in the system, one stands still until it is started.

use super::*;
use crate::fitted::Pixels;

/// The animated picture on screen.
pub(super) struct Animation {
    frames: Frames,
    /// How long the frame on screen shows (ms).
    delay: u32,
    /// Shows the frames to come; None while it stands still.
    playing: Option<glib::JoinHandle<()>>,
}

/// Where its frames come from.
#[derive(Clone)]
enum Frames {
    /// Kept, all of them; the one on screen.
    Kept(Rc<Loaded>, usize),
    /// A long one's: read while it plays.
    Read(async_channel::Receiver<decode::Frame>),
}

impl Frames {
    /// The next one, and how long it shows. None: its file can't be read any more.
    async fn next(&mut self) -> Option<(gdk::Texture, u32)> {
        match self {
            Frames::Kept(loaded, i) => {
                *i = (*i + 1) % loaded.frames.len();
                Some(loaded.frames[*i].clone())
            }
            Frames::Read(frames) => {
                let frame = frames.recv().await.ok()?;
                Some((Pixels::from(frame.image).texture(), frame.delay_ms))
            }
        }
    }
}

impl Viewer {
    /// The picture just put on screen (its first frame): starts it if it is an animated one.
    pub(super) fn begin_animation(self: &Rc<Self>, loaded: &Rc<Loaded>, path: &Path) {
        self.end_animation();
        if loaded.is_animated() {
            // (Read from the first frame on, which is on screen already: it goes on from there.)
            let (frames, delay) = if loaded.long {
                (Frames::Read(decode::play(path.to_path_buf())), 0)
            } else {
                (Frames::Kept(loaded.clone(), 0), loaded.frames[0].1)
            };
            *self.animation.borrow_mut() = Some(Animation { frames, delay, playing: None });
            if !is_motion_reduced(&self.window.settings()) {
                self.play();
            }
        }
        self.update_animation_button();
    }

    /// Another picture is about to show, or none.
    pub(super) fn end_animation(&self) {
        if let Some(playing) = self.animation.take().and_then(|a| a.playing) {
            playing.abort();
        }
    }

    /// Shows the frames to come, each for its time, until `playing` is stopped.
    fn play(self: &Rc<Self>) {
        let mut animation = self.animation.borrow_mut();
        let Some(a) = animation.as_mut() else { return };
        let (weak, mut frames, mut delay) = (Rc::downgrade(self), a.frames.clone(), a.delay);
        a.playing = Some(glib::spawn_future_local(async move {
            loop {
                glib::timeout_future(Duration::from_millis(delay as u64)).await;
                let next = frames.next().await;
                let Some(v) = weak.upgrade() else { return };
                let Some((texture, shows_for)) = next else {
                    // It stays as it is.
                    v.animation.take();
                    return v.update_animation_button();
                };
                delay = shows_for;
                v.canvas.set_texture(Some(&texture));
                if let Some(a) = v.animation.borrow_mut().as_mut() {
                    (a.frames, a.delay) = (frames.clone(), delay);
                }
            }
        }));
    }

    /// Pauses the animated picture, or lets it go on from the frame on screen.
    pub(super) fn toggle_animation(self: &Rc<Self>) {
        let playing = match self.animation.borrow_mut().as_mut() {
            Some(a) => a.playing.take(),
            None => return,
        };
        let is_playing = playing.is_none();
        match playing {
            Some(playing) => playing.abort(),
            None => self.play(),
        }
        self.update_animation_button();
        self.announce(&if is_playing { t!("animation.goes_on") } else { t!("animation.paused") });
    }

    /// The bar's button: only for an animated picture, and it says what it does now.
    pub(super) fn update_animation_button(&self) {
        let animation = self.animation.borrow();
        let is_playing = animation.as_ref().is_some_and(|a| a.playing.is_some());
        let (icon, label) = if is_playing {
            ("apertiph-animation-pause-symbolic", t!("animation.pause"))
        } else {
            ("apertiph-animation-play-symbolic", t!("animation.play"))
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
