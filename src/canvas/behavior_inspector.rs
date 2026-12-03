use super::{patch_view::set_patch, review_flow::GraphNode};
use super::{Canvas, Hit, PatchText, Selection, H, V};
use crate::widgets::{button, display_text, label};
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::{Rc, Weak};

mod revision;

struct Target {
    path: String,
    line: Option<usize>,
    old: bool,
    source: Option<String>,
    // Adjacent statements on this side delimit the source owned by this step.
    previous: Option<usize>,
    following: Option<usize>,
}

enum DiffRows {
    Contiguous(i32),
    Source(Vec<i32>),
}

impl DiffRows {
    fn one_based(&self, line: i32) -> Option<i32> {
        let row = match self {
            Self::Contiguous(first) => first + line,
            Self::Source(rows) => *rows.get(usize::try_from(line).ok()?)?,
        };
        Some(row + 1)
    }
}

pub(super) struct BehaviorInspector {
    pub(super) widget: gtk::Box,
    canvas: Weak<Canvas>,
    title: gtk::Label,
    why: gtk::Label,
    location: gtk::Label,
    since: gtk::ToggleButton,
    progress: gtk::Label,
    text: gtk::TextView,
    target: RefCell<Option<Target>>,
    step_title: RefCell<Option<String>>,
    box_index: Cell<Option<usize>>,
    updating: Cell<bool>,
    // Present only when this text is actually part of the selectable PR diff.
    diff_rows: RefCell<Option<DiffRows>>,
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

        let since = gtk::ToggleButton::with_label("Since your review");
        since.set_tooltip_text(Some("Compare this box with its previous review"));
        header.pack_start(&since, false, false, 0);

        let close = button("Close detail");
        close.set_tooltip_text(Some("Show all changes in this flow"));
        header.pack_end(&close, false, false, 0);
        widget.pack_start(&header, false, false, 0);

        let review = gtk::Box::new(H, 8);
        let location = label("", &["muted"]);
        location.set_ellipsize(pango::EllipsizeMode::Middle);
        review.pack_start(&location, true, true, 0);

        let progress = label("", &["muted"]);
        review.pack_start(&progress, false, false, 0);

        widget.pack_start(&review, false, false, 0);

