//! The selected action and its review controls, above and below the diff.
use super::{Canvas, H, V};
use crate::{theme, widgets};
use gtk::prelude::*;
use std::rc::Rc;

pub(super) struct ReviewFocus {
    pub heading: gtk::Box,
    pub navigation: gtk::Box,
    pub footer: gtk::Box,
    pub path: gtk::Label,
    title: gtk::Label,
    action: gtk::Label,
    context: gtk::Label,
    location: gtk::Label,
    approve: gtk::Button,
    viewed: gtk::Button,
    next: gtk::Button,
}

impl ReviewFocus {
    pub fn new() -> Self {
        let heading = gtk::Box::new(V, 4);
        heading.set_no_show_all(true);
        theme::style(&heading, "map-code-focus");
        let title = widgets::label("", &["map-code-focus-title"]);
        let action = wrapped("Select a step to review its code.", "map-code-action");
        let context = wrapped("", "map-code-context");
        context.set_lines(2);
        context.set_ellipsize(pango::EllipsizeMode::End);
        let top = gtk::Box::new(H, 8);
        let navigation = gtk::Box::new(H, 4);
        navigation.set_valign(gtk::Align::Center);
        top.pack_start(&title, true, true, 0);
        top.pack_end(&navigation, false, false, 0);
        heading.pack_start(&top, false, false, 0);
        heading.pack_start(&action, false, false, 0);
        heading.pack_start(&context, false, false, 0);

        let path = widgets::label("Changes in this flow", &["map-code-path"]);
        path.set_ellipsize(pango::EllipsizeMode::Start);
        path.set_max_width_chars(40);
        let footer = gtk::Box::new(H, 6);
        footer.set_no_show_all(true);
        theme::style(&footer, "map-code-footer");
        let location = widgets::label("", &["muted"]);
        location.set_ellipsize(pango::EllipsizeMode::End);
        let approve = widgets::button("Approve box");
        theme::style(&approve, "primary");
        let next = widgets::button("Next box →");
        theme::style(&next, "primary");
        next.set_no_show_all(true);
        let viewed = widgets::button("Mark file viewed");
        viewed.set_tooltip_text(Some("Mark all changes in this file as viewed"));
        footer.pack_start(&location, true, true, 0);
        footer.pack_end(&next, false, false, 0);
        footer.pack_end(&approve, false, false, 0);
        footer.pack_end(&viewed, false, false, 0);
        for child in heading.children().into_iter().chain(footer.children()) {
            child.show_all();
        }
        Self {
            heading,
            navigation,
            footer,
            path,
            title,
            action,
            context,
            location,
            approve,
            viewed,
            next,
        }
    }

    pub fn bind(&self, c: &Rc<Canvas>) {
        self.approve
            .connect_clicked(glib::clone!(@weak c => move |_| c.toggle_review(true)));
        self.next.connect_clicked(glib::clone!(@weak c => move |_| {
            if let Some(graph) = c.behavior() {
                if graph.next_unapproved_box(&c).is_some() {
                    graph.open_next_unapproved_box(&c);
                } else if let Some(file) = c.next_unapproved_evidence() {
                    graph.open_review_file(&c, file);
                    c.focus_map();
                } else {
                    c.open_next_unreviewed_flow();
                }
            }
        }));
        self.viewed
            .connect_clicked(glib::clone!(@weak c => move |_| {
                if let Some(file) = c.focused_review_file() {
                    let viewed = c.review.viewed.borrow().contains(&file);
                    c.set_viewed(file, !viewed);
                    c.sync_review_focus();
                }
            }));
    }

    pub fn set_visible(&self, visible: bool) {
        self.heading.set_visible(visible);
        self.footer.set_visible(visible);
        if !visible {
            self.path.set_text("Changes in this flow");
            self.path.set_tooltip_text(None);
        }
    }

