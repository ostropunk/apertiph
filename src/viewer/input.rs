//! What the viewer answers to: its actions (bound to keys in `keys`), and keys, wheel, pinch,
//! drag and clicks that need more than an action.

use super::*;

impl Viewer {
    pub(super) fn add_actions(self: &Rc<Self>) {
        type Handler = fn(&Rc<Viewer>);
        let actions: &[(&str, Handler)] = &[
            ("next", |v| v.step(1)),
            ("previous", |v| v.step(-1)),
            ("first", |v| v.go_to(0)),
            ("last", |v| {
                let n = v.files.borrow().len();
                v.go_to(n.saturating_sub(1))
            }),
            ("zoom-in", |v| v.zoom_to(Some(zoom::step_in(v.scale())), v.pointer.get())),
            ("zoom-out", |v| v.zoom_to(Some(zoom::step_out(v.scale())), v.pointer.get())),
            ("zoom-fit", |v| v.zoom_to(None, None)),
            ("zoom-original", |v| v.zoom_to(Some(1.0), v.pointer.get())),
            ("zoom-toggle", |v| {
                let to = if v.zoomed() { None } else { Some(1.0) };
                v.zoom_to(to, None)
            }),
            ("fullscreen", |v| v.window.set_fullscreened(!v.window.is_fullscreen())),
            ("info", |v| v.split.set_show_sidebar(!v.split.shows_sidebar())),
        ];
        for (name, handler) in actions {
            self.actions.add_action(&ui::action(name, self, *handler));
        }
    }

    pub(super) fn connect_input(self: &Rc<Self>) {
        // Arrow keys: step through pictures, or pan one that is zoomed in. Escape leaves full
        // screen, then closes the info panel.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(v) = weak.upgrade() else { return glib::Propagation::Proceed };
            let in_sidebar = gtk::prelude::GtkWindowExt::focus(&v.window)
                .is_some_and(|f| v.split.sidebar().is_some_and(|s| f.is_ancestor(&s) || f == s));
            let mods = gdk::ModifierType::SHIFT_MASK
                | gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SUPER_MASK
                | gdk::ModifierType::META_MASK;
            let plain = !state.intersects(mods);
            // The picture menu from the keyboard: Menu, Shift+F10.
            let menu_key = (key == gdk::Key::Menu && plain)
                || (key == gdk::Key::F10 && state.intersection(mods) == gdk::ModifierType::SHIFT_MASK);
            if menu_key && !in_sidebar && v.stack.visible_child_name().as_deref() == Some("picture") {
                v.picture_menu_from_keys();
                return glib::Propagation::Stop;
            }
            if v.slideshow_running() && plain && !in_sidebar {
                if key == gdk::Key::Escape {
                    v.stop_slideshow();
                    return glib::Propagation::Stop;
                }
                // On a button of the bar, Space presses that button, as everywhere.
                if key == gdk::Key::space && !v.controls.has_focus() {
                    if !keys::is_repeating() {
                        v.toggle_pause();
                    }
                    return glib::Propagation::Stop;
                }
            }
            if key == gdk::Key::Escape {
                if v.window.is_fullscreen() {
                    v.window.unfullscreen();
                    return glib::Propagation::Stop;
                }
                if v.split.shows_sidebar() {
                    v.split.set_show_sidebar(false);
                    v.focus_page();
                    return glib::Propagation::Stop;
                }
                v.nav.pop();
                return glib::Propagation::Stop;
            }
            if in_sidebar || !plain || v.stack.visible_child_name().as_deref() != Some("picture") {
                if !in_sidebar
                    && plain
                    && matches!(key, gdk::Key::Left | gdk::Key::Right)
                    && !v.files.borrow().is_empty()
                {
                    v.step(if key == gdk::Key::Left { -1 } else { 1 });
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }
            let (dx, dy) = match key {
                gdk::Key::Left | gdk::Key::KP_Left => (-1.0, 0.0),
                gdk::Key::Right | gdk::Key::KP_Right => (1.0, 0.0),
                gdk::Key::Up | gdk::Key::KP_Up => (0.0, -1.0),
                gdk::Key::Down | gdk::Key::KP_Down => (0.0, 1.0),
                _ => return glib::Propagation::Proceed,
            };
            if v.zoomed() {
                v.pan(dx, dy);
            } else if dx != 0.0 {
                v.step(dx as isize);
            } else {
                return glib::Propagation::Proceed;
            }
            glib::Propagation::Stop
        });
        self.page.add_controller(keys);

