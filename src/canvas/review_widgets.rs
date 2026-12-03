//! Shared controls for reviewing diagram boxes and file changes.
use crate::{theme, widgets};
use gtk::prelude::*;

pub(super) fn approval(name: &str, tooltip: &str) -> gtk::CheckButton {
    let button = gtk::CheckButton::with_label("Approve");
    theme::style(&button, "behavior-approve");
    button.set_valign(gtk::Align::Center);
    button.set_tooltip_text(Some(tooltip));
    if let Some(accessible) = button.accessible() {
        accessible.set_name(&widgets::display_text(name));
    }
    button
}

pub(super) fn show_approval(button: &gtk::CheckButton, approved: bool) {
    button.set_active(approved);
    button.set_label(if approved { "Approved" } else { "Approve" });
}

pub(super) fn selection_dot(name: &str) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::new();
    theme::style(&button, "review-selection-dot");
    button.set_size_request(28, 28);
    button.set_valign(gtk::Align::Center);
    button.set_halign(gtk::Align::Center);
    button.set_tooltip_text(Some("Select this block. Shift-click selects a range. Ctrl/Cmd-click adds or removes a block."));
    if let Some(accessible) = button.accessible() {
        accessible.set_name(&widgets::display_text(name));
    }
    let dot = gtk::DrawingArea::new();
    dot.set_size_request(16, 16);
    dot.connect_draw(glib::clone!(@weak button => @default-return glib::Propagation::Proceed, move |dot, cr| {
        let token = if button.is_active() { "accent_solid" } else { "muted" };
        let color = theme::color(&button, token);
        let x = f64::from(dot.allocated_width()) / 2.;
        let y = f64::from(dot.allocated_height()) / 2.;
        cr.set_source_rgba(color.red(), color.green(), color.blue(), color.alpha());
        cr.arc(x, y, 5.5, 0., std::f64::consts::TAU);
        cr.set_line_width(1.5);
        if button.is_active() {
            let _ = cr.fill();
        } else {
            let _ = cr.stroke();
        }
        glib::Propagation::Proceed
    }));
    button.add(&dot);
    button.connect_toggled(glib::clone!(@weak dot => move |_| dot.queue_draw()));
    button
}