    pub fn update(&self, c: &Canvas, node: Option<&super::review_flow::GraphNode>, step: usize) {
        let file = c.focused_review_file();
        let flow = c.flow.borrow();
        let file_role = file.and_then(|file| flow.as_ref()?.file_roles.get(&c.files[file].path));
        let anchor = node.and_then(|node| node.anchors.get(step));
        let source = node
            .map(|node| node.file.as_str())
            .or_else(|| file.map(|file| c.files[file].path.as_str()));
        set_label(
            &self.title,
            node.map_or("Changes in this flow", |node| &node.title),
        );
        let action = anchor
            .map(|anchor| anchor.show.as_str())
            .or_else(|| file_role.map(String::as_str))
            .or_else(|| file.map(|_| "Review changes in this file."))
            .or_else(|| node.map(|node| node.title.as_str()))
            .unwrap_or("Select a step to review its code.");
        set_label(&self.action, action);
        let summary = node
            .map(|node| node.summary.as_str())
            .filter(|summary| summary.trim() != action.trim())
            .unwrap_or_default();
        set_label(&self.context, summary);
        self.context
            .set_tooltip_text((!summary.is_empty()).then_some(summary));
        self.context.set_visible(!summary.is_empty());
        if let Some(path) = source {
            set_label(&self.path, path);
            self.path.set_tooltip_text(Some(path));
        } else {
            set_label(&self.path, "Changes in this flow");
            self.path.set_tooltip_text(None);
        }
        let location = anchor.map_or_else(String::new, |anchor| {
            format!("Line {} · Selected step", anchor.line)
        });
        let graph = c.behavior();
        let active = graph.and_then(|g| g.active_review_box());
        let selected_files = c.has_evidence_selection();
        let approved_box = !selected_files && active.is_some_and(|node| c.box_approved(node));
        let evidence_approval = c.focused_evidence_approval();
        let approved_file = !selected_files && evidence_approval == Some(true);
        let approved = approved_box || approved_file;
        let next_box = graph.is_some_and(|g| g.next_unapproved_box(c).is_some());
        let next_file = (!next_box).then(|| c.next_unapproved_evidence()).flatten();
        let next_flow = (!next_box && next_file.is_none())
            .then(|| c.next_unreviewed_flow())
            .flatten();
        self.next
            .set_visible(approved && (next_box || next_file.is_some() || next_flow.is_some()));
        self.next.set_label(if next_box {
            "Next box →"
        } else if next_file.is_some() {
            "Next file →"
        } else {
            "Next flow →"
        });
        self.next.set_tooltip_text(if next_box {
            Some("Go to the next box that needs review in this flow")
        } else if let Some(file) = next_file {
            Some(c.files[file].path.as_str())
        } else {
            next_flow.as_ref().map(|(_, title)| title.as_str())
        });
        let footer_text = match (approved, next_flow) {
            (true, Some((_, title))) => format!("Up next · {title}"),
            _ => location,
        };
        set_label(&self.location, &footer_text);
        let style = self.approve.style_context();
        if approved {
            style.remove_class("primary");
            style.add_class("review-approved-button");
        } else {
            style.remove_class("review-approved-button");
            style.add_class("primary");
        }
        self.approve.set_label(if selected_files {
            "Approve selected"
        } else if approved_box {
            "✓ Box approved"
        } else if approved_file {
            "✓ Changes approved"
        } else if active.is_some() {
            "Approve box"
        } else {
            "Approve changes"
        });
        self.approve.set_tooltip_text(Some(
            if active.is_some() && !selected_files && !c.has_evidence_focus() {
                if approved_box {
                    "Undo this box’s approval"
                } else {
                    "Approve this box and go to the next review item"
                }
            } else if approved_file {
                "Undo this card’s approval"
            } else {
                "Approve the current changes (Space or V)"
            },
        ));
        self.approve
            .set_sensitive(active.is_some() || evidence_approval.is_some() || selected_files);
        self.viewed.set_sensitive(file.is_some());
        self.viewed.set_label(
            if file.is_some_and(|file| c.review.viewed.borrow().contains(&file)) {
                "✓ File viewed"
            } else {
                "Mark file viewed"
            },
        );
    }
}

fn wrapped(text: &str, class: &str) -> gtk::Label {
    let label = widgets::label(text, &[class]);
    label.set_line_wrap(true);
    label.set_line_wrap_mode(pango::WrapMode::WordChar);
    label.set_max_width_chars(55);
    label.set_selectable(true);
    label
}

fn set_label(label: &gtk::Label, text: &str) {
    if label.text().as_str() != text {
        label.set_text(&widgets::display_text(text));
    }
}
