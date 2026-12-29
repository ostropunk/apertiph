//! The viewer's controls: one see-through bar along the bottom with everything (stepping, the
//! slideshow, rotating, zoom, full screen, information, the menu). The header bar holds only the
//! title. The bar shows when the viewer opens, then fades. It comes back when the pointer goes to the
//! bottom of the picture, or when the focus goes into it (Tab). Only its opacity fades, so the
//! keyboard still reaches it. Also here: a click on the picture steps on, and the picture menu opens
//! on a right click, a long press or the Menu key.

use super::slideshow::Slideshow;
use super::*;

/// How long the bar stays when the viewer opens.
const FIRST_SHOWN_FOR: Duration = Duration::from_millis(2500);
/// How long it stays after the pointer or the focus leaves it.
const HIDE_DELAY: Duration = Duration::from_millis(900);
/// The bar shows when the pointer is this near it (pixels).
const NEAR_DISTANCE_PX: f32 = 48.0;

/// The bar's widgets and its state.
pub(super) struct Controls {
    pub bar: adw::WrapBox,
    pub play_button: gtk::Button,
    pub stop_button: gtk::Button,
    /// Stepping (previous, next) and rotating (left, right): shown only when they can do something.
    step_buttons: [gtk::Button; 2],
    turn_buttons: [gtk::Button; 2],
    /// Pauses or plays an animated picture.
    animation_button: gtk::Button,
    /// The fade in and out.
    fade: adw::TimedAnimation,
    is_shown: Cell<bool>,
    /// Whether the bar has anything that can be done now.
    has_usable_controls: Cell<bool>,
    /// The bar shows once when the next picture is on screen (the viewer has just opened).
    shows_with_next_picture: Cell<bool>,
    /// When the bar showed because the viewer had just opened.
    first_shown_at: Cell<Option<Instant>>,
    /// Hides the bar when it runs out (None: the bar isn't about to hide).
    hide_timer: RefCell<Option<glib::SourceId>>,
    /// The focus is in the bar, or the ☰ menu is open: the bar stays.
    is_focused: Cell<bool>,
    is_main_menu_open: Cell<bool>,
    /// The picture menu, while it is open.
    picture_menu: RefCell<Option<gtk::PopoverMenu>>,
    /// Where the pointer is over the picture (None: not over it).
    pointer_position: Cell<Option<(f64, f64)>>,
    /// A toast shows. It lies over the picture, so a pointer that moves onto it is still over the picture.
    is_toast_shown: Cell<bool>,
    /// Runs after a single click, then steps on. (A second click before that makes it a double click,
    /// which zooms.)
    click_timer: RefCell<Option<glib::SourceId>>,
}

/// Builds the bar over `content`, with `more_widgets` (zoom, full screen, information, the menu) after
/// stepping and rotating. Gives the overlay that the page shows, and the controls.
pub(super) fn build(
    content: &impl IsA<gtk::Widget>,
    more_widgets: &[gtk::Widget],
) -> (gtk::Overlay, Controls) {
    // In a narrow window the buttons continue on a second row.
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
    let play_button = button("media-playback-start-symbolic", &t!("slideshow.start"), "viewer.play-pause");
    let stop_button = button("media-playback-stop-symbolic", &t!("slideshow.stop"), "viewer.stop-slideshow");
    stop_button.set_visible(false);
    let previous_button = button("go-previous-symbolic", &t!("viewer.previous"), "viewer.previous");
    let next_button = button("go-next-symbolic", &t!("viewer.next"), "viewer.next");
    let left_button = button("apertiph-turn-left-symbolic", &t!("rotate.left_button"), "pic.turn-left");
    let right_button = button("apertiph-turn-right-symbolic", &t!("rotate.right_button"), "pic.turn-right");
    let animation_button =
        button("apertiph-animation-play-symbolic", &t!("animation.play"), "viewer.play-animation");
    animation_button.set_visible(false);
    let new_separator = || gtk::Separator::new(gtk::Orientation::Vertical);
    bar.append(&previous_button);
    bar.append(&play_button);
    bar.append(&stop_button);
    bar.append(&next_button);
    bar.append(&new_separator());
    bar.append(&left_button);
    bar.append(&right_button);
    bar.append(&new_separator());
    bar.append(&animation_button);
    for (i, widget) in more_widgets.iter().enumerate() {
        // A line before zoom, and before the rest.
        if i <= 1 {
            bar.append(&new_separator());
        }
        bar.append(widget);
    }
    let fade =
        adw::TimedAnimation::new(&bar, 0.0, 1.0, 200, adw::PropertyAnimationTarget::new(&bar, "opacity"));
    let overlay = gtk::Overlay::builder().child(content).build();
    overlay.add_overlay(&bar);
    let controls = Controls {
        bar,
        play_button,
        stop_button,
        step_buttons: [previous_button, next_button],
        turn_buttons: [left_button, right_button],
        animation_button,
        fade,
        is_shown: Cell::new(false),
        has_usable_controls: Cell::new(false),
        shows_with_next_picture: Cell::new(false),
        first_shown_at: Cell::new(None),
        hide_timer: RefCell::default(),
        is_focused: Cell::new(false),
        is_main_menu_open: Cell::new(false),
        picture_menu: RefCell::default(),
        pointer_position: Cell::new(None),
        is_toast_shown: Cell::new(false),
        click_timer: RefCell::default(),
    };
    (overlay, controls)
}

