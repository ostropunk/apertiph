//! The controls over the picture: a see-through bar along the bottom (previous, the slideshow,
//! next, turning) that fades in when the pointer moves and out when it rests; and the picture
//! menu on a right click, a long press or the Menu key.

use super::*;

/// How long the bar stays after the pointer last moved.
const SHOWN_FOR: Duration = Duration::from_millis(2500);

/// The bar's widgets and its state.
pub(super) struct Controls {
    pub revealer: gtk::Revealer,
    pub play: gtk::Button,
    pub stop: gtk::Button,
    /// Stepping (previous, next) and rotating (with the line between): only when they can.
    steps: [gtk::Button; 2],
    rotate: [gtk::Widget; 3],
    /// Anything on the bar can be done now.
    any: Cell<bool>,
    /// Hides the bar (None: no hiding pending).
    timer: RefCell<Option<glib::SourceId>>,
    /// The pointer's last place, so a motion event that isn't a move (a new picture under a
    /// resting pointer) doesn't bring the bar up.
    last: Cell<Option<(f64, f64)>>,
    /// The pointer is on the bar / the focus is in it: it stays.
    hovered: Cell<bool>,
    focused: Cell<bool>,
}

/// Builds the bar, over `content` (its overlay is what the page shows).
pub(super) fn build(content: &impl IsA<gtk::Widget>) -> (gtk::Overlay, Controls) {
    let bar = gtk::Box::builder()
        .spacing(4)
        .css_classes(["toolbar", "osd"])
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .margin_bottom(18)
        .build();
    bar.update_property(&[gtk::accessible::Property::Label("Picture controls")]);
    let button = |icon: &str, label: &str, action: &str| {
        let b = build::icon_button(icon, label, action);
        b.add_css_class("circular");
        b.update_property(&[gtk::accessible::Property::Label(label)]);
        b
    };
    let play = button("media-playback-start-symbolic", "Start slideshow (F5)", "viewer.play-pause");
    let stop = button("media-playback-stop-symbolic", "Stop slideshow (Escape)", "viewer.stop-slideshow");
    stop.set_visible(false);
    let previous = button("go-previous-symbolic", "Previous picture", "viewer.previous");
    let next = button("go-next-symbolic", "Next picture", "viewer.next");
    let line = gtk::Separator::new(gtk::Orientation::Vertical);
    let left = button("snaps-turn-left-symbolic", "Rotate left (Shift+R)", "pic.turn-left");
    let right = button("snaps-turn-right-symbolic", "Rotate right (R)", "pic.turn-right");
    bar.append(&previous);
    bar.append(&play);
    bar.append(&stop);
    bar.append(&next);
    bar.append(&line);
    bar.append(&left);
    bar.append(&right);
    let revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(250)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .child(&bar)
        .build();
    let overlay = gtk::Overlay::builder().child(content).build();
    overlay.add_overlay(&revealer);
    let controls = Controls {
        revealer,
        play,
        stop,
        steps: [previous, next],
        rotate: [line.upcast(), left.upcast(), right.upcast()],
        any: Cell::new(false),
        timer: RefCell::default(),
        last: Cell::new(None),
        hovered: Cell::new(false),
        focused: Cell::new(false),
    };
    (overlay, controls)
}

