//! The viewer's input: its actions (bound to keys in `keys`), and the keys, wheel, pinch, drag and
//! clicks that need more than an action.

use super::*;

impl Viewer {
    pub(super) fn add_actions(self: &Rc<Self>) {
        type Handler = fn(&Rc<Viewer>);
        let actions: &[(&str, Handler)] = &[
            ("next", |viewer| viewer.step_by(1)),
            ("previous", |viewer| viewer.step_by(-1)),
            ("first", |viewer| viewer.go_to_index(0)),
            ("last", |viewer| {
                let count = viewer.files.borrow().len();
                viewer.go_to_index(count.saturating_sub(1))
            }),
            ("zoom-in", |viewer| {
                viewer.zoom_to(Some(zoom::step_in(viewer.current_scale())), viewer.pointer_position.get())
            }),
            ("zoom-out", |viewer| {
                viewer.zoom_to(Some(zoom::step_out(viewer.current_scale())), viewer.pointer_position.get())
            }),
            ("zoom-fit", |viewer| viewer.zoom_to(None, None)),
            ("zoom-original", |viewer| viewer.zoom_to(Some(1.0), viewer.pointer_position.get())),
            ("zoom-toggle", |viewer| {
                let new_scale = if viewer.is_zoomed() { None } else { Some(1.0) };
                viewer.zoom_to(new_scale, None)
            }),
            ("fullscreen", |viewer| viewer.window.set_fullscreened(!viewer.window.is_fullscreen())),
            ("info", |viewer| {
                viewer.info_split_view.set_show_sidebar(!viewer.info_split_view.shows_sidebar())
            }),
        ];
        for (name, handler) in actions {
            self.actions.add_action(&ui::new_action(name, self, *handler));
        }
    }

