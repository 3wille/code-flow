//! Render each flow's complete pinned hunks alongside its behavior diagram.
use super::{flow_patch::FlowPatch, review_flow::GraphNode};
use super::{Canvas, H, V};
use crate::{theme, widgets};
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

pub(super) struct ChangePane {
    pub widget: gtk::Box,
    pub focus: super::review_focus::ReviewFocus,
    summary: gtk::Label,
    coverage: gtk::Label,
    files: gtk::FlowBox,
    text: gtk::TextView,
    _selection_drag: gtk::GestureDrag,
    definition_click: gtk::GestureMultiPress,
    font: gtk::CssProvider,
    group: Cell<Option<usize>>,
    file_lines: RefCell<HashMap<usize, i32>>,
    patch_lines: RefCell<HashMap<(usize, usize), i32>>,
    raw_lines: RefCell<HashMap<(usize, usize), i32>>,
    source_lines: RefCell<HashMap<(usize, bool, usize), i32>>,
    temporary_source: Cell<Option<i32>>,
    temporary_location: RefCell<Option<(String, bool, usize)>>,
}

impl ChangePane {
    pub fn new() -> Self {
        let widget = gtk::Box::new(V, 4);
        widget.set_no_show_all(true);
        theme::style(&widget, "flow-changes");
        let focus = super::review_focus::ReviewFocus::new();
        widget.pack_start(&focus.heading, false, false, 0);
        let heading = gtk::Box::new(H, 8);
        theme::style(&heading, "map-code-filebar");
        heading.pack_start(&focus.path, true, true, 0);
        let summary = widgets::label("", &["muted"]);
        let options = gtk::MenuButton::new();
        options.set_label("Code");
        options.set_tooltip_text(Some("Code font, files and change counts"));
        let popover = gtk::Popover::new(Some(&options));
        let settings = gtk::Box::new(V, 8);
        settings.set_margin(12);
        popover.add(&settings);
        options.set_popover(Some(&popover));
        heading.pack_end(&options, false, false, 0);
        heading.pack_end(&summary, false, false, 0);
        widget.pack_start(&heading, false, false, 0);
        let coverage = widgets::label("", &["muted"]);
        coverage.set_line_wrap(true);
        settings.pack_start(&coverage, false, false, 0);

        let files = gtk::FlowBox::new();
        files.set_selection_mode(gtk::SelectionMode::None);
        files.set_min_children_per_line(1);
        files.set_max_children_per_line(4);
        files.set_valign(gtk::Align::Start);
        let paths = widgets::scroll(&files);
        paths.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        paths.set_max_content_height(99);
        paths.set_propagate_natural_height(true);
        paths.set_min_content_width(250);
        settings.pack_start(&paths, false, false, 0);

        let text = super::patch_view::text();
        text.set_left_margin(8);
        text.set_right_margin(8);
        text.set_pixels_below_lines(2);
        let path = crate::backend::state_dir().join("flow-code-font-size");
        let size = std::fs::read_to_string(&path)
            .ok()
            .and_then(|value| value.trim().parse::<i32>().ok())
            .unwrap_or(14)
            .clamp(8, 24);
        let size_control = gtk::SpinButton::with_range(8., 24., 1.);
        size_control.set_value(size.into());
        size_control.set_tooltip_text(Some("Code font size in pixels"));
        if let Some(accessible) = size_control.accessible() {
            accessible.set_name("Code font size");
        }
        let font_row = gtk::Box::new(H, 8);
        font_row.pack_start(&widgets::label("Code font size", &[]), true, true, 0);
        font_row.pack_end(&size_control, false, false, 0);
        settings.pack_start(&font_row, false, false, 0);
        let shortcut = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };
        settings.pack_start(
            &widgets::label(
                &format!("{shortcut}-click a JS or TypeScript symbol to go to its definition."),
                &["muted"],
            ),
            false,
            false,
            0,
        );
        settings.show_all();
        let font = theme::provider(&format!("textview {{ font-size: {size}px; }}"));
        text.style_context()
            .add_provider(&font, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
        size_control.connect_value_changed(glib::clone!(@strong font => move |control| {
            let size = control.value_as_int();
            font.load_from_data(format!("textview {{ font-size: {size}px; }}").as_bytes())
                .expect("valid code font CSS");
            if let Err(error) = std::fs::write(&path, size.to_string()) {
                eprintln!("Could not save code font size: {error}");
            }
        }));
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
        let reviewed_tag = gtk::TextTag::new(Some("reviewed-in-flow"));
        reviewed_tag.set_style(pango::Style::Italic);
        text.buffer()
            .unwrap()
            .tag_table()
            .unwrap()
            .add(&reviewed_tag);
        let step_tag = gtk::TextTag::new(Some("flow-current-step"));
        step_tag.set_weight(700);
        step_tag.set_underline(pango::Underline::Single);
        text.buffer().unwrap().tag_table().unwrap().add(&step_tag);
        let excerpt_tag = gtk::TextTag::new(Some("flow-current-excerpt"));
        text.buffer()
            .unwrap()
            .tag_table()
            .unwrap()
            .add(&excerpt_tag);
        let style_step = |text: &gtk::TextView, tag: &gtk::TextTag| {
            let background = theme::color(text, "flow_step_bg");
            let foreground = theme::color(text, "flow_step_fg");
            if tag.paragraph_background_rgba() != Some(background) {
                tag.set_paragraph_background_rgba(Some(&background));
                tag.set_background_rgba(Some(&background));
            }
            if tag.foreground_rgba() != Some(foreground) {
                tag.set_foreground_rgba(Some(&foreground));
            }
        };
        style_step(&text, &step_tag);
        style_step(&text, &excerpt_tag);
        text.connect_style_updated(move |text| {
            style_step(text, &step_tag);
            style_step(text, &excerpt_tag);
        });
        super::diff_syntax::style(&text);
        text.connect_style_updated(super::diff_syntax::style);
        let scroll = widgets::scroll(&text);
        scroll.set_overlay_scrolling(false);
        let selection_drag = super::code_selection::bind(&text);
        let definition_click = super::definition_view::gesture(&text);
        widget.pack_start(&scroll, true, true, 0);
        widget.pack_end(&focus.footer, false, false, 0);
        for child in widget.children() {
            child.show_all();
        }
        Self {
            widget,
            focus,
            summary,
            coverage,
            files,
            text,
            _selection_drag: selection_drag,
            definition_click,
            font,
            group: Cell::new(None),
            file_lines: RefCell::default(),
            patch_lines: RefCell::default(),
            raw_lines: RefCell::default(),
            source_lines: RefCell::default(),
            temporary_source: Cell::new(None),
            temporary_location: RefCell::default(),
        }
    }