        let why = label("", &["muted"]);
        why.set_selectable(true);
        why.set_line_wrap(true);
        why.set_max_width_chars(100);
        why.set_no_show_all(true);
        widget.pack_start(&why, false, false, 0);
        let text = super::patch_view::text();
        text.set_cursor_visible(false);
        text.set_left_margin(6);
        canvas.changes.apply_font(&text);
        let anchor_tag = gtk::TextTag::new(Some("behavior-line"));
        anchor_tag.set_weight(700);
        anchor_tag.set_underline(pango::Underline::Single);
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
            why,
            location,
            since,
            progress,
            text,
            target: RefCell::default(),
            step_title: RefCell::default(),
            box_index: Cell::new(None),
            updating: Cell::new(false),
            diff_rows: RefCell::default(),
        });
        pane.since
            .connect_toggled(glib::clone!(@weak pane => move |_| {
                if !pane.updating.get() {
                    pane.render();
                }
            }));
        close.connect_clicked(glib::clone!(@weak pane => move |_| pane.close()));
        pane.text
            .buffer()
            .unwrap()
            .connect_mark_set(glib::clone!(@weak pane => move |buf, _, _| {
                if pane.updating.get() { return }
                if let Some(c) = pane.canvas.upgrade() {
                    let selection = buf.selection_bounds().and_then(|(start, end)| {
                        let file = c.active_file()?;
                        let mapping = pane.diff_rows.borrow();
                        let rows = mapping.as_ref()?;
                        Some(Selection {
                            path:file.path.clone(),
                            text:buf.text(&start,&end,true).unwrap_or_default().into(),
                            first: rows.one_based(start.line())?,
                            last: rows.one_based(end.line() - i32::from(end.line_offset() == 0))?,
                        })
                    });
                    c.selection.replace(selection);
                }
            }));
        pane
    }

    pub(super) fn open(&self, index: usize, node: &GraphNode, anchor: usize) {
        let Some(a) = node.anchors.get(anchor) else {
            return;
        };
        let target = Target {
            path: node.file.clone(),
            line: Some(a.line),
            old: a.side == "base",
            source: a.source.clone(),
            previous: node
                .anchors
                .iter()
                .filter(|s| s.side == a.side && s.line < a.line)
                .map(|s| s.line)
                .max(),
            following: node
                .anchors
                .iter()
                .filter(|s| s.side == a.side && s.line > a.line)
                .map(|s| s.line)
                .min(),
        };
        self.box_index.set(Some(index));
        self.show(Some(&a.show), target);
        if let Some(stack) = self.stack() {
            stack.set_visible_child_name("changes");
        }
    }

    fn stack(&self) -> Option<gtk::Stack> {
        self.widget.parent()?.downcast().ok()
    }

    fn show_review_page(&self) {
        if let Some(stack) = self.stack() {
            stack.set_visible_child_name("file-review");
        }
    }

    fn open_file(&self, index: usize) {
        let Some(c) = self.canvas.upgrade() else {
            return;
        };
        let file = &c.files[index];
        self.box_index.set(None);
        self.show(
            None,
            Target {
                path: file.path.clone(),
                line: None,
                old: false,
                source: None,
                previous: None,
                following: None,
            },
        );
        self.show_review_page();
    }

    fn show(&self, title: Option<&str>, target: Target) {
        self.updating.set(true);
        self.since.set_active(false);
        self.step_title.replace(title.map(str::to_owned));
        self.target.replace(Some(target));
        self.widget.show();
        self.render();
    }

    pub(super) fn show_revision(&self) {
        if self.since.is_visible() {
            self.since.set_active(true);
            self.show_review_page();
        }
    }

    pub(super) fn showing_revision(&self) -> bool {
        self.widget.is_visible() && self.since.is_visible() && self.since.is_active()
    }

    pub(super) fn close(&self) {
        if !self.widget.is_visible() {
            return;
        }
        self.widget.hide();
        self.diff_rows.take();
        if let Some(c) = self.canvas.upgrade() {
            c.active.set(None);
            c.selection.take();
            c.update_location();
            if let Some(g) = c.behavior() {
                g.sync_navigation(&c);
            }
        }
    }

    pub(super) fn sync_viewed(&self) {
        let Some(c) = self.canvas.upgrade() else {
            return;
        };
        let prior = self.updating.replace(true);
        let index = c.active.get();
        let (done, total) = index.map(|i| c.file_progress(i)).unwrap_or_default();

        let file_viewed = total > 0 && done == total;
        let summary = if file_viewed {
            format!("{done}/{total} changes approved · File viewed")
        } else {
            format!("{done}/{total} changes approved")
        };
        self.progress.set_text(&summary);
        self.progress.set_visible(index.is_some());
        self.progress
            .set_tooltip_text(Some("Approval progress for this file across all flows"));
        self.updating.set(prior);
    }

    pub(super) fn in_file_review(&self) -> bool {
        self.widget.is_visible() && self.step_title.borrow().is_none()
    }

    pub(super) fn anchor_rows(patch: &PatchText, line: usize, old: bool) -> Option<Range<usize>> {
        let (row, kind) = patch.source_row(line, old)?;
        if kind == "context" {
            return None;
        }
        Some(changed_block(patch, row))
    }

    pub(super) fn highlight_hit(&self, hit: Hit) {
        self.open_file(hit.file);
        let buffer = self.text.buffer().unwrap();
        let start = buffer.iter_at_offset(hit.start);
        buffer.apply_tag_by_name("search-current", &start, &buffer.iter_at_offset(hit.end));
        self.scroll_to(&start);
    }

    fn render(&self) {
        let Some(c) = self.canvas.upgrade() else {
            return;
        };
        let selected = self.target.borrow();
        let Some(target) = selected.as_ref() else {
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
        let patch = index.map(|i| &c.patches[i]);
        let anchor = patch.and_then(|p| p.source_row(target.line?, target.old));
        let full_file = target.line.is_none();
        if self.render_revision(&c) {
            self.finish_render(&c);
            return;
        }
        let name = target.path.rsplit('/').next().unwrap_or(&target.path);
        let title = self
            .step_title
            .borrow()
            .clone()
            .unwrap_or_else(|| name.to_owned());
        self.title.set_markup(&format!(
            "<b>{}</b>",
            glib::markup_escape_text(&display_text(&title))
        ));
        self.title.set_tooltip_text(Some(&display_text(&title)));
        let side = if target.old { "Base" } else { "Head" };
        let status = match (anchor, target.line) {
            (Some((_, "add")), _) => "Added",
            (Some((_, "del")), _) => "Removed",
            (_, Some(_)) => "Source context",
            _ => "File diff",
        };
        let location = match target.line {
            None => format!("Full file diff   ·   {}", target.path),
            Some(line) => format!("{status}   ·   {side} L{line}   ·   {}", target.path),
        };
        let source = target.source.as_deref().or_else(|| {
            let p = patch?;
            let (row, _) = anchor?;
            p.content
                .lines()
                .nth(row)
                .map(|line| source_code(p, row, line))
        });
        let pinned = source
            .map(str::trim)
            .filter(|s| !s.is_empty() && status == "Source context");
        if let (Some(source), Some(line)) = (pinned, target.line) {
            let short: String = source.chars().take(72).collect();
            let ellipsis = if short.len() < source.len() {
                "…"
            } else {
                ""
            };
            self.location.set_text(&display_text(&format!(
                "{status}   ·   {side} L{line}   {short}{ellipsis}   ·   {}",
                target.path
            )));
            self.location
                .set_tooltip_text(Some(&display_text(&format!("{location}\n{source}"))));
        } else {
            self.location.set_text(&display_text(&location));
            self.location
                .set_tooltip_text(Some(&display_text(&location)));
        }
        let buffer = self.text.buffer().unwrap();
        self.diff_rows.take();
        let focus = anchor.map(|(row, _)| row);
        match (patch, focus) {
            (Some(p), _) if full_file => {
                self.diff_rows.replace(Some(DiffRows::Contiguous(0)));
                set_patch(&buffer, p, &p.content, 0);
                if let Some(row) = focus {
                    self.mark_patch_line(p, row, row as i32);
                }
            }
            (Some(p), Some(row)) if anchor.is_some_and(|(_, kind)| kind != "context") => {
                let rows = changed_block(p, row);
                let (excerpt, first_char) = slice_rows(&p.content, rows.clone());
                self.diff_rows
                    .replace(Some(DiffRows::Contiguous(rows.start as i32)));
                set_patch(&buffer, p, excerpt, first_char);
                self.mark_patch_line(p, row, (row - rows.start) as i32);
            }
            (Some(p), Some(row)) => {
                let source = source_context(p, row, target.old, target.previous, target.following);
                buffer.set_text(&source.text);
                let prefix = format!("→ {:>5}   ", target.line.unwrap_or_default());
                let column = source
                    .text
                    .lines()
                    .nth(source.focus)
                    .and_then(|line| line.strip_prefix(&prefix))
                    .map_or(0, |code| prefix.chars().count() + indent_width(code));
                self.mark_line(source.focus as i32, column);
                self.diff_rows
                    .replace(Some(DiffRows::Source(source.diff_rows)));
            }
            _ => match (&target.source, target.line) {
                (Some(source), Some(line)) => {
                    buffer.set_text(&display_text(&format!("→ {line:>5}   {source}")));
                    self.mark_line(
                        0,
                        format!("→ {line:>5}   ").chars().count() + indent_width(source),
                    );
                }
                (_, Some(line)) => buffer.set_text(&format!("Line {line} is outside the PR diff.")),
                _ => buffer.set_text("No file diff for this source."),
            },
        }
        self.finish_render(&c);
    }

    pub(super) fn update_file_role(&self, c: &Canvas) {
        let flow = c.flow.borrow();
        let why = c
            .active_file()
            .and_then(|file| flow.as_ref()?.file_roles.get(&file.path));
        self.why.set_text(why.map_or("", String::as_str));
        self.why.set_visible(why.is_some() && self.in_file_review());
    }

    fn finish_render(&self, c: &Canvas) {
        self.update_file_role(c);
        self.sync_viewed();
        self.updating.set(false);
        if let Some(g) = c.behavior() {
            g.sync_navigation(c);
        }
    }

    fn render_revision(&self, c: &Canvas) -> bool {
        let flow = c.flow.borrow();
        let group = c.graph_group.get();
        let changes = c.review.box_changes.borrow();
        let box_revision = self.box_index.get().and_then(|index| {
            let flow = flow.as_ref()?;
            let b = flow.box_reviews.get(group)?.get(index)?;
            let reason = changes.reasons.get(&b.key)?;
            let node = flow.graphs.get(group)?.as_ref()?.nodes.get(index)?;
            Some((node, b, reason))
        });
        self.since.set_visible(box_revision.is_some());
        let Some((node, b, reason)) = box_revision.filter(|_| self.showing_revision()) else {
            return false;
        };
        use super::progress::BoxChange;
        let previous = changes.previous.get(&b.key);
        let baseline = previous
            .map(|p| p.head.as_str())
            .or(changes.since_head.as_deref());
        let info = match reason {
            BoxChange::Changed => "Changed since your review",
            BoxChange::New => "New box since your review",
            BoxChange::Unmatched => "Couldn’t match this box to the previous review",
        };
        self.title.set_text(&display_text(&node.title));
        self.title
            .set_tooltip_text(Some(&display_text(&node.title)));
        let location = match baseline {
            Some(head) => format!(
                "{info} · {} · {}",
                head.chars().take(10).collect::<String>(),
                node.file
            ),
            None => format!("{info} · {}", node.file),
        };
        self.location.set_text(&display_text(&location));
        self.diff_rows.take();
        let buffer = self.text.buffer().unwrap();
        match (previous, b.source.as_deref()) {
            (Some(old), Some(current)) if old.source != current => {
                let raw = revision::source_changes(&old.source, current);
                let patch = super::model::patch_text(&raw);
                set_patch(&buffer, &patch, &patch.content, 0);
            }
            (Some(_), Some(_)) => {
                buffer.set_text("The source text matches your previous review. Check the connections and the PR diff for this box.");
            }
            (_, Some(source)) => {
                buffer.set_text(&display_text(source));
            }
            _ => {
                buffer.set_text("A source comparison is unavailable for this box. Select a step to inspect the current code.");
            }
        }
        let detail = if previous.is_some() {
            "Line numbers are relative to the saved source excerpts."
        } else {
            "Showing the current source when available."
        };
        self.location
            .set_tooltip_text(Some(&display_text(&format!("{location}\n{detail}"))));
        self.scroll_to(&buffer.start_iter());
        true
    }

    fn mark_patch_line(&self, patch: &PatchText, source_row: usize, row: i32) {
        let column = patch.content.lines().nth(source_row).map_or(0, |rendered| {
            if patch
                .source_line(source_row, true)
                .or_else(|| patch.source_line(source_row, false))
                .is_none()
            {
                return 0;
            }
            let code = source_code(patch, source_row, rendered);
            rendered[..rendered.len() - code.len()].chars().count() + indent_width(code)
        });
        self.mark_line(row, column);
    }

    fn mark_line(&self, row: i32, column: usize) {
        self.emphasize_line(row);
        let mut start = self.text.buffer().unwrap().iter_at_line(row);
        start.forward_chars(column as i32);
        self.scroll_to(&start);
    }

    fn emphasize_line(&self, row: i32) {
        let buffer = self.text.buffer().unwrap();
        let start = buffer.iter_at_line(row);
        let mut end = start;
        end.forward_to_line_end();
        buffer.apply_tag_by_name("behavior-line", &start, &end);
    }

    fn scroll_to(&self, position: &gtk::TextIter) {
        // A mark scrolls after GTK validates the newly replaced text layout.
        let buffer = self.text.buffer().unwrap();
        buffer.place_cursor(position);
        if let Some(mark) = buffer.get_insert() {
            self.text.scroll_to_mark(&mark, 0., true, 0.15, 0.35);
        }
    }
}

