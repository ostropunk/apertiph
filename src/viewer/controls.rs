//! The viewer's controls: one see-through bar along the bottom holding everything (stepping, the
//! slideshow, rotating, zoom, full screen, information, the menu), so the header bar holds only
//! the title. The bar shows when a picture opens, then fades; it comes back when the pointer goes
//! to the bottom of the picture, or the focus goes into it (Tab). It fades by its opacity, so it
//! stays in the focus chain for the keyboard. Also here: a click on the picture steps on, and the
//! picture menu on a right click, a long press or the Menu key.

use super::slideshow::Slideshow;
use super::*;

/// How long the bar stays when a picture opens, and after the pointer leaves it.
const SHOWN_FOR: Duration = Duration::from_millis(2500);
const LEAVE_AFTER: Duration = Duration::from_millis(900);
/// How near the bar (pixels) the pointer brings it up.
const NEAR: f32 = 48.0;

/// The bar's widgets and its state.
pub(super) struct Controls {
    pub bar: adw::WrapBox,
    pub play: gtk::Button,
    pub stop: gtk::Button,
    /// Stepping (previous, next) and rotating: only when they can.
    steps: [gtk::Button; 2],
    rotate: [gtk::Button; 2],
    /// Pauses or plays an animated picture.
    animation: gtk::Button,
    /// The fade in and out.
    fade: adw::TimedAnimation,
    shown: Cell<bool>,
    /// Anything on the bar can be done now.
    any: Cell<bool>,
    /// The bar shows once, when the next picture is up (a viewer just opened).
    greet: Cell<bool>,
    /// When it last did.
    greeted: Cell<Option<Instant>>,
    /// Hides the bar (None: no hiding pending).
    timer: RefCell<Option<glib::SourceId>>,
    /// The focus is in the bar, or its menu is open: it stays.
    focused: Cell<bool>,
    menu_open: Cell<bool>,
    /// The picture menu is open.
    /// The one over the picture, while it is open.
    picture_menu: RefCell<Option<gtk::PopoverMenu>>,
    /// Where the pointer is over the picture (None: not over it).
    pointer: Cell<Option<(f64, f64)>>,
    /// A toast is up (on top of the picture: the pointer on it hasn't left).
    toast_up: Cell<bool>,
    /// A single click waiting to step on (a second click makes it a double click: zoom).
    click: RefCell<Option<glib::SourceId>>,
}

/// Builds the bar over `content`, with `more` (zoom, full screen, information, the menu) after
/// stepping and rotating. Gives the overlay the page shows.
pub(super) fn build(content: &impl IsA<gtk::Widget>, more: &[gtk::Widget]) -> (gtk::Overlay, Controls) {
    // In a narrow window its buttons go on in a second row.
    let bar = adw::WrapBox::builder()
        .child_spacing(4)
        .line_spacing(4)
        .align(0.5)
        .accessible_role(gtk::AccessibleRole::Group)
        .margin_start(6)
        .margin_end(6)
        .css_classes(["toolbar", "osd"])
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .margin_bottom(18)
        .opacity(0.0)
        .can_target(false)
        .build();
    bar.upcast_ref::<gtk::Widget>()
        .update_property(&[gtk::accessible::Property::Label(&t!("viewer.controls"))]);
    let button = ui::icon_button;
    let play = button("media-playback-start-symbolic", &t!("slideshow.start"), "viewer.play-pause");
    let stop = button("media-playback-stop-symbolic", &t!("slideshow.stop"), "viewer.stop-slideshow");
    stop.set_visible(false);
    let previous = button("go-previous-symbolic", &t!("viewer.previous"), "viewer.previous");
    let next = button("go-next-symbolic", &t!("viewer.next"), "viewer.next");
    let left = button("apertiph-turn-left-symbolic", &t!("rotate.left_button"), "pic.turn-left");
    let right = button("apertiph-turn-right-symbolic", &t!("rotate.right_button"), "pic.turn-right");
    let animation =
        button("apertiph-animation-play-symbolic", &t!("animation.play"), "viewer.play-animation");
    animation.set_visible(false);
    let line = || gtk::Separator::new(gtk::Orientation::Vertical);
    bar.append(&previous);
    bar.append(&play);
    bar.append(&stop);
    bar.append(&next);
    bar.append(&line());
    bar.append(&left);
    bar.append(&right);
    bar.append(&line());
    bar.append(&animation);
    for (i, w) in more.iter().enumerate() {
        // A line before zoom, and before the rest.
        if i <= 1 {
            bar.append(&line());
        }
        bar.append(w);
    }
    let fade =
        adw::TimedAnimation::new(&bar, 0.0, 1.0, 200, adw::PropertyAnimationTarget::new(&bar, "opacity"));
    let overlay = gtk::Overlay::builder().child(content).build();
    overlay.add_overlay(&bar);
    let controls = Controls {
        bar,
        play,
        stop,
        steps: [previous, next],
        rotate: [left, right],
        animation,
        fade,
        shown: Cell::new(false),
        any: Cell::new(false),
        greet: Cell::new(false),
        greeted: Cell::new(None),
        timer: RefCell::default(),
        focused: Cell::new(false),
        menu_open: Cell::new(false),
        picture_menu: RefCell::default(),
        pointer: Cell::new(None),
        toast_up: Cell::new(false),
        click: RefCell::default(),
    };
    (overlay, controls)
}