impl Controls {
    /// The focus is on the bar.
    pub(super) fn has_focus(&self) -> bool {
        self.is_focused.get()
    }

    pub(super) fn update_animation_button(&self, is_visible: bool, icon: &str, label: &str) {
        let button = &self.animation_button;
        button.set_icon_name(icon);
        button.set_tooltip_text(Some(label));
        button.update_property(&[gtk::accessible::Property::Label(label)]);
        button.set_visible(is_visible);
        update_separators(&self.bar);
    }

    /// The bar's menu or the picture menu is open.
    pub(super) fn is_menu_open(&self) -> bool {
        self.is_main_menu_open.get() || self.picture_menu.borrow().is_some()
    }

    /// Another picture is about to show: the menu was for the one before.
    pub(super) fn close_picture_menu(&self) {
        let menu = self.picture_menu.take();
        if let Some(menu) = menu {
            menu.popdown();
        }
    }
}

impl Viewer {
    pub(super) fn connect_controls(self: &Rc<Self>) {
        self.actions
            .add_action(&ui::new_action("play-pause", self, |viewer| viewer.start_or_pause_slideshow()));
        self.actions.add_action(&ui::new_action("play-animation", self, |viewer| viewer.toggle_animation()));
        self.actions.add_action(&ui::new_action("stop-slideshow", self, |viewer| viewer.stop_slideshow()));

        // The pointer near the bar brings it; away from it, the bar goes after a moment.
        let motion_controller = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion_controller.connect_motion(move |_, x, y| {
            let Some(viewer) = weak.upgrade() else { return };
            viewer.controls.pointer_position.set(Some((x, y)));
            if viewer.is_near_bar(x, y) {
                viewer.show_controls();
                viewer.cancel_hiding();
            } else if viewer.controls.is_shown.get() && viewer.controls.hide_timer.borrow().is_none() {
                viewer.hide_controls_after(HIDE_DELAY);
            }
        });
        let weak = Rc::downgrade(self);
        motion_controller.connect_leave(move |_| {
            let Some(viewer) = weak.upgrade() else { return };
            // The pointer went onto a toast: it is still over the picture, at its last position.
            if !viewer.controls.is_toast_shown.get() {
                viewer.controls.pointer_position.set(None);
            }
            if viewer.controls.is_shown.get() {
                viewer.hide_controls_after(HIDE_DELAY);
            }
        });
        self.overlay.add_controller(motion_controller);

        // The focus in the bar (Tab from the picture): it shows, and stays.
        let focus_controller = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(self);
        focus_controller.connect_enter(move |_| {
            if let Some(viewer) = weak.upgrade() {
                viewer.controls.is_focused.set(true);
                viewer.show_controls();
                viewer.cancel_hiding();
            }
        });
        let weak = Rc::downgrade(self);
        focus_controller.connect_leave(move |_| {
            if let Some(viewer) = weak.upgrade() {
                viewer.controls.is_focused.set(false);
                viewer.hide_controls_after(HIDE_DELAY);
            }
        });
        self.controls.bar.add_controller(focus_controller);
        // While the ☰ menu is open (F10 too), the bar stays.
        let weak = Rc::downgrade(self);
        self.optional_controls.menu_button.connect_active_notify(move |menu_button| {
            let Some(viewer) = weak.upgrade() else { return };
            viewer.controls.is_main_menu_open.set(menu_button.is_active());
            if menu_button.is_active() {
                viewer.show_controls();
                viewer.cancel_hiding();
            } else {
                viewer.hide_controls_after(HIDE_DELAY);
            }
        });

        // A click on the picture: the next one (unless zoomed in, where dragging moves it; and
        // not when it's the first of a double click, which zooms).
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
        let weak = Rc::downgrade(self);
        click.connect_released(move |gesture, press_count, _, _| {
            let Some(viewer) = weak.upgrade() else { return };
            if let Some(timer) = viewer.controls.click_timer.take() {
                timer.remove();
            }
            if press_count != 1 || viewer.is_zoomed() || viewer.files.borrow().len() < 2 {
                return;
            }
            let wait_ms = gesture
                .widget()
                .and_then(|widget| widget.settings().property::<i32>("gtk-double-click-time").try_into().ok())
                .unwrap_or(400u64);
            let weak = Rc::downgrade(&viewer);
            let timer = glib::timeout_add_local_once(Duration::from_millis(wait_ms), move || {
                let Some(viewer) = weak.upgrade() else { return };
                let weak = weak.clone();
                // First handle the input that has come in meanwhile: if Apertiph was busy that long, the
                // second click may still be waiting to be read.
                let idle = glib::idle_add_local_once(move || {
                    if let Some(viewer) = weak.upgrade() {
                        viewer.controls.click_timer.take();
                        viewer.step_by(1);
                    }
                });
                *viewer.controls.click_timer.borrow_mut() = Some(idle);
            });
            *viewer.controls.click_timer.borrow_mut() = Some(timer);
        });
        self.scroller.add_controller(click);

        // The picture menu: right click, long press.
        let menu_click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let weak = Rc::downgrade(self);
        menu_click.connect_pressed(move |gesture, _, x, y| {
            let Some(viewer) = weak.upgrade() else { return };
            gesture.set_state(gtk::EventSequenceState::Claimed);
            viewer.open_picture_menu_at(x, y);
        });
        self.overlay.add_controller(menu_click);
        let long_press = gtk::GestureLongPress::builder().touch_only(true).build();
        let weak = Rc::downgrade(self);
        long_press.connect_pressed(move |_, x, y| {
            if let Some(viewer) = weak.upgrade() {
                viewer.open_picture_menu_at(x, y);
            }
        });
        self.overlay.add_controller(long_press);
        // A toast shows where the bar is: the bar moves up above it meanwhile.
        let weak = Rc::downgrade(self);
        self.organiser.connect_toasts_changed(move |is_shown| {
            let Some(viewer) = weak.upgrade() else { return };
            viewer.controls.is_toast_shown.set(is_shown);
            viewer.controls.bar.set_margin_bottom(if is_shown { 94 } else { 18 });
            if !is_shown && viewer.controls.is_shown.get() {
                viewer.hide_controls_after(HIDE_DELAY);
            }
        });
        self.update_play_button();
    }

