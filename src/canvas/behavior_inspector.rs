use super::review_flow::GraphNode;
use super::{Canvas, Hit, PatchText, Selection, H, V};
use crate::widgets::{button, display_text, label};
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::{Rc, Weak};

struct Target {
    path: String,
    label: String,
    line: Option<usize>,
    old: bool,
    source: Option<String>,
}

pub(super) struct BehaviorInspector {
    pub(super) widget: gtk::Box,
    canvas: Weak<Canvas>,
    title: gtk::Label,
    picker: gtk::ComboBoxText,
    location: gtk::Label,
    full: gtk::ToggleButton,
    viewed: gtk::CheckButton,
    text: gtk::TextView,
    targets: RefCell<Vec<Target>>,
    updating: Cell<bool>,
    // Present only when this text is actually part of the selectable PR diff.
    first_diff_row: Cell<Option<i32>>,
}

impl BehaviorInspector {
    pub(super) fn new(canvas: &Rc<Canvas>) -> Rc<Self> {
        let widget = gtk::Box::new(V, 3);
        widget.set_margin_start(8);
        widget.set_margin_end(8);
        let header = gtk::Box::new(H, 8);
        let title = label("", &[]);
        title.set_ellipsize(pango::EllipsizeMode::End);
        title.set_width_chars(6);
        header.pack_start(&title, true, true, 0);

        let picker = gtk::ComboBoxText::new();
        picker.set_tooltip_text(Some("Code and evidence for this behavior"));
        for cell in picker.cells() {
            if let Ok(cell) = cell.downcast::<gtk::CellRendererText>() {
                cell.set_max_width_chars(30);
                cell.set_ellipsize(pango::EllipsizeMode::End);
            }
        }
        header.pack_start(&picker, false, false, 0);
        let full = gtk::ToggleButton::with_label("Full file diff");
        header.pack_start(&full, false, false, 0);
        let viewed = gtk::CheckButton::with_label("File viewed");
        viewed.set_tooltip_text(Some(
            "Mark this entire file as reviewed everywhere it appears",
        ));
        header.pack_start(&viewed, false, false, 0);
        let close = button("Close detail");
        header.pack_end(&close, false, false, 0);
        widget.pack_start(&header, false, false, 0);
        let location = label("", &["muted"]);
        location.set_ellipsize(pango::EllipsizeMode::Middle);
        widget.pack_start(&location, false, false, 0);

        let text = gtk::TextView::new();
        text.set_editable(false);
        text.set_monospace(true);
        text.set_cursor_visible(false);
        text.set_left_margin(6);
        Canvas::style_patch_tags(&text);
        text.connect_style_updated(Canvas::style_patch_tags);
        let anchor_tag = gtk::TextTag::new(Some("behavior-line"));
        anchor_tag.set_weight(700);
        text.buffer().unwrap().tag_table().unwrap().add(&anchor_tag);
        let scroll = crate::widgets::scroll(&text);
        scroll.set_overlay_scrolling(false);
        scroll.set_min_content_height(66);
        widget.pack_start(&scroll, true, true, 0);
        widget.show_all();
        widget.set_no_show_all(true);
        widget.hide();

        let pane = Rc::new(Self {
            widget,
            canvas: Rc::downgrade(canvas),
            title,
            picker,
            location,
            full,
            viewed,
            text,
            targets: RefCell::default(),
            updating: Cell::new(false),
            first_diff_row: Cell::new(None),
        });
        pane.picker
            .connect_changed(glib::clone!(@weak pane => move |_| {
                if !pane.updating.get() { pane.render(true); }
            }));
        pane.full
            .connect_toggled(glib::clone!(@weak pane => move |_| {
                if !pane.updating.get() { pane.render(false); }
            }));
        pane.viewed
            .connect_toggled(glib::clone!(@weak pane => move |check| {
                if !pane.updating.get() {
                    if let Some(c) = pane.canvas.upgrade() {
                        if let Some(i) = c.active.get() { c.set_viewed(i, check.is_active()); }
                    }
                }
            }));
        close.connect_clicked(glib::clone!(@weak pane => move |_| pane.close()));
        pane.text
            .buffer()
            .unwrap()
            .connect_mark_set(glib::clone!(@weak pane => move |buf, _, _| {
                if pane.updating.get() { return }
                if let Some(c) = pane.canvas.upgrade() {
                    if let (Some(row), Some(file), Some((start, end))) =
                        (pane.first_diff_row.get(), c.active_file(), buf.selection_bounds()) {
                        c.selection.replace(Some(Selection {
                            path:file.path.clone(),
                            text:buf.text(&start,&end,true).unwrap_or_default().into(),
                            first: row + start.line() + 1,
                            last: row + end.line() + i32::from(end.line_offset() != 0),
                        }));
                    } else {
                        c.selection.take();
                    }
                }
            }));
        pane
    }

