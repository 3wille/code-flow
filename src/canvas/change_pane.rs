//! Render each flow's complete pinned hunks alongside its behavior diagram.
use super::{Canvas, H, V};
use crate::{theme, widgets};
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

pub(super) struct ChangePane {
    pub widget: gtk::Box,
    summary: gtk::Label,
    coverage: gtk::Label,
    files: gtk::FlowBox,
    text: gtk::TextView,
    group: Cell<Option<usize>>,
    file_lines: RefCell<HashMap<usize, i32>>,
    patch_lines: RefCell<HashMap<(usize, usize), i32>>,
}

impl ChangePane {
    pub fn new() -> Self {
        let widget = gtk::Box::new(V, 4);
        widget.set_no_show_all(true);
        widget.set_size_request(440, -1);
        theme::style(&widget, "flow-changes");
        let title = widgets::label("Changes in this flow", &["flow-changes-title"]);
        let heading = gtk::Box::new(H, 4);
        heading.pack_start(&title, true, true, 0);
        let summary = widgets::label("", &[]);
        heading.pack_end(&summary, false, false, 0);
        widget.pack_start(&heading, false, false, 0);
        let coverage = widgets::label("", &["muted"]);
        coverage.set_line_wrap(true);
        widget.pack_start(&coverage, false, false, 0);

        let files = gtk::FlowBox::new();
        files.set_selection_mode(gtk::SelectionMode::None);
        files.set_min_children_per_line(1);
        files.set_max_children_per_line(4);
        files.set_valign(gtk::Align::Start);
        let paths = widgets::scroll(&files);
        paths.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        paths.set_max_content_height(99);
        paths.set_propagate_natural_height(true);
        widget.pack_start(&paths, false, false, 0);

        let text = gtk::TextView::new();
        text.set_editable(false);
        text.set_monospace(true);
        text.set_left_margin(8);
        text.set_right_margin(8);
        if let Some(a) = text.accessible() {
            a.set_name("Changes in this flow");
        }
        let title_tag = gtk::TextTag::new(Some("file-heading"));
        title_tag.set_weight(700);
        title_tag.set_wrap_mode(gtk::WrapMode::WordChar);
        title_tag.set_pixels_above_lines(12);
        text.buffer().unwrap().tag_table().unwrap().add(&title_tag);
        let role_tag = gtk::TextTag::new(Some("file-role"));
        role_tag.set_wrap_mode(gtk::WrapMode::WordChar);
        text.buffer().unwrap().tag_table().unwrap().add(&role_tag);
        Canvas::style_patch_tags(&text);
        text.connect_style_updated(Canvas::style_patch_tags);
        let scroll = widgets::scroll(&text);
        scroll.set_overlay_scrolling(false);
        widget.pack_start(&scroll, true, true, 0);
        for child in widget.children() {
            child.show_all();
        }
        Self {
            widget,
            summary,
            coverage,
            files,
            text,
            group: Cell::new(None),
            file_lines: RefCell::default(),
            patch_lines: RefCell::default(),
        }
    }