    /// Lets the bar show once the next picture is on screen, then fade (the viewer has just opened).
    pub(super) fn show_controls_with_next_picture(&self) {
        self.controls.shows_with_next_picture.set(true);
    }

    /// Whether (x, y) in the overlay is on the bar, near it, or below it (where the bar was before a
    /// toast moved it up).
    fn is_near_bar(&self, x: f64, y: f64) -> bool {
        let controls = &self.controls;
        controls.bar.compute_bounds(&self.overlay).is_some_and(|bounds| {
            let (x, y) = (x as f32, y as f32);
            x >= bounds.x() - NEAR_DISTANCE_PX
                && x <= bounds.x() + bounds.width() + NEAR_DISTANCE_PX
                && y >= bounds.y() - NEAR_DISTANCE_PX
        })
    }

    /// Opens the picture menu at a point of the overlay.
    pub(super) fn open_picture_menu_at(self: &Rc<Self>, x: f64, y: f64) {
        if self.current_path().is_none() {
            return;
        }
        let menu_context = self.menu_state.get().picture_menu_context();
        let menu = organise::open_popup_menu(&self.overlay, &organise::picture_menu(menu_context, &[]), x, y);
        self.controls.picture_menu.replace(Some(menu.clone()));
        // When it closes, `open_popup_menu` gives the focus back to what had it. If nothing had it, the
        // picture gets it, so that the keys work.
        let weak = Rc::downgrade(self);
        menu.connect_closed(move |closed_menu| {
            let Some(viewer) = weak.upgrade() else { return };
            viewer.controls.picture_menu.borrow_mut().take_if(|open_menu| open_menu == closed_menu);
            glib::idle_add_local_once(move || {
                if !viewer.is_focus_on_screen() {
                    viewer.focus_page();
                }
            });
        });
    }

    pub(super) fn open_picture_menu_from_keys(self: &Rc<Self>) {
        let (w, h) = (self.overlay.width() as f64, self.overlay.height() as f64);
        self.open_picture_menu_at(w / 2.0, h / 2.0);
    }

    fn set_controls_shown(&self, is_shown: bool) {
        let controls = &self.controls;
        if controls.is_shown.replace(is_shown) == is_shown {
            return;
        }
        glib::g_debug!("apertiph", "controls {}", if is_shown { "shown" } else { "hidden" });
        controls.bar.set_can_target(is_shown);
        controls.fade.set_value_from(controls.bar.opacity());
        controls.fade.set_value_to(if is_shown { 1.0 } else { 0.0 });
        controls.fade.play();
    }