    pub(super) fn open(&self, node: &GraphNode, anchor: usize) {
        let Some(a) = node.anchors.get(anchor) else {
            return;
        };
        let mut targets = vec![Target {
            path: node.file.clone(),
            label: "Source".to_owned(),
            line: Some(a.line),
            old: a.side == "base",
            source: a.source.clone(),
        }];
        targets.extend(a.related.iter().map(|link| Target {
            path: link.file.clone(),
            label: link.label.clone(),
            line: link.line,
            old: link.side == "base",
            source: link.source.clone(),
        }));
        self.show(&a.show, targets);
    }

    pub(super) fn open_file(&self, index: usize) {
        let Some(c) = self.canvas.upgrade() else {
            return;
        };
        let file = &c.files[index];
        self.show(
            file.path.rsplit('/').next().unwrap_or(&file.path),
            vec![Target {
                path: file.path.clone(),
                label: "File".into(),
                line: None,
                old: false,
                source: None,
            }],
        );
    }

    fn show(&self, title: &str, targets: Vec<Target>) {
        self.updating.set(true);
        self.picker.remove_all();
        for target in &targets {
            let name = target.path.rsplit('/').next().unwrap_or(&target.path);
            let same_name = targets.iter().any(|other| {
                other.path != target.path && other.path.rsplit('/').next() == Some(name)
            });
            let name = if let Some(folder) = target.path.rsplit('/').nth(1).filter(|_| same_name) {
                format!("{folder}/{name}")
            } else {
                name.to_owned()
            };
            self.picker
                .append_text(&display_text(&format!("{} · {name}", target.label)));
        }
        self.picker.set_visible(targets.len() > 1);
        self.targets.replace(targets);
        self.picker.set_active(Some(0));
        self.title.set_markup(&format!(
            "<b>{}</b>",
            glib::markup_escape_text(&display_text(title))
        ));
        self.title.set_tooltip_text(Some(&display_text(title)));
        self.widget.show();
        self.render(true);
    }

    pub(super) fn close(&self) {
        if !self.widget.is_visible() {
            return;
        }
        self.widget.hide();
        self.first_diff_row.set(None);
        if let Some(c) = self.canvas.upgrade() {
            c.active.set(None);
            c.selection.take();
            c.update_location();
        }
    }

    pub(super) fn sync_viewed(&self) {
        if let Some(c) = self.canvas.upgrade() {
            let prior = self.updating.replace(true);
            self.viewed.set_active(
                c.active
                    .get()
                    .is_some_and(|i| c.viewed.borrow().contains(&i)),
            );
            self.updating.set(prior);
        }
    }

    pub(super) fn highlight_hit(&self, hit: Hit) {
        self.open_file(hit.file);
        let buffer = self.text.buffer().unwrap();
        let start = buffer.iter_at_offset(hit.start);
        buffer.apply_tag_by_name("search-current", &start, &buffer.iter_at_offset(hit.end));
        self.scroll_to(&start);
    }