impl Viewer {
    pub(super) fn connect_controls(self: &Rc<Self>) {
        for (name, handler) in [
            ("play-pause", (|v: &Rc<Viewer>| v.play_pause()) as fn(&Rc<Viewer>)),
            ("stop-slideshow", |v| v.stop_slideshow()),
        ] {
            let action = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                if let Some(v) = weak.upgrade() {
                    handler(&v);
                }
            });
            self.actions.add_action(&action);
        }

        // The pointer moves over the picture: the bar comes; it rests, or leaves: the bar goes.
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            let Some(v) = weak.upgrade() else { return };
            if v.controls
                .last
                .replace(Some((x, y)))
                .is_some_and(|(lx, ly)| (lx - x).abs() + (ly - y).abs() < 2.0)
            {
                return;
            }
            v.show_controls();
        });
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            let Some(v) = weak.upgrade() else { return };
            v.controls.last.set(None);
            v.hide_controls_in(Duration::from_millis(600));
        });
        self.overlay.add_controller(motion);

        // On the bar, or the focus in it (Tab from the picture): it stays.
        let bar = self.controls.revealer.child().expect("the bar");
        let hover = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        hover.connect_enter(move |_, _, _| {
            if let Some(v) = weak.upgrade() {
                v.controls.hovered.set(true);
            }
        });
        let weak = Rc::downgrade(self);
        hover.connect_leave(move |_| {
            if let Some(v) = weak.upgrade() {
                v.controls.hovered.set(false);
            }
        });
        bar.add_controller(hover);
        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(self);
        focus.connect_enter(move |_| {
            if let Some(v) = weak.upgrade() {
                v.controls.focused.set(true);
                v.show_controls();
            }
        });
        let weak = Rc::downgrade(self);
        focus.connect_leave(move |_| {
            if let Some(v) = weak.upgrade() {
                v.controls.focused.set(false);
                v.hide_controls_in(Duration::from_millis(600));
            }
        });
        bar.add_controller(focus);

        // The picture menu: right click, long press.
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |g, _, x, y| {
            let Some(v) = weak.upgrade() else { return };
            g.set_state(gtk::EventSequenceState::Claimed);
            v.picture_menu_at(x, y);
        });
        self.overlay.add_controller(click);
        let press = gtk::GestureLongPress::builder().touch_only(true).build();
        let weak = Rc::downgrade(self);
        press.connect_pressed(move |_, x, y| {
            if let Some(v) = weak.upgrade() {
                v.picture_menu_at(x, y);
            }
        });
        self.overlay.add_controller(press);
        // A toast comes up where the bar is: the bar goes up above it meanwhile.
        let revealer = self.controls.revealer.downgrade();
        self.organiser.connect_toasts(move |up| {
            if let Some(r) = revealer.upgrade() {
                r.set_margin_bottom(if up { 76 } else { 0 });
            }
        });
        self.update_play();
    }

    /// The picture menu at a point of the picture (the middle, from the keyboard).
    pub(super) fn picture_menu_at(&self, x: f64, y: f64) {
        if self.files.borrow().is_empty() {
            return;
        }
        let shown = self.stack.visible_child_name().as_deref() == Some("picture");
        let menu = organise::popup_menu(&self.overlay, &organise::picture_menu(false, shown), x, y);
        // Closed: the keys work on the picture again.
        let canvas = self.canvas.downgrade();
        menu.connect_closed(move |_| {
            if let Some(c) = canvas.upgrade() {
                c.grab_focus();
            }
        });
    }

    pub(super) fn picture_menu_from_keys(&self) {
        let (w, h) = (self.overlay.width() as f64, self.overlay.height() as f64);
        self.picture_menu_at(w / 2.0, h / 2.0);
    }

    fn show_controls(self: &Rc<Self>) {
        if !self.controls.any.get() {
            return;
        }
        self.controls.revealer.set_reveal_child(true);
        self.hide_controls_in(SHOWN_FOR);
    }

    fn hide_controls_in(self: &Rc<Self>, after: Duration) {
        if let Some(t) = self.controls.timer.take() {
            t.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(after, move || {
            let Some(v) = weak.upgrade() else { return };
            // Run, so gone: not to be removed again.
            v.controls.timer.take();
            // The pointer resting where the bar came up gives no "enter": its last place counts too.
            let on_bar = v.controls.last.get().is_some_and(|(x, y)| {
                v.controls
                    .revealer
                    .child()
                    .and_then(|b| b.compute_bounds(&v.overlay))
                    .is_some_and(|r| r.contains_point(&gtk::graphene::Point::new(x as f32, y as f32)))
            });
            let hovered = v.controls.hovered.get() || on_bar;
            let focused = v.controls.focused.get();
            if !hovered && !focused {
                v.controls.revealer.set_reveal_child(false);
            }
        });
        *self.controls.timer.borrow_mut() = Some(id);
        // (Kept while the pointer or the focus is on the bar: see `keep_controls`.)
        self.keep_controls();
    }

    /// The pointer or the focus is on the bar: no hiding.
    fn keep_controls(&self) {
        if self.controls.hovered.get() || self.controls.focused.get() {
            if let Some(t) = self.controls.timer.take() {
                t.remove();
            }
        }
    }

    /// The bar's play button: starts the slideshow, pauses it, or goes on.
    fn play_pause(self: &Rc<Self>) {
        if self.slideshow_running() {
            self.toggle_pause();
        } else {
            let _ = WidgetExt::activate_action(&self.window, "win.slideshow", None);
        }
        self.update_play();
    }

    /// The bar holds only what can be done: stepping and the slideshow with more than one
    /// picture, rotating with one shown; with nothing to do, no bar.
    pub(super) fn update_bar(&self, shown: bool, many: bool) {
        let c = &self.controls;
        for b in &c.steps {
            b.set_visible(many);
        }
        c.play.set_visible(many);
        c.rotate[0].set_visible(many && shown);
        c.rotate[1].set_visible(shown);
        c.rotate[2].set_visible(shown);
        c.any.set(many || shown || self.slideshow_running());
        if !c.any.get() {
            c.revealer.set_reveal_child(false);
        }
    }

    /// The play button says what it does now; Stop only while a slideshow runs.
    pub(super) fn update_play(&self) {
        let running = self.slideshow_running();
        let playing = running && self.slideshow_timer.borrow().is_some();
        let (icon, label) = match (running, playing) {
            (true, true) => ("media-playback-pause-symbolic", "Pause slideshow (Space)"),
            (true, false) => ("media-playback-start-symbolic", "Go on with the slideshow (Space)"),
            _ => ("media-playback-start-symbolic", "Start slideshow (F5)"),
        };
        let b = &self.controls.play;
        b.set_icon_name(icon);
        b.set_tooltip_text(Some(label));
        b.update_property(&[gtk::accessible::Property::Label(label)]);
        self.controls.stop.set_visible(running);
    }
}