fn indent_width(code: &str) -> usize {
    if code.trim().is_empty() {
        0
    } else {
        code.chars().take_while(|ch| ch.is_whitespace()).count()
    }
}

#[test]
fn focuses_on_the_first_code_character() {
    assert_eq!(indent_width("  \t échec()"), 4);
    assert_eq!(indent_width("    "), 0);
}

/// A box covers the consecutive additions and removals at a changed anchor.
/// Keep a replacement together, even when only its head line was referenced.
/// Long runs remain readable and their remaining rows stay in the file review.
fn changed_block(patch: &PatchText, row: usize) -> Range<usize> {
    if patch.source_line(row, true).is_none() && patch.source_line(row, false).is_none() {
        return patch.excerpt_rows(row);
    }
    let hunk = patch.section_rows(row);
    let changed = |r| patch.review_rows().binary_search(&r).is_ok();
    let mut first = row;
    while first > hunk.start && row - first < 10 && changed(first - 1) {
        first -= 1;
    }
    let mut end = row + 1;
    while end < hunk.end && end - first < 22 && changed(end) {
        end += 1;
    }
    if first > hunk.start && !changed(first - 1) {
        first -= 1;
    }
    if end < hunk.end && !changed(end) {
        end += 1;
    }
    first..end
}

struct SourceContext {
    text: String,
    focus: usize,
    diff_rows: Vec<i32>,
}