    fn render(&self, reset_mode: bool) {
        let Some(c) = self.canvas.upgrade() else {
            return;
        };
        let targets = self.targets.borrow();
        let Some(target) = self.picker.active().and_then(|i| targets.get(i as usize)) else {
            return;
        };
        self.updating.set(true);
        c.selection.take();
        let index = c.paths.get(&target.path).copied().or_else(|| {
            target
                .old
                .then(|| c.files.iter().position(|f| f.old_path == target.path))
                .flatten()
        });
        c.active.set(index);
        c.update_location();
        self.sync_viewed();
        self.viewed.set_sensitive(index.is_some());
        let patch = index.map(|i| &c.patches[i]);
        let anchor = patch.and_then(|p| p.source_row(target.line?, target.old));
        self.full
            .set_visible(target.line.is_some() && patch.is_some());
        if reset_mode {
            self.full.set_active(false);
        }
        let complete = target.line.is_none() || self.full.is_active();
        let side = if target.old { "Base" } else { "Head" };
        let status = match (anchor, target.line) {
            (Some((_, "add")), _) => "Added",
            (Some((_, "del")), _) => "Removed",
            (_, Some(_)) => "Source context",
            _ => "File diff",
        };
        let location = match target.line {
            Some(line) => format!("{status}   ·   {side} L{line}   ·   {}", target.path),
            None => format!("{status}   ·   {}", target.path),
        };
        self.location.set_text(&display_text(&location));
        self.location
            .set_tooltip_text(Some(&display_text(&location)));
        let buffer = self.text.buffer().unwrap();
        self.first_diff_row.set(None);
        match (patch, anchor) {
            (Some(p), _) if complete => {
                self.first_diff_row.set(Some(0));
                set_patch(&buffer, p, &p.content, 0);
                if let Some((row, _)) = anchor {
                    self.mark_line(row as i32);
                }
            }
            (Some(p), Some((row, _))) => {
                let rows = p.excerpt_rows(row);
                let (excerpt, first_char) = slice_rows(&p.content, rows.clone());
                self.first_diff_row.set(Some(rows.start as i32));
                set_patch(&buffer, p, excerpt, first_char);
                self.mark_line((row - rows.start) as i32);
            }
            _ => match (&target.source, target.line) {
                (Some(source), Some(line)) => {
                    buffer.set_text(&display_text(&format!("{line:>5}   {source}")))
                }
                (_, Some(line)) => buffer.set_text(&format!("Line {line} is outside the PR diff.")),
                _ => buffer.set_text("No file diff for this source."),
            },
        }
        self.updating.set(false);
    }

    fn mark_line(&self, row: i32) {
        let buffer = self.text.buffer().unwrap();
        let start = buffer.iter_at_line(row);
        let mut end = start;
        end.forward_to_line_end();
        buffer.apply_tag_by_name("behavior-line", &start, &end);
        self.scroll_to(&start);
    }

    fn scroll_to(&self, position: &gtk::TextIter) {
        // A mark scrolls after GTK validates the newly replaced text layout.
        let buffer = self.text.buffer().unwrap();
        buffer.place_cursor(position);
        if let Some(mark) = buffer.get_insert() {
            self.text.scroll_to_mark(&mark, 0., true, 0., 0.35);
        }
    }
}

fn slice_rows(text: &str, rows: Range<usize>) -> (&str, i32) {
    let mut lines = text.split_inclusive('\n');
    let start: usize = lines.by_ref().take(rows.start).map(str::len).sum();
    let size: usize = lines.take(rows.len()).map(str::len).sum();
    (
        text[start..start + size].trim_end_matches('\n'),
        text[..start].chars().count() as i32,
    )
}

fn set_patch(buffer: &gtk::TextBuffer, patch: &PatchText, content: &str, offset: i32) {
    buffer.set_text(content);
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

#[cfg(test)]
mod tests {
    use super::super::model::patch_text;
    use super::*;

    #[test]
    fn selects_the_correct_side_and_hunk_even_when_line_numbers_overlap() {
        let p = patch_text("@@ -34,2 +34,2 @@\n égal\n-throw unknown\n+throw typed\n@@ -97,1 +97,1 @@\n-before\n+after\n");
        let (base, kind) = p.source_row(35, true).unwrap();
        assert_eq!((base, kind), (1, "del"));
        let (head, kind) = p.source_row(35, false).unwrap();
        assert_eq!((head, kind), (2, "add"));
        assert_eq!(p.source_row(34, false), Some((0, "context")));
        assert_eq!(p.source_row(52, false), None);
        assert_eq!(p.source_row(0, true), None);
        assert_eq!(p.excerpt_rows(head), 0..3);
        let row = p.source_row(97, false).unwrap().0;
        let (excerpt, offset) = slice_rows(&p.content, p.excerpt_rows(row));
        assert!(excerpt.contains("before") && excerpt.contains("after"));
        assert!(!excerpt.contains("typed"));
        assert_eq!(
            p.content.chars().skip(offset as usize).collect::<String>(),
            excerpt
        );
    }

    #[test]
    fn added_deleted_and_renamed_files_do_not_invent_a_source_line() {
        let p =
            patch_text("similarity index 80%\nrename from a\nrename to b\n@@ -0,0 +1,1 @@\n+new\n");
        assert_eq!(p.source_row(1, true), None);
        let row = p.source_row(1, false).unwrap().0;
        let (excerpt, _) = slice_rows(&p.content, p.excerpt_rows(row));
        assert!(excerpt.contains("new") && !excerpt.contains("rename from"));
        let deleted = patch_text("@@ -1,1 +0,0 @@\n-old\n");
        assert_eq!(deleted.source_row(1, true), Some((0, "del")));
        assert_eq!(deleted.source_row(1, false), None);
    }
}