impl Controls {
    /// The focus is on the bar.
    pub(super) fn has_focus(&self) -> bool {
        self.focused.get()
    }

    pub(super) fn show_animation_button(&self, on: bool, icon: &str, label: &str) {
        let b = &self.animation;
        b.set_icon_name(icon);
        b.set_tooltip_text(Some(label));
        b.update_property(&[gtk::accessible::Property::Label(label)]);
        b.set_visible(on);
        tidy_lines(&self.bar);
    }

    /// The bar's menu or the picture menu is open.
    pub(super) fn is_menu_open(&self) -> bool {
        self.menu_open.get() || self.picture_menu.borrow().is_some()
    }

    /// Another picture came on screen: the menu was for the one before.
    pub(super) fn close_picture_menu(&self) {
        let menu = self.picture_menu.take();
        if let Some(menu) = menu {
            menu.popdown();
        }
    }
}

impl Viewer {
    pub(super) fn connect_controls(self: &Rc<Self>) {
        self.actions.add_action(&ui::action("play-pause", self, |v| v.play_pause()));
        self.actions.add_action(&ui::action("play-animation", self, |v| v.toggle_animation()));
        self.actions.add_action(&ui::action("stop-slideshow", self, |v| v.stop_slideshow()));

        // The pointer near the bar brings it; away from it, the bar goes after a moment.
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            let Some(v) = weak.upgrade() else { return };
            v.controls.pointer.set(Some((x, y)));
            if v.near_bar(x, y) {
                v.show_controls();
                v.cancel_hide();
            } else if v.controls.shown.get() && v.controls.timer.borrow().is_none() {
                v.hide_controls_in(LEAVE_AFTER);
            }
        });
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            let Some(v) = weak.upgrade() else { return };
            // Onto a toast, it's still over the picture: its last place counts.
            if !v.controls.toast_up.get() {
                v.controls.pointer.set(None);
            }
            if v.controls.shown.get() {
                v.hide_controls_in(LEAVE_AFTER);
            }
        });
        self.overlay.add_controller(motion);

        // The focus in the bar (Tab from the picture): it shows, and stays.
        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(self);
        focus.connect_enter(move |_| {
            if let Some(v) = weak.upgrade() {
                v.controls.focused.set(true);
                v.show_controls();
                v.cancel_hide();
            }
        });
        let weak = Rc::downgrade(self);
        focus.connect_leave(move |_| {
            if let Some(v) = weak.upgrade() {
                v.controls.focused.set(false);
                v.hide_controls_in(LEAVE_AFTER);
            }
        });
        self.controls.bar.add_controller(focus);
        // Its menu open (F10 too): it stays.
        let weak = Rc::downgrade(self);
        self.header.menu.connect_active_notify(move |m| {
            let Some(v) = weak.upgrade() else { return };
            v.controls.menu_open.set(m.is_active());
            if m.is_active() {
                v.show_controls();
                v.cancel_hide();
            } else {
                v.hide_controls_in(LEAVE_AFTER);
            }
        });

        // A click on the picture: the next one (unless zoomed in, where dragging moves it; and
        // not when it's the first of a double click, which zooms).
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
        let weak = Rc::downgrade(self);
        click.connect_released(move |g, n, _, _| {
            let Some(v) = weak.upgrade() else { return };
            if let Some(t) = v.controls.click.take() {
                t.remove();
            }
            if n != 1 || v.zoomed() || v.files.borrow().len() < 2 {
                return;
            }
            let wait = g
                .widget()
                .and_then(|w| w.settings().property::<i32>("gtk-double-click-time").try_into().ok())
                .unwrap_or(400u64);
            let weak = Rc::downgrade(&v);
            let id = glib::timeout_add_local_once(Duration::from_millis(wait), move || {
                let Some(v) = weak.upgrade() else { return };
                let weak = weak.clone();
                // Not before what came in meanwhile: with Apertiph busy that long, the second click may
                // be there, still to be read.
                let id = glib::idle_add_local_once(move || {
                    if let Some(v) = weak.upgrade() {
                        v.controls.click.take();
                        v.step(1);
                    }
                });
                *v.controls.click.borrow_mut() = Some(id);
            });
            *v.controls.click.borrow_mut() = Some(id);
        });
        self.scroller.add_controller(click);

        // The picture menu: right click, long press.
        let menu_click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let weak = Rc::downgrade(self);
        menu_click.connect_pressed(move |g, _, x, y| {
            let Some(v) = weak.upgrade() else { return };
            g.set_state(gtk::EventSequenceState::Claimed);
            v.picture_menu_at(x, y);
        });
        self.overlay.add_controller(menu_click);
        let press = gtk::GestureLongPress::builder().touch_only(true).build();
        let weak = Rc::downgrade(self);
        press.connect_pressed(move |_, x, y| {
            if let Some(v) = weak.upgrade() {
                v.picture_menu_at(x, y);
            }
        });
        self.overlay.add_controller(press);
        // A toast comes up where the bar is: the bar goes up above it meanwhile.
        let weak = Rc::downgrade(self);
        self.organiser.connect_toasts(move |up| {
            let Some(v) = weak.upgrade() else { return };
            v.controls.toast_up.set(up);
            v.controls.bar.set_margin_bottom(if up { 94 } else { 18 });
            if !up && v.controls.shown.get() {
                v.hide_controls_in(LEAVE_AFTER);
            }
        });
        self.update_play();
    }

    /// The bar shows once the next picture is up, then fades (a viewer just opened).
    pub(super) fn greet_controls(&self) {
        self.controls.greet.set(true);
    }

    /// (x, y) in the overlay is on the bar, near it, or below it (where it was before a toast
    /// lifted it).
    fn near_bar(&self, x: f64, y: f64) -> bool {
        let c = &self.controls;
        c.bar.compute_bounds(&self.overlay).is_some_and(|r| {
            let (x, y) = (x as f32, y as f32);
            x >= r.x() - NEAR && x <= r.x() + r.width() + NEAR && y >= r.y() - NEAR
        })
    }

    /// The picture menu at a point of the picture (the middle, from the keyboard).
    pub(super) fn picture_menu_at(self: &Rc<Self>, x: f64, y: f64) {
        if self.current().is_none() {
            return;
        }
        let what = self.menu_state.get().menu_for();
        let menu = organise::popup_menu(&self.overlay, &organise::picture_menu(what, &[]), x, y);
        self.controls.picture_menu.replace(Some(menu.clone()));
        // Closed: the focus goes back where it was (`popup_menu`); if that was nowhere, to the
        // picture, so that the keys work.
        let weak = Rc::downgrade(self);
        menu.connect_closed(move |closed| {
            let Some(v) = weak.upgrade() else { return };
            v.controls.picture_menu.borrow_mut().take_if(|open| open == closed);
            glib::idle_add_local_once(move || {
                if !v.is_focus_on_screen() {
                    v.focus_page();
                }
            });
        });
    }

    pub(super) fn picture_menu_from_keys(self: &Rc<Self>) {
        let (w, h) = (self.overlay.width() as f64, self.overlay.height() as f64);
        self.picture_menu_at(w / 2.0, h / 2.0);
    }

    fn set_shown(&self, on: bool) {
        let c = &self.controls;
        if c.shown.replace(on) == on {
            return;
        }
        glib::g_debug!("apertiph", "controls {}", if on { "shown" } else { "hidden" });
        c.bar.set_can_target(on);
        c.fade.set_value_from(c.bar.opacity());
        c.fade.set_value_to(if on { 1.0 } else { 0.0 });
        c.fade.play();
    }

    fn show_controls(&self) {
        if self.controls.any.get() {
            self.set_shown(true);
        }
    }

    fn cancel_hide(&self) {
        if let Some(t) = self.controls.timer.take() {
            t.remove();
        }
    }

    /// Hides the bar after a moment. What a page sliding in brings with it (the focus passing
    /// through the bar, the pointer leaving) doesn't cut its first showing short.
    fn hide_controls_in(self: &Rc<Self>, after: Duration) {
        self.cancel_hide();
        let greeting = self.controls.greeted.get().map(|t| SHOWN_FOR.saturating_sub(t.elapsed()));
        let after = after.max(greeting.unwrap_or_default());
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(after, move || {
            let Some(v) = weak.upgrade() else { return };
            // Run, so gone: not to be removed again.
            v.controls.timer.take();
            let c = &v.controls;
            let pointer_near = c.pointer.get().is_some_and(|(x, y)| v.near_bar(x, y));
            if !c.focused.get() && !c.menu_open.get() && !pointer_near {
                v.set_shown(false);
            }
        });
        *self.controls.timer.borrow_mut() = Some(id);
    }

    /// The bar holds only what can be done: stepping and the slideshow with more than one
    /// picture, rotating and zoom with one shown; full screen, information and the menu with one
    /// open. Lines only between groups that show. Nothing to do: no bar.
    pub(super) fn update_bar(self: &Rc<Self>, shown: bool, many: bool, file: bool) {
        let c = &self.controls;
        for b in &c.steps {
            b.set_visible(many);
        }
        c.play.set_visible(many);
        for b in &c.rotate {
            b.set_visible(shown);
        }
        tidy_lines(&c.bar);
        c.any.set(many || shown || file || self.slideshow_running());
        c.bar.set_visible(c.any.get());
        if !c.any.get() {
            self.set_shown(false);
        } else if c.greet.replace(false) {
            c.greeted.set(Some(Instant::now()));
            self.set_shown(true);
            self.hide_controls_in(SHOWN_FOR);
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

    /// The play button says what it does now; Stop only while a slideshow runs.
    pub(super) fn update_play(&self) {
        let running = self.slideshow_running();
        let (icon, label) = match *self.slideshow.borrow() {
            Slideshow::Running(..) => ("media-playback-pause-symbolic", t!("slideshow.pause")),
            Slideshow::Paused(_) => ("media-playback-start-symbolic", t!("slideshow.go_on")),
            Slideshow::Off => ("media-playback-start-symbolic", t!("slideshow.start")),
        };
        let b = &self.controls.play;
        b.set_icon_name(icon);
        b.set_tooltip_text(Some(&label));
        b.update_property(&[gtk::accessible::Property::Label(&label)]);
        let stop = &self.controls.stop;
        if !running && stop.has_focus() {
            b.grab_focus(); // Stop goes: its focus to the button beside it.
        }
        stop.set_visible(running);
        tidy_lines(&self.controls.bar);
    }
}

/// A line shows only between two groups that each have something showing.
fn tidy_lines(bar: &adw::WrapBox) {
    let mut children = vec![];
    let mut c = bar.first_child();
    while let Some(w) = c {
        c = w.next_sibling();
        children.push(w);
    }
    let is_line = |w: &gtk::Widget| w.is::<gtk::Separator>();
    for (i, w) in children.iter().enumerate().filter(|(_, w)| is_line(w)) {
        let before = children[..i].iter().any(|w| !is_line(w) && w.is_visible());
        let after = children[i + 1..].iter().take_while(|w| !is_line(w)).any(|w| w.is_visible());
        w.set_visible(before && after);
    }
}