/// Show the source on the selected side of an unchanged anchor. A step that
/// ends in a return can describe the work leading to it. Stop at the previous
/// authored statement and never concatenate distant Git hunks.
fn source_context(
    patch: &PatchText,
    row: usize,
    old: bool,
    previous: Option<usize>,
    following: Option<usize>,
) -> SourceContext {
    let hunk = patch.section_rows(row);
    let anchor = patch.source_line(row, old).expect("source anchor");
    let anchor_code = patch
        .content
        .lines()
        .nth(row)
        .map_or("", |s| source_code(patch, row, s))
        .trim_start();
    let concludes = anchor_code.starts_with("return")
        || anchor_code.starts_with("throw")
        || anchor_code.starts_with(['}', ')', ']']);
    let (before, after) = if concludes { (18, 0) } else { (2, 7) };
    let first_line = anchor
        .saturating_sub(before)
        .max(previous.map_or(0, |n| n.saturating_add(1)));
    let last_line = anchor
        .saturating_add(after)
        .min(following.unwrap_or(usize::MAX).saturating_sub(1));
    let mut displayed = Vec::new();
    let mut diff_rows = Vec::new();
    let mut focus = 0;
    for (i, line) in patch
        .content
        .lines()
        .enumerate()
        .skip(hunk.start)
        .take(hunk.len())
    {
        let Some(n) = patch.source_line(i, old) else {
            continue;
        };
        if n < first_line {
            continue;
        }
        if n > last_line {
            break;
        }
        let code = source_code(patch, i, line);
        let marker = if i == row {
            focus = displayed.len();
            "→"
        } else {
            " "
        };
        displayed.push(format!("{marker} {n:>5}   {code}"));
        diff_rows.push(i as i32);
    }
    SourceContext {
        text: displayed.join("\n"),
        focus,
        diff_rows,
    }
}