    pub fn update(&self, c: &std::rc::Rc<Canvas>, republished: bool) {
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
            .set_text(&format!("+{} / −{}", changes.additions, changes.deletions));
        self.summary.set_tooltip_text(Some(&format!(
            "{} changed lines in this flow",
            changes.additions + changes.deletions
        )));
        let mut coverage = format!(
            "{} files · {} hunks assigned to this flow",
            changes.files.len(),
            changes.hunks
        );
        if flow.graphs[group].is_some() {
            let direct: usize = changes.files.iter().map(|file| file.direct_lines).sum();
            coverage.push_str(&format!(
                "\nFlow cards cover {direct} of {} changed lines",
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
        let patch = FlowPatch::build(&c.files, flow, group);
        let content_end = self
            .temporary_source
            .get()
            .map_or_else(|| buffer.end_iter(), |row| buffer.iter_at_line(row));
        if same_group
            && buffer
                .text(&buffer.start_iter(), &content_end, true)
                .is_some_and(|displayed| displayed.as_str() == patch.content)
        {
            drop(file_lines);
            self.sync_reviewed_in_flow(c);
            return;
        }
        widgets::clear(&self.files);
        self.temporary_source.set(None);
        self.temporary_location.take();
        for entry in &patch.files {
            let path = &c.files[entry.file].path;
            let name = path.rsplit('/').next().unwrap_or(path);
            self.add_file_button(c, entry.file, path, name, entry.duplicate_name);
        }
        *file_lines = patch.file_lines;
        self.patch_lines.replace(patch.patch_lines);
        self.raw_lines.replace(patch.raw_lines);
        self.source_lines.replace(patch.source_lines);
        let content = patch.content;
        let spans = patch.spans;
        self.files.show_all();
        buffer.set_text(&content);
        for (tag, start, end) in spans {
            buffer.apply_tag_by_name(tag, &buffer.iter_at_line(start), &buffer.iter_at_line(end));
        }
        super::diff_syntax::apply(&buffer, patch.syntax);
        let restore = previous
            .and_then(|(file, delta)| file_lines.get(&file).map(|start| start + delta))
            .unwrap_or(0);
        scroll_to(&self.text, restore.min(buffer.line_count() - 1));
        self.sync_reviewed_in_flow(c);
    }

    pub fn selection(&self, c: &Canvas) -> Option<super::Selection> {
        if !self.text.is_mapped() {
            return None;
        }
        let buffer = self.text.buffer()?;
        let (start, end) = buffer.selection_bounds()?;
        let first = start.line();
        let last = end.line() - i32::from(end.line_offset() == 0);
        let files = self.file_lines.borrow();
        let (&file, &heading) = files
            .iter()
            .filter(|(_, row)| **row <= first)
            .max_by_key(|(_, row)| **row)?;
        if files.values().any(|&row| row > heading && row <= last)
            || self.temporary_source.get().is_some_and(|row| row <= last)
        {
            return None;
        }
        let source_lines = self.source_lines.borrow();
        let rows = source_lines
            .iter()
            .filter_map(|(&(i, base, line), &visible)| {
                if i != file || !(first..=last).contains(&visible) {
                    return None;
                }
                c.patches[file]
                    .source_row(line, base)
                    .map(|(row, _)| row + 1)
            });
        Some(super::Selection {
            path: c.files.get(file)?.path.clone(),
            text: buffer.text(&start, &end, true)?.into(),
            first: i32::try_from(rows.clone().min()?).ok()?,
            last: i32::try_from(rows.max()?).ok()?,
        })
    }

    pub fn sync_reviewed_in_flow(&self, c: &Canvas) {
        let buffer = self.text.buffer().unwrap();
        let start = buffer.start_iter();
        let end = buffer.end_iter();
        buffer.remove_tag_by_name("reviewed-in-flow", &start, &end);
        let flow = c.flow.borrow();
        let Some(flow) = flow.as_ref() else { return };
        let approved = c.review.approved_boxes.borrow();
        let lines = self.source_lines.borrow();
        let mut visible = std::collections::BTreeSet::new();
        for item in flow
            .box_reviews
            .iter()
            .flatten()
            .filter(|item| approved.contains(&item.key))
        {
            let Some(file) = item.file else { continue };
            for &row in &item.rows {
                for base in [true, false] {
                    if let Some(line) = c.patches[file].source_line(row, base) {
                        if let Some(&row) = lines.get(&(file, base, line)) {
                            visible.insert(row);
                        }
                    }
                }
            }
        }
        for &row in &visible {
            let start = buffer.iter_at_line(row);
            let mut end = start;
            end.forward_to_line_end();
            buffer.apply_tag_by_name("reviewed-in-flow", &start, &end);
        }
        let current = self.coverage.text();
        let main = current
            .split("\nReviewed in flow:")
            .next()
            .unwrap_or_default();
        if visible.is_empty() {
            self.coverage.set_text(main);
        } else {
            self.coverage.set_text(&format!(
                "{main}\nReviewed in flow: {} lines (italic)",
                visible.len()
            ));
        }
    }

    fn add_file_button(
        &self,
        c: &std::rc::Rc<Canvas>,
        file: usize,
        path: &str,
        name: &str,
        duplicate: bool,
    ) {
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
        button.connect_clicked(glib::clone!(@weak c => move |_| {
            c.focus_evidence_file(file);
            c.changes.reveal(file);
        }));
        self.files.insert(&button, -1);
    }

    pub fn reveal_patch(&self, file: usize, offset: usize, excerpt: &[std::ops::Range<usize>]) {
        let raw_lines = self.raw_lines.borrow();
        let rows: Vec<_> = excerpt
            .iter()
            .filter_map(|line| raw_lines.get(&(file, line.start)).copied())
            .collect();
        if let Some(&first) = rows.first() {
            for &row in &rows {
                self.highlight_row(row, "flow-current-excerpt");
            }
            scroll_to_with_context(&self.text, first, 0.25);
        } else if let Some(&row) = self.patch_lines.borrow().get(&(file, offset)) {
            self.highlight_row(row, "flow-current-excerpt");
            scroll_to_with_context(&self.text, row, 0.25);
        }
    }

    pub fn reveal(&self, file: usize) {
        if let Some(&line) = self.file_lines.borrow().get(&file) {
            self.highlight_row(line, "flow-current-excerpt");
            scroll_to(&self.text, line);
        }
    }

    pub fn clear_step_highlight(&self) {
        let buffer = self.text.buffer().unwrap();
        for tag in ["flow-current-step", "flow-current-excerpt"] {
            buffer.remove_tag_by_name(tag, &buffer.start_iter(), &buffer.end_iter());
        }
        if let Some(row) = self.temporary_source.take() {
            buffer.delete(&mut buffer.iter_at_line(row), &mut buffer.end_iter());
        }
        self.temporary_location.take();
    }

    pub fn apply_font(&self, text: &gtk::TextView) {
        text.style_context()
            .add_provider(&self.font, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
    }

    fn highlight_row(&self, row: i32, tag: &str) {
        let buffer = self.text.buffer().unwrap();
        let start = buffer.iter_at_line(row);
        let mut end = start;
        end.forward_to_line_end();
        buffer.apply_tag_by_name(tag, &start, &end);
    }

    pub fn focus_step(&self, c: &Canvas, node: &GraphNode, index: usize) {
        let Some(anchor) = node.anchors.get(index) else {
            return;
        };
        let buffer = self.text.buffer().unwrap();
        self.clear_step_highlight();
        let file = c
            .files
            .iter()
            .position(|file| file.path == node.file || file.old_path == node.file);
        let row = file.and_then(|file| {
            self.source_lines
                .borrow()
                .get(&(file, anchor.side == "base", anchor.line))
                .copied()
        });
        let row = row.unwrap_or_else(|| {
            let row = buffer.end_iter().line();
            let source = anchor
                .source
                .as_deref()
                .unwrap_or("Source is outside the changes shown in this flow.");
            let text = format!("{} · line {}\n{}", node.file, anchor.line, source);
            buffer.insert(&mut buffer.end_iter(), &widgets::display_text(&text));
            self.temporary_source.set(Some(row));
            self.temporary_location.replace(Some((
                node.file.clone(),
                anchor.side == "base",
                anchor.line,
            )));
            row + 1
        });
        let start = buffer.iter_at_line(row);
        let mut end = start;
        end.forward_to_line_end();
        self.highlight_row(row, "flow-current-step");
        let line = buffer.text(&start, &end, true).unwrap_or_default();
        let code = if self.temporary_source.get().is_none() {
            line.get(1..).unwrap_or_default()
        } else {
            line.as_str()
        };
        let column = line.len() - code.trim_start().len();
        let mut focus = start;
        if !code.trim().is_empty() {
            focus.forward_chars(line[..column].chars().count() as i32);
        }
        buffer.place_cursor(&focus);
        if let Some(mark) = buffer.get_insert() {
            self.text.scroll_to_mark(&mark, 0., true, 0.15, 0.25);
        }
    }

    pub fn bind_definition(&self, c: &std::rc::Rc<Canvas>, head: &str) {
        let weak = std::rc::Rc::downgrade(c);
        super::definition_view::bind(
            &self.definition_click,
            &self.text,
            head.to_owned(),
            move |at| {
                let c = weak.upgrade()?;
                c.changes.definition_location(&c, at)
            },
        );
    }

    fn definition_location(
        &self,
        c: &Canvas,
        at: &gtk::TextIter,
    ) -> Option<super::definition_view::SourceLocation> {
        let row = at.line();
        let (path, line, prefix) = if self
            .temporary_source
            .get()
            .is_some_and(|start| row == start + 1)
        {
            let location = self.temporary_location.borrow();
            let (path, base, line) = location.as_ref()?;
            if *base {
                return None;
            }
            (path.clone(), *line, 0)
        } else {
            let (&(file, _, line), _) = self
                .source_lines
                .borrow()
                .iter()
                .find(|(&(_, base, _), &visible)| !base && visible == row)?;
            (c.files[file].path.clone(), line, 1)
        };
        super::diff_syntax::Language::from_path(&path)?;
        if at.line_offset() < prefix {
            return None;
        }
        let buffer = self.text.buffer()?;
        let start = buffer.iter_at_line_offset(row, prefix);
        let before = buffer.text(&start, at, true)?;
        let column = before.encode_utf16().count() + 1;
        Some(super::definition_view::SourceLocation { path, line, column })
    }
}

fn scroll_to(text: &gtk::TextView, line: i32) {
    scroll_to_with_context(text, line, 0.);
}

fn scroll_to_with_context(text: &gtk::TextView, line: i32, alignment: f64) {
    let buffer = text.buffer().unwrap();
    let at = buffer.iter_at_line(line);
    buffer.place_cursor(&at);
    if let Some(mark) = buffer.get_insert() {
        text.scroll_to_mark(&mark, 0., true, 0., alignment);
    }
}
