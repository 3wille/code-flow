//! Shared controls for reviewing diagram boxes and file changes.
use crate::{theme, widgets};
use gtk::prelude::*;
use std::{cell::RefCell, rc::Rc, time::Duration};

pub(super) struct ReviewFeedback {
    widget: gtk::Revealer,
    text: gtk::Label,
    dismiss: Rc<RefCell<Option<glib::SourceId>>>,
}

impl ReviewFeedback {
    pub fn new(viewport: &gtk::Overlay) -> Self {
        let widget = gtk::Revealer::new();
        widget.set_halign(gtk::Align::Center);
        widget.set_valign(gtk::Align::Start);
        widget.set_margin_top(12);
        widget.set_transition_type(gtk::RevealerTransitionType::Crossfade);
        let text = widgets::label("", &["review-feedback"]);
        widget.add(&text);
        viewport.add_overlay(&widget);
        viewport.set_overlay_pass_through(&widget, true);
        Self {
            widget,
            text,
            dismiss: Rc::default(),
        }
    }

    pub fn show(&self, message: &str, milestone: bool, animate: bool) {
        self.cancel_dismissal();
        self.text.set_text(message);
        let theme = self.text.style_context();
        if milestone {
            theme.add_class("review-feedback-milestone");
        } else {
            theme.remove_class("review-feedback-milestone");
        }
        self.widget
            .set_transition_duration(if animate { 160 } else { 0 });
        self.widget.set_reveal_child(true);
        let dismiss = self.dismiss.clone();
        let widget = self.widget.downgrade();
        // The source is retired when it fires or when this review is dropped.
        self.dismiss.replace(Some(glib::timeout_add_local_once(
            Duration::from_millis(if milestone { 2100 } else { 1300 }),
            move || {
                dismiss.take();
                if let Some(widget) = widget.upgrade() {
                    widget.set_reveal_child(false);
                }
            },
        )));
    }

    pub fn clear(&self) {
        self.cancel_dismissal();
        self.widget.set_reveal_child(false);
    }

    fn cancel_dismissal(&self) {
        if let Some(dismiss) = self.dismiss.take() {
            dismiss.remove();
        }
    }
}

impl Drop for ReviewFeedback {
    fn drop(&mut self) {
        self.clear();
    }
}

pub(super) struct ReviewProgress {
    pub widget: gtk::Box,
    remaining: gtk::Label,
    reviewed: gtk::Label,
    meter: gtk::ProgressBar,
}

impl ReviewProgress {
    pub fn new() -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 4);
        theme::style(&widget, "review-progress");
        widget.set_valign(gtk::Align::Center);
        widget.set_size_request(190, -1);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let remaining = widgets::label("", &["review-progress-remaining"]);
        let reviewed = widgets::label("", &["review-progress-reviewed"]);
        header.pack_start(&remaining, true, true, 0);
        header.pack_end(&reviewed, false, false, 0);
        let meter = gtk::ProgressBar::new();
        if let Some(accessible) = meter.accessible() {
            accessible.set_name("Review progress in this flow");
        }
        widget.pack_start(&header, false, false, 0);
        widget.pack_start(&meter, false, false, 0);
        Self {
            widget,
            remaining,
            reviewed,
            meter,
        }
    }

    pub fn update(&self, approved: usize, total: usize) {
        let left = total.saturating_sub(approved);
        let complete = total > 0 && left == 0;
        let title = match (total, left) {
            (0, _) => "No boxes to review".into(),
            (_, 0) => "✓ All boxes reviewed".into(),
            (_, 1) => "1 box left".into(),
            _ => format!("{left} boxes left"),
        };
        self.remaining.set_text(&title);
        self.reviewed.set_text(&format!("{approved}/{total}"));
        self.widget.set_tooltip_text(Some(&format!(
            "{approved} of {total} boxes approved in this flow"
        )));
        let context = self.widget.style_context();
        if complete {
            context.add_class("review-progress-complete");
        } else {
            context.remove_class("review-progress-complete");
        }
        self.meter
            .set_fraction(approved as f64 / total.max(1) as f64);
    }
}

pub(super) fn approval(name: &str, tooltip: &str) -> gtk::CheckButton {
    let button = gtk::CheckButton::new();
    theme::style(&button, "behavior-approve");
    button.set_valign(gtk::Align::Center);
    button.set_tooltip_text(Some(tooltip));
    if let Some(accessible) = button.accessible() {
        accessible.set_name(&widgets::display_text(name));
    }
    button
}

pub(super) fn review_step(name: &str) -> gtk::Button {
    let button = gtk::Button::new();
    theme::style(&button, "behavior-row");
    if let Some(accessible) = button.accessible() {
        accessible.set_name(&widgets::display_text(name));
    }
    button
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