    pub(super) fn connect_input(self: &Rc<Self>) {
        // Arrow keys: step through pictures, or pan one that is zoomed in. Escape leaves full
        // screen, then closes the info panel.
        let key_controller = gtk::EventControllerKey::new();
        key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        key_controller.connect_key_pressed(move |_, key, _, state| {
            let Some(viewer) = weak.upgrade() else { return glib::Propagation::Proceed };
            let is_focus_in_sidebar =
                gtk::prelude::GtkWindowExt::focus(&viewer.window).is_some_and(|widget| {
                    viewer
                        .info_split_view
                        .sidebar()
                        .is_some_and(|sidebar| widget.is_ancestor(&sidebar) || widget == sidebar)
                });
            let modifiers = gdk::ModifierType::SHIFT_MASK
                | gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SUPER_MASK
                | gdk::ModifierType::META_MASK;
            let has_no_modifiers = !state.intersects(modifiers);
            // The picture menu from the keyboard: Menu, Shift+F10.
            let is_menu_key = (key == gdk::Key::Menu && has_no_modifiers)
                || (key == gdk::Key::F10 && state.intersection(modifiers) == gdk::ModifierType::SHIFT_MASK);
            if is_menu_key
                && !is_focus_in_sidebar
                && viewer.stack.visible_child_name().as_deref() == Some("picture")
            {
                viewer.open_picture_menu_from_keys();
                return glib::Propagation::Stop;
            }
            if viewer.is_slideshow_on() && has_no_modifiers && !is_focus_in_sidebar {
                if key == gdk::Key::Escape {
                    viewer.stop_slideshow();
                    return glib::Propagation::Stop;
                }
                // On a button of the bar, Space presses that button, as everywhere.
                if key == gdk::Key::space && !viewer.controls.has_focus() {
                    if !keys::is_from_key_repeat() {
                        viewer.toggle_pause();
                    }
                    return glib::Propagation::Stop;
                }
            }
            if key == gdk::Key::Escape {
                // The key is still held down since it closed something else (the edit page): do nothing.
                if keys::is_from_key_repeat() {
                    return glib::Propagation::Stop;
                }
                if viewer.window.is_fullscreen() {
                    viewer.window.unfullscreen();
                    return glib::Propagation::Stop;
                }
                if viewer.info_split_view.shows_sidebar() {
                    viewer.info_split_view.set_show_sidebar(false);
                    viewer.focus_page();
                    return glib::Propagation::Stop;
                }
                viewer.nav.pop();
                return glib::Propagation::Stop;
            }
            if is_focus_in_sidebar
                || !has_no_modifiers
                || viewer.stack.visible_child_name().as_deref() != Some("picture")
            {
                if !is_focus_in_sidebar
                    && has_no_modifiers
                    && matches!(key, gdk::Key::Left | gdk::Key::Right)
                    && !viewer.files.borrow().is_empty()
                {
                    viewer.step_by(if key == gdk::Key::Left { -1 } else { 1 });
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }
            let Some((dx, dy)) = crate::keys::arrow_direction(key) else { return glib::Propagation::Proceed };
            if viewer.is_zoomed() {
                viewer.pan(dx, dy);
            } else if dx != 0.0 {
                viewer.step_by(dx as isize);
            } else {
                return glib::Propagation::Proceed;
            }
            glib::Propagation::Stop
        });
        self.page.add_controller(key_controller);

        // Remember where the pointer is, so that the zoom keys zoom around it.
        let motion_controller = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion_controller.connect_motion(move |_, x, y| {
            let Some(viewer) = weak.upgrade() else { return };
            viewer.pointer_position.set(Some((x, y)));
        });
        let weak = Rc::downgrade(self);
        motion_controller.connect_leave(move |_| {
            let Some(viewer) = weak.upgrade() else { return };
            viewer.pointer_position.set(None);
        });
        self.scroller.add_controller(motion_controller);

        // Ctrl + wheel zooms around the pointer; the wheel alone steps through pictures while
        // the picture fits, and scrolls it while zoomed in.
        let wheel_controller = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        wheel_controller.connect_scroll(move |controller, _, dy| {
            let Some(viewer) = weak.upgrade() else { return glib::Propagation::Proceed };
            if controller.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                let new_scale = viewer.current_scale() * 1.15f64.powf(-dy);
                viewer.zoom_to(Some(new_scale), viewer.pointer_position.get());
                return glib::Propagation::Stop;
            }
            if viewer.is_zoomed() {
                return glib::Propagation::Proceed;
            }
            let distance = viewer.wheel_distance.get() + dy;
            if distance.abs() >= 1.0 {
                viewer.wheel_distance.set(0.0);
                viewer.step_by(if distance > 0.0 { 1 } else { -1 });
            } else {
                viewer.wheel_distance.set(distance);
            }
            glib::Propagation::Stop
        });
        self.scroller.add_controller(wheel_controller);

        // Pinch to zoom.
        let pinch = gtk::GestureZoom::new();
        let start_scale = Rc::new(Cell::new(1.0));
        let (weak, new_start_scale) = (Rc::downgrade(self), start_scale.clone());
        pinch.connect_begin(move |_, _| {
            let Some(viewer) = weak.upgrade() else { return };
            new_start_scale.set(viewer.current_scale());
        });
        let weak = Rc::downgrade(self);
        pinch.connect_scale_changed(move |gesture, pinch_factor| {
            let Some(viewer) = weak.upgrade() else { return };
            viewer.zoom_to(Some(start_scale.get() * pinch_factor), gesture.bounding_box_center());
        });
        self.scroller.add_controller(pinch);

        // Drag a zoomed picture around.
        let drag = gtk::GestureDrag::new();
        let start_scroll = Rc::new(Cell::new((0.0, 0.0)));
        let (weak, new_start_scroll) = (Rc::downgrade(self), start_scroll.clone());
        drag.connect_drag_begin(move |_, _, _| {
            let Some(viewer) = weak.upgrade() else { return };
            new_start_scroll
                .set((viewer.scroller.hadjustment().value(), viewer.scroller.vadjustment().value()));
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |_, dx, dy| {
            if let Some(viewer) = weak.upgrade().filter(|viewer| viewer.is_zoomed()) {
                let (x, y) = start_scroll.get();
                viewer.scroller.hadjustment().set_value(x - dx);
                viewer.scroller.vadjustment().set_value(y - dy);
                viewer.scroller.set_cursor_from_name(Some("grabbing"));
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            let Some(viewer) = weak.upgrade() else { return };
            viewer.scroller.set_cursor(None::<&gdk::Cursor>);
        });
        self.scroller.add_controller(drag);

        // Double click: 100% at that point, or back to fit.
        let click = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |_, press_count, x, y| {
            if let Some(viewer) = weak.upgrade().filter(|_| press_count == 2) {
                let new_scale = if viewer.is_zoomed() { None } else { Some(1.0) };
                viewer.zoom_to(new_scale, Some((x, y)));
            }
        });
        self.scroller.add_controller(click);

        let weak = Rc::downgrade(self);
        self.info_split_view.connect_show_sidebar_notify(move |_| {
            if let Some(viewer) = weak.upgrade() {
                viewer.refresh_info();
            }
        });

        // A scroll position set before the canvas has grown is set again once it has.
        for is_horizontal in [true, false] {
            let adjustment =
                if is_horizontal { self.scroller.hadjustment() } else { self.scroller.vadjustment() };
            let weak = Rc::downgrade(self);
            adjustment.connect_changed(move |adjustment| {
                let Some(viewer) = weak.upgrade() else { return };
                let (mut x, mut y) = viewer.pending_scroll.get();
                let pending_position = if is_horizontal { &mut x } else { &mut y };
                if let Some(target_position) = *pending_position {
                    adjustment.set_value(target_position);
                    if adjustment.upper() - adjustment.page_size() >= target_position - 0.5 {
                        *pending_position = None;
                        // This runs in the middle of the layout, which has already placed the picture by
                        // the old position: lay it out once more afterwards.
                        let canvas = viewer.canvas.clone();
                        glib::idle_add_local_once(move || {
                            if let Some(view) = canvas.parent() {
                                view.queue_allocate();
                            }
                        });
                    }
                    viewer.pending_scroll.set((x, y));
                }
                viewer.update_zoom_label();
                viewer.show_enough_pixels_soon();
            });
        }
        let weak = Rc::downgrade(self);
        self.canvas.connect_scale_factor_notify(move |_| {
            if let Some(viewer) = weak.upgrade() {
                viewer.show_enough_pixels_soon();
            }
        });

        let weak = Rc::downgrade(self);
        self.window.connect_fullscreened_notify(move |window| {
            let Some(viewer) = weak.upgrade() else { return };
            viewer.toolbar.set_reveal_top_bars(!window.is_fullscreen());
        });
    }
}