fn source_code<'a>(patch: &PatchText, row: usize, rendered: &'a str) -> &'a str {
    // PatchText formats each coordinate in at least five columns. Skip both
    // columns, their separators, and the diff marker; preserve source indent.
    let width = |side| {
        patch
            .source_line(row, side)
            .map_or(5, |n| (1 + n.ilog10() as usize).max(5))
    };
    &rendered[width(true) + width(false) + 4..]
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

    #[test]
    fn unchanged_return_shows_the_toast_call_from_its_step_without_approving_it() {
        // The old ten-line excerpt started on the closing braces of the
        // description and obscured the action named in the Flowgen box.
        let patch = patch_text("@@ -34,10 +36,15 @@\n const vat = isDuplicate()\n toastManager.add({\n     title: t(\n         'failure',\n         'Failed to connect',\n     ),\n+    ...(vat && {\n+        description: t(\n+            'VAT number already registered',\n+        ),\n+    }),\n     data: { state: 'destructive' },\n })\n return 'error'\n@@ -300 +308 @@\n-old\n+unrelated");
        let return_line = 49;
        let row = patch.source_row(return_line, false).unwrap().0;
        assert!(BehaviorInspector::anchor_rows(&patch, return_line, false).is_none());
        let SourceContext {
            text: source,
            focus,
            ..
        } = source_context(&patch, row, false, Some(36), None);
        assert!(source
            .lines()
            .next()
            .unwrap()
            .contains("toastManager.add({"));
        assert!(
            source.contains("VAT number already registered")
                && source.contains("state: 'destructive'")
        );
        assert!(source
            .lines()
            .nth(focus)
            .unwrap()
            .starts_with("→    49   return 'error'"));
        assert!(!source.contains("isDuplicate") && !source.contains("unrelated"));
    }

    #[test]
    fn source_context_preserves_numbered_sides_and_utf8_above_five_digits() {
        let p = patch_text("@@ -100000,3 +100000,3 @@\n start\n-  échec()\n+  réussi()\n return\n");
        let row = p.source_row(100002, true).unwrap().0;
        let before = source_context(&p, row, true, None, None).text;
        let source = source_context(&p, row, false, None, None);
        let after = source.text;
        let mapping = DiffRows::Source(source.diff_rows);
        assert_eq!(mapping.one_based(1), Some(3));
        assert!(before.contains("100001     échec()") && !before.contains("réussi"));
        assert!(after.contains("100001     réussi()") && !after.contains("échec"));
        let mut expected = p.review_rows().to_vec();
        let block = BehaviorInspector::anchor_rows(&p, 100001, false).unwrap();
        expected.retain(|r| block.contains(r));
        assert_eq!(expected.len(), 2);
    }

    #[test]
    fn change_review_stays_in_its_metadata_or_text_section() {
        let p = patch_text("similarity index 75%\nrename from old\nrename to new\n@@ -1 +1 @@\n-old\n+new\n@@ -200 +200 @@\n-last\n+next\n");
        let (metadata, _) = slice_rows(&p.content, changed_block(&p, 0));
        assert!(metadata.contains("rename from old") && metadata.contains("rename to new"));
        assert!(!metadata.contains("+new"));
        let txt = BehaviorInspector::anchor_rows(&p, 1, false).unwrap();
        let (excerpt, _) = slice_rows(&p.content, txt);
        assert!(excerpt.contains("-old") && excerpt.contains("+new"));
        assert!(!excerpt.contains("rename") && !excerpt.contains("+next"));
    }

    #[test]
    fn anchor_approval_covers_only_changes_in_its_displayed_excerpt() {
        let additions: String = (1..=25).map(|n| format!("+value {n}\n")).collect();
        let p = patch_text(&format!(
            "@@ -0,0 +1,25 @@\n{additions}@@ -80 +105 @@\n-before\n+after"
        ));
        let rows = BehaviorInspector::anchor_rows(&p, 9, false).unwrap();
        let reviewed: Vec<_> = p
            .review_rows()
            .iter()
            .copied()
            .filter(|row| rows.contains(row))
            .collect();
        let (visible, _) = slice_rows(&p.content, rows);
        assert_eq!(visible.lines().count(), reviewed.len());
        assert!(visible.contains("+value 9"));
        assert!(!visible.contains("+value 25"));
        assert!(!visible.contains("-before"));
        assert!(reviewed.len() < p.review_rows().len());
        assert!(BehaviorInspector::anchor_rows(&p, 50, false).is_none());
    }

    #[test]
    fn consecutive_excerpts_can_cover_a_large_hunk_from_either_end() {
        let additions: String = (1..=25).map(|n| format!("+line {n}\n")).collect();
        let p = patch_text(&format!("@@ -0,0 +1,25 @@\n{additions}"));
        let mut pending: std::collections::BTreeSet<_> = p.review_rows().iter().copied().collect();
        let mut row = *pending.last().unwrap();
        while !pending.is_empty() {
            let visible = p.excerpt_rows(row);
            assert!(visible.len() <= 10);
            assert!(visible.contains(&row) && pending.contains(&row));
            pending.retain(|r| !visible.contains(r));
            if let Some(next) = pending
                .range(visible.end..)
                .next()
                .or_else(|| pending.first())
            {
                row = *next;
            }
        }
    }
}