        // Remember the pointer, so keys zoom around it.
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            let Some(v) = weak.upgrade() else { return };
            v.pointer.set(Some((x, y)));
        });
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            let Some(v) = weak.upgrade() else { return };
            v.pointer.set(None);
        });
        self.scroller.add_controller(motion);

        // Ctrl + wheel zooms around the pointer; the wheel alone steps through pictures while
        // the picture fits, and scrolls it while zoomed in.
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        wheel.connect_scroll(move |c, _, dy| {
            let Some(v) = weak.upgrade() else { return glib::Propagation::Proceed };
            if c.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                let to = v.scale() * 1.15f64.powf(-dy);
                v.zoom_to(Some(to), v.pointer.get());
                return glib::Propagation::Stop;
            }
            if v.zoomed() {
                return glib::Propagation::Proceed;
            }
            let acc = v.wheel.get() + dy;
            if acc.abs() >= 1.0 {
                v.wheel.set(0.0);
                v.step(if acc > 0.0 { 1 } else { -1 });
            } else {
                v.wheel.set(acc);
            }
            glib::Propagation::Stop
        });
        self.scroller.add_controller(wheel);

        // Pinch to zoom.
        let pinch = gtk::GestureZoom::new();
        let base = Rc::new(Cell::new(1.0));
        let (weak, b) = (Rc::downgrade(self), base.clone());
        pinch.connect_begin(move |_, _| {
            let Some(v) = weak.upgrade() else { return };
            b.set(v.scale());
        });
        let weak = Rc::downgrade(self);
        pinch.connect_scale_changed(move |g, s| {
            let Some(v) = weak.upgrade() else { return };
            v.zoom_to(Some(base.get() * s), g.bounding_box_center());
        });
        self.scroller.add_controller(pinch);

        // Drag a zoomed picture around.
        let drag = gtk::GestureDrag::new();
        let start = Rc::new(Cell::new((0.0, 0.0)));
        let (weak, s) = (Rc::downgrade(self), start.clone());
        drag.connect_drag_begin(move |_, _, _| {
            let Some(v) = weak.upgrade() else { return };
            s.set((v.scroller.hadjustment().value(), v.scroller.vadjustment().value()));
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |_, dx, dy| {
            if let Some(v) = weak.upgrade().filter(|v| v.zoomed()) {
                let (x, y) = start.get();
                v.scroller.hadjustment().set_value(x - dx);
                v.scroller.vadjustment().set_value(y - dy);
                v.scroller.set_cursor_from_name(Some("grabbing"));
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            let Some(v) = weak.upgrade() else { return };
            v.scroller.set_cursor(None::<&gdk::Cursor>);
        });
        self.scroller.add_controller(drag);

        // Double click: 100% there, or back to fit.
        let click = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |_, n, x, y| {
            if let Some(v) = weak.upgrade().filter(|_| n == 2) {
                let to = if v.zoomed() { None } else { Some(1.0) };
                v.zoom_to(to, Some((x, y)));
            }
        });
        self.scroller.add_controller(click);

        let weak = Rc::downgrade(self);
        self.split.connect_show_sidebar_notify(move |_| {
            if let Some(v) = weak.upgrade() {
                v.refresh_info();
            }
        });

        // Scroll positions set before the canvas has grown are applied once it has.
        for horizontal in [true, false] {
            let adj = if horizontal { self.scroller.hadjustment() } else { self.scroller.vadjustment() };
            let weak = Rc::downgrade(self);
            adj.connect_changed(move |a| {
                let Some(v) = weak.upgrade() else { return };
                let (mut x, mut y) = v.pending_scroll.get();
                let p = if horizontal { &mut x } else { &mut y };
                if let Some(want) = *p {
                    a.set_value(want);
                    if a.upper() - a.page_size() >= want - 0.5 {
                        *p = None;
                        // This is in the middle of the layout, which has placed the picture by the
                        // old position already: once more after it.
                        let canvas = v.canvas.clone();
                        glib::idle_add_local_once(move || {
                            if let Some(view) = canvas.parent() {
                                view.queue_allocate();
                            }
                        });
                    }
                    v.pending_scroll.set((x, y));
                }
                v.update_zoom_label();
                v.show_enough_pixels();
            });
        }
        let weak = Rc::downgrade(self);
        self.canvas.connect_scale_factor_notify(move |_| {
            if let Some(v) = weak.upgrade() {
                v.show_enough_pixels();
            }
        });

        let weak = Rc::downgrade(self);
        self.window.connect_fullscreened_notify(move |w| {
            let Some(v) = weak.upgrade() else { return };
            v.toolbar.set_reveal_top_bars(!w.is_fullscreen());
        });
    }
}