    pub fn update(&self, c: &Canvas, republished: bool) {
        let flow = c.flow.borrow();
        self.widget.set_visible(flow.is_some());
        let Some(flow) = flow.as_ref() else {
            self.group.set(None);
            return;
        };
        let group = c.graph_group.get();
        let same_group = self.group.replace(Some(group)) == Some(group);
        if same_group && !republished {
            return;
        }
        let changes = &flow.changes.groups[group];
        let all = &flow.changes.all;
        self.summary
            .set_text(&format!("+{}  −{}", changes.additions, changes.deletions));
        let mut coverage = format!(
            "{} files · {} hunks assigned to this flow",
            changes.files.len(),
            changes.hunks
        );
        if flow.graphs[group].is_some() {
            let direct: usize = changes.files.iter().map(|file| file.direct_lines).sum();
            coverage.push_str(&format!(
                "\nDiagram steps point to {direct} of {} changed lines",
                changes.additions + changes.deletions
            ));
        }
        coverage.push_str(&format!(
            "\nPR total · {} files · {} hunks (+{} −{})",
            all.files.len(),
            all.hunks,
            all.additions,
            all.deletions
        ));
        self.coverage.set_text(&coverage);
        let buffer = self.text.buffer().unwrap();
        let top = self.text.visible_rect().y();
        let (first, _) = self.text.line_at_y(top);
        let mut file_lines = self.file_lines.borrow_mut();
        let previous = same_group
            .then(|| {
                file_lines
                    .iter()
                    .filter(|(_, start)| **start <= first.line())
                    .max_by_key(|(_, start)| **start)
                    .map(|(&file, &start)| (file, first.line() - start))
            })
            .flatten();
        widgets::clear(&self.files);
        file_lines.clear();
        let mut patch_lines = self.patch_lines.borrow_mut();
        patch_lines.clear();
        let mut content = String::new();
        let mut spans = Vec::new();
        let mut line = 0;
        let mut names = HashMap::new();
        for entry in &changes.files {
            let name = c.files[entry.file].path.rsplit('/').next().unwrap();
            *names.entry(name).or_insert(0) += 1;
        }
        for entry in &changes.files {
            let file = &c.files[entry.file];
            let path = &file.path;
            let name = path.rsplit('/').next().unwrap_or(path);
            self.add_file_button(path, name, names[name] > 1, line);
            file_lines.insert(entry.file, line);
            content.push_str(&widgets::display_text(path));
            content.push('\n');
            spans.push(("file-heading", line, line + 1));
            line += 1;
            if flow.positions[entry.file].0 == group {
                if let Some(reason) = flow.file_roles.get(path) {
                    let reason = widgets::display_text(reason);
                    content.push_str("File role · ");
                    content.push_str(&reason);
                    content.push('\n');
                    let end = line + reason.bytes().filter(|&ch| ch == b'\n').count() as i32 + 1;
                    spans.push(("file-role", line, end));
                    line = end;
                }
            }
            let mut in_hunk = false;
            for range in &entry.ranges {
                patch_lines.insert((entry.file, range.start), line);
                for row in widgets::display_text(&file.patch[range.clone()]).lines() {
                    if row.starts_with("diff --git ") {
                        in_hunk = false;
                    }
                    in_hunk |= row.starts_with("@@ ");
                    if !in_hunk
                        && ["diff --git ", "index ", "--- ", "+++ "]
                            .iter()
                            .any(|p| row.starts_with(p))
                    {
                        continue;
                    }
                    let tag = match (in_hunk, row.as_bytes().first()) {
                        (true, Some(b'+')) => "add",
                        (true, Some(b'-')) => "del",
                        _ => "context",
                    };
                    if let Some((_, _, end)) = spans
                        .last_mut()
                        .filter(|(t, _, end)| *t == tag && *end == line)
                    {
                        *end += 1;
                    } else {
                        spans.push((tag, line, line + 1));
                    }
                    content.push_str(row);
                    content.push('\n');
                    line += 1;
                }
            }
            content.push('\n');
            line += 1;
        }
        self.files.show_all();
        buffer.set_text(&content);
        for (tag, start, end) in spans {
            buffer.apply_tag_by_name(tag, &buffer.iter_at_line(start), &buffer.iter_at_line(end));
        }
        let restore = previous
            .and_then(|(file, delta)| file_lines.get(&file).map(|start| start + delta))
            .unwrap_or(0);
        scroll_to(&self.text, restore.min(buffer.line_count() - 1));
    }

    fn add_file_button(&self, path: &str, name: &str, duplicate: bool, line: i32) {
        let short = if let Some(dir) = path.rsplit('/').nth(1).filter(|_| duplicate) {
            format!("{dir}/{name}")
        } else {
            name.to_owned()
        };
        let button = widgets::button(&short);
        theme::style(&button, "flow-change-file");
        if let Some(label) = button.child().and_then(|w| w.downcast::<gtk::Label>().ok()) {
            label.set_max_width_chars(23);
            label.set_ellipsize(pango::EllipsizeMode::Middle);
        }
        button.set_tooltip_text(Some(&widgets::display_text(path)));
        if let Some(a) = button.accessible() {
            a.set_name(&widgets::display_text(&format!("Show changes in {path}")));
        }
        button.connect_clicked(
            glib::clone!(@weak self.text as text => move |_| scroll_to(&text, line)),
        );
        self.files.insert(&button, -1);
    }

    pub fn reveal_patch(&self, file: usize, offset: usize) {
        if let Some(&line) = self.patch_lines.borrow().get(&(file, offset)) {
            scroll_to(&self.text, line);
        }
    }

    pub fn reveal(&self, file: usize) {
        if let Some(&line) = self.file_lines.borrow().get(&file) {
            scroll_to(&self.text, line);
        }
    }
}

fn scroll_to(text: &gtk::TextView, line: i32) {
    let buffer = text.buffer().unwrap();
    let at = buffer.iter_at_line(line);
    buffer.place_cursor(&at);
    if let Some(mark) = buffer.get_insert() {
        text.scroll_to_mark(&mark, 0., true, 0., 0.);
    }
}
