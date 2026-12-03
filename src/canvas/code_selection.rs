//! Drag selection for the scrolling flow diff.
use gtk::prelude::*;
use std::{cell::Cell, rc::Rc};

const EDGE: i32 = 24;
type Point = (i32, i32);

pub(super) fn bind(text: &gtk::TextView) -> gtk::GestureDrag {
    let gesture = gtk::GestureDrag::new(text);
    gesture.set_button(1);
    gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
    let anchor = Rc::new(Cell::new(None));
    let pointer = Rc::new(Cell::new(None));
    let ticking = Rc::new(Cell::new(false));

    gesture.connect_drag_begin(glib::clone!(@weak text, @strong anchor, @strong pointer => move |gesture, x, y| {
        pointer.set(None);
        anchor.set(None);
        let Some(event) = gesture.last_event(gesture.current_sequence().as_ref()) else { return };
        let modifiers = event.state().unwrap_or_else(gdk::ModifierType::empty);
        if modifiers.intersects(gdk::ModifierType::SHIFT_MASK | gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::MOD1_MASK | gdk::ModifierType::META_MASK)
            || event.source_device().is_some_and(|device| device.source() == gdk::InputSource::Touchscreen)
            || event.window() != gtk::prelude::TextViewExt::window(&text, gtk::TextWindowType::Text)
        {
            return;
        }
        anchor.set(Some(iter_at(&text, (x as i32, y as i32)).offset()));
    }));

    gesture.connect_drag_update(glib::clone!(@weak text, @strong anchor, @strong pointer, @strong ticking => move |gesture, dx, dy| {
        let (Some(anchor), Some((x, y))) = (anchor.get(), gesture.start_point()) else { return };
        let point = ((x + dx) as i32, (y + dy) as i32);
        if pointer.get().is_none() {
            // Claim an actual drag before GtkTextView can start dragging the
            // selected text or scrolling its insert mark into view.
            if !text.drag_check_threshold(x as i32, y as i32, point.0, point.1)
                || !gesture.set_state(gtk::EventSequenceState::Claimed)
            {
                return;
            }
        }
        pointer.set(Some((anchor, point)));
        extend(&text, anchor, point);
        if !ticking.replace(true) {
            let pointer = pointer.clone();
            let ticking = ticking.clone();
            let last_frame = Cell::new(None);
            text.add_tick_callback(move |text, clock| {
                let Some((anchor, point)) = pointer.get() else {
                    ticking.set(false);
                    return glib::ControlFlow::Break;
                };
                let time = clock.frame_time();
                let elapsed = last_frame.replace(Some(time)).map_or(0, |last| (time - last).clamp(0, 40_000));
                let seconds = elapsed as f64 / 1_000_000.;
                scroll_at_edge(text, point, seconds);
                extend(text, anchor, point);
                glib::ControlFlow::Continue
            });
        }
    }));

    // Keep clicking, double-clicking, keyboard selection and the clipboard native.
    gesture.connect_drag_end(glib::clone!(@strong pointer => move |_, _, _| pointer.set(None)));
    gesture.connect_cancel(glib::clone!(@strong pointer => move |_, _| pointer.set(None)));
    text.connect_unmap(glib::clone!(@strong pointer => move |_| pointer.set(None)));
    text.buffer().unwrap().connect_changed(move |_| {
        pointer.set(None);
        anchor.set(None);
    });
    gesture
}

fn iter_at(text: &gtk::TextView, (x, y): Point) -> gtk::TextIter {
    let visible = text.visible_rect();
    let (x, y) = text.window_to_buffer_coords(gtk::TextWindowType::Widget, x, y);
    let x = x.clamp(visible.x(), visible.x() + (visible.width() - 1).max(0));
    let y = y.clamp(visible.y(), visible.y() + (visible.height() - 1).max(0));
    if let Some((mut iter, trailing)) = text.iter_at_position(x, y) {
        iter.forward_chars(trailing);
        return iter;
    }
    // GTK reports no hit in the left margin or to the right of short lines.
    let (mut iter, _) = text.line_at_y(y);
    if x > text.iter_location(&iter).x() {
        iter.forward_to_line_end();
    }
    iter
}

fn extend(text: &gtk::TextView, anchor: i32, point: Point) {
    let end = iter_at(text, point);
    let buffer = text.buffer().unwrap();
    if buffer.cursor_position() != end.offset()
        || buffer
            .iter_at_mark(&buffer.selection_bound().unwrap())
            .offset()
            != anchor
    {
        buffer.select_range(&end, &buffer.iter_at_offset(anchor));
    }
}

fn scroll_at_edge(text: &gtk::TextView, (x, y): Point, seconds: f64) {
    let visible = text.visible_rect();
    let (left, top) =
        text.buffer_to_window_coords(gtk::TextWindowType::Widget, visible.x(), visible.y());
    let vertical = edge_speed(y - top, visible.height());
    // Keep the code's columns still while selecting across rows.
    if vertical != 0. {
        if let Some(adjustment) = text.vadjustment() {
            adjustment.set_value(adjustment.value() + vertical * seconds);
        }
    } else if let Some(adjustment) = text.hadjustment() {
        let horizontal = edge_speed(x - left, visible.width());
        adjustment.set_value(adjustment.value() + horizontal * seconds);
    }
}

fn edge_speed(position: i32, length: i32) -> f64 {
    let edge = EDGE.min(length / 3);
    let distance = if position < edge {
        position - edge
    } else {
        (position - (length - edge)).max(0)
    };
    f64::from(distance.clamp(-90, 90)) * 14.
}

#[cfg(test)]
mod tests {
    use super::edge_speed;

    #[test]
    fn drag_scroll_accelerates_outside_the_viewport_and_stops_inside() {
        assert_eq!(edge_speed(200, 400), 0.);
        assert!(edge_speed(5, 400) < 0.);
        assert!(edge_speed(-40, 400) < edge_speed(5, 400));
        assert!(edge_speed(395, 400) > 0.);
        assert!(edge_speed(440, 400) > edge_speed(395, 400));
    }
}
