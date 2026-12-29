//! Animated pictures: shows their frames in turn, until paused (`p`, the bar's button) or until another
//! picture shows. With reduced motion chosen in the system, one stands still until it is started.

use super::*;
use crate::fitted::Pixels;

/// The animated picture on screen.
pub(super) struct Animation {
    frames: FrameSource,
    /// How long the frame on screen shows (ms).
    delay_ms: u32,
    /// Shows the frames to come; None while it stands still.
    play_task: Option<glib::JoinHandle<()>>,
}

/// Where its frames come from.
#[derive(Clone)]
enum FrameSource {
    /// All its frames are kept; the number is the index of the one on screen.
    Loaded(Rc<LoadedPicture>, usize),
    /// A long animation's frames, read while it plays.
    Streamed(async_channel::Receiver<decode::Frame>),
}

impl FrameSource {
    /// The next frame, and how long it shows (ms). None: its file can't be read any more.
    async fn next_frame(&mut self) -> Option<(gdk::Texture, u32)> {
        match self {
            FrameSource::Loaded(picture, shown_index) => {
                *shown_index = (*shown_index + 1) % picture.frames.len();
                Some(picture.frames[*shown_index].clone())
            }
            FrameSource::Streamed(frames) => {
                let frame = frames.recv().await.ok()?;
                Some((Pixels::from(frame.image).texture(), frame.delay_ms))
            }
        }
    }
}

impl Viewer {
    /// Starts the picture just put on screen (its first frame), if it is animated.
    pub(super) fn begin_animation(self: &Rc<Self>, picture: &Rc<LoadedPicture>, path: &Path) {
        self.end_animation();
        if picture.is_animated() {
            // (A long one is read from its first frame, which is on screen already: no wait before it.)
            let (frames, delay_ms) = if picture.is_long_animation {
                (FrameSource::Streamed(decode::stream_animation(path.to_path_buf())), 0)
            } else {
                (FrameSource::Loaded(picture.clone(), 0), picture.frames[0].1)
            };
            *self.animation.borrow_mut() = Some(Animation { frames, delay_ms, play_task: None });
            if !is_motion_reduced(&self.window.settings()) {
                self.play_animation();
            }
        }
        self.update_animation_button();
    }

    /// Stops the animation: another picture is about to show, or none.
    pub(super) fn end_animation(&self) {
        if let Some(play_task) = self.animation.take().and_then(|animation| animation.play_task) {
            play_task.abort();
        }
    }

    /// Shows the frames to come, each for its time, until `play_task` is aborted.
    fn play_animation(self: &Rc<Self>) {
        let mut animation = self.animation.borrow_mut();
        let Some(animation) = animation.as_mut() else { return };
        let (weak, mut frames, mut delay_ms) =
            (Rc::downgrade(self), animation.frames.clone(), animation.delay_ms);
        animation.play_task = Some(glib::spawn_future_local(async move {
            loop {
                glib::timeout_future(Duration::from_millis(delay_ms as u64)).await;
                let next_frame = frames.next_frame().await;
                let Some(viewer) = weak.upgrade() else { return };
                let Some((texture, next_delay_ms)) = next_frame else {
                    // The last frame stays on screen.
                    viewer.animation.take();
                    return viewer.update_animation_button();
                };
                delay_ms = next_delay_ms;
                viewer.canvas.set_texture(Some(&texture));
                if let Some(animation) = viewer.animation.borrow_mut().as_mut() {
                    (animation.frames, animation.delay_ms) = (frames.clone(), delay_ms);
                }
            }
        }));
    }

    /// Pauses the animated picture, or lets it go on from the frame on screen.
    pub(super) fn toggle_animation(self: &Rc<Self>) {
        let play_task = match self.animation.borrow_mut().as_mut() {
            Some(animation) => animation.play_task.take(),
            None => return,
        };
        let is_playing = play_task.is_none();
        match play_task {
            Some(play_task) => play_task.abort(),
            None => self.play_animation(),
        }
        self.update_animation_button();
        self.announce(&if is_playing { t!("animation.goes_on") } else { t!("animation.paused") });
    }

    /// The bar's button: only for an animated picture, and it says what it does now.
    pub(super) fn update_animation_button(&self) {
        let animation = self.animation.borrow();
        let is_playing = animation.as_ref().is_some_and(|animation| animation.play_task.is_some());
        let (icon, label) = if is_playing {
            ("apertiph-animation-pause-symbolic", t!("animation.pause"))
        } else {
            ("apertiph-animation-play-symbolic", t!("animation.play"))
        };
        self.controls.update_animation_button(animation.is_some(), icon, &label);
    }
}

/// The system asks for less motion: no animations at all, or (GTK 4.22 on) reduced motion.
fn is_motion_reduced(settings: &gtk::Settings) -> bool {
    let is_reduced = settings.find_property("gtk-interface-reduced-motion").is_some_and(|_| {
        let value = settings.property_value("gtk-interface-reduced-motion");
        glib::EnumValue::from_value(&value).is_some_and(|(_, enum_value)| enum_value.nick() == "reduce")
    });
    is_reduced || !settings.is_gtk_enable_animations()
}