    fn show_controls(&self) {
        if self.controls.has_usable_controls.get() {
            self.set_controls_shown(true);
        }
    }

    fn cancel_hiding(&self) {
        if let Some(timer) = self.controls.hide_timer.take() {
            timer.remove();
        }
    }

    /// Hides the bar after `delay`, but never sooner than `SHOWN_FOR` after it first showed: when the page
    /// slides in, the focus may pass through the bar and the pointer may leave it.
    fn hide_controls_after(self: &Rc<Self>, delay: Duration) {
        self.cancel_hiding();
        let first_showing_time_left = self
            .controls
            .first_shown_at
            .get()
            .map(|first_shown_at| FIRST_SHOWN_FOR.saturating_sub(first_shown_at.elapsed()));
        let delay = delay.max(first_showing_time_left.unwrap_or_default());
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(delay, move || {
            let Some(viewer) = weak.upgrade() else { return };
            // This timer has run, so it can't be removed: forget it.
            viewer.controls.hide_timer.take();
            let controls = &viewer.controls;
            let is_pointer_near =
                controls.pointer_position.get().is_some_and(|(x, y)| viewer.is_near_bar(x, y));
            if !controls.is_focused.get() && !controls.is_main_menu_open.get() && !is_pointer_near {
                viewer.set_controls_shown(false);
            }
        });
        *self.controls.hide_timer.borrow_mut() = Some(timer);
    }

    /// Shows only what can be done: stepping and the slideshow with more than one picture; rotating and
    /// zoom with a picture on screen; full screen, information and the menu with one open. If nothing can
    /// be done, the bar is hidden.
    pub(super) fn update_bar(self: &Rc<Self>, is_picture_shown: bool, has_many: bool, has_picture: bool) {
        let controls = &self.controls;
        for button in &controls.step_buttons {
            button.set_visible(has_many);
        }
        controls.play_button.set_visible(has_many);
        for button in &controls.turn_buttons {
            button.set_visible(is_picture_shown);
        }
        update_separators(&controls.bar);
        controls
            .has_usable_controls
            .set(has_many || is_picture_shown || has_picture || self.is_slideshow_on());
        controls.bar.set_visible(controls.has_usable_controls.get());
        if !controls.has_usable_controls.get() {
            self.set_controls_shown(false);
        } else if controls.shows_with_next_picture.replace(false) {
            controls.first_shown_at.set(Some(Instant::now()));
            self.set_controls_shown(true);
            self.hide_controls_after(FIRST_SHOWN_FOR);
        }
    }

    /// The bar's play button: starts the slideshow, pauses it, or goes on.
    fn start_or_pause_slideshow(self: &Rc<Self>) {
        if self.is_slideshow_on() {
            self.toggle_pause();
        } else {
            let _ = WidgetExt::activate_action(&self.window, "win.slideshow", None);
        }
        self.update_play_button();
    }

    /// Sets the play button to what it does now. Stop shows only while a slideshow runs or is paused.
    pub(super) fn update_play_button(&self) {
        let is_slideshow_on = self.is_slideshow_on();
        let (icon, label) = match *self.slideshow.borrow() {
            Slideshow::Running(..) => ("media-playback-pause-symbolic", t!("slideshow.pause")),
            Slideshow::Paused(_) => ("media-playback-start-symbolic", t!("slideshow.go_on")),
            Slideshow::Off => ("media-playback-start-symbolic", t!("slideshow.start")),
        };
        let play_button = &self.controls.play_button;
        play_button.set_icon_name(icon);
        play_button.set_tooltip_text(Some(&label));
        play_button.update_property(&[gtk::accessible::Property::Label(&label)]);
        let stop_button = &self.controls.stop_button;
        if !is_slideshow_on && stop_button.has_focus() {
            play_button.grab_focus(); // Stop is about to hide: the button beside it takes the focus.
        }
        stop_button.set_visible(is_slideshow_on);
        update_separators(&self.controls.bar);
    }
}

/// A line shows only between two groups that each have something showing.
fn update_separators(bar: &adw::WrapBox) {
    let mut children = vec![];
    let mut next_child = bar.first_child();
    while let Some(widget) = next_child {
        next_child = widget.next_sibling();
        children.push(widget);
    }
    let is_separator = |widget: &gtk::Widget| widget.is::<gtk::Separator>();
    for (i, widget) in children.iter().enumerate().filter(|(_, widget)| is_separator(widget)) {
        let has_before = children[..i].iter().any(|widget| !is_separator(widget) && widget.is_visible());
        let has_after = children[i + 1..]
            .iter()
            .take_while(|widget| !is_separator(widget))
            .any(|widget| widget.is_visible());
        widget.set_visible(has_before && has_after);
    }
}
