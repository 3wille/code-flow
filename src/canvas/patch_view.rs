//! Read-only code presentation shared by review cards and the code pane.
use super::PatchText;
use crate::{theme, widgets};
use gtk::prelude::*;

pub(super) fn text() -> gtk::TextView {
    let text = widgets::read_only_code();
    style_patch_tags(&text);
    text.connect_style_updated(style_patch_tags);
    text
}

fn style_patch_tags(text: &gtk::TextView) {
    let table = text.buffer().unwrap().tag_table().unwrap();
    // GTK text tags store concrete RGBA values rather than symbolic CSS colors.
    if table
        .lookup("context")
        .and_then(|tag| tag.foreground_rgba())
        == Some(theme::color(text, "text_dim"))
    {
        return;
    }
    for (tag, bg, fg) in [
        ("add", "add_bg", "add_fg"),
        ("del", "del_bg", "del_fg"),
        ("context", "bg", "text_dim"),
        ("search-hit", "hit_bg", "hit_fg"),
        ("search-current", "current_bg", "current_fg"),
    ] {
        let style = table.lookup(tag).unwrap_or_else(|| {
            let style = gtk::TextTag::new(Some(tag));
            table.add(&style);
            style
        });
        let background = theme::color(text, bg);
        let foreground = theme::color(text, fg);
        if tag.starts_with("search") {
            style.set_background_rgba(Some(&background));
        } else {
            style.set_paragraph_background_rgba(Some(&background));
        }
        style.set_foreground_rgba(Some(&foreground));
    }
}

pub(super) fn set_patch(buffer: &gtk::TextBuffer, patch: &PatchText, content: &str, offset: i32) {
    buffer.set_text(content);
    apply_ranges(buffer, patch, offset);
}

pub(super) fn apply_ranges(buffer: &gtk::TextBuffer, patch: &PatchText, offset: i32) {
    let end = offset + buffer.char_count();
    for &(kind, first, last) in &patch.ranges {
        let from = first.max(offset);
        let to = last.min(end);
        if from < to {
            buffer.apply_tag_by_name(
                kind,
                &buffer.iter_at_offset(from - offset),
                &buffer.iter_at_offset(to - offset),
            );
        }
    }
}
