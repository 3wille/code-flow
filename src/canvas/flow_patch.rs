//! Build the ordered changes list and its navigation index without GTK.
use super::{model, review_flow::ReviewFlow, FilePatch};
use crate::widgets;
use std::collections::HashMap;

pub(super) struct FileSection {
    pub file: usize,
    pub duplicate_name: bool,
}

pub(super) struct FlowPatch {
    pub content: String,
    pub spans: Vec<(&'static str, i32, i32)>,
    pub syntax: Vec<super::diff_syntax::Span>,
    pub files: Vec<FileSection>,
    pub file_lines: HashMap<usize, i32>,
    pub patch_lines: HashMap<(usize, usize), i32>,
    pub raw_lines: HashMap<(usize, usize), i32>,
    pub source_lines: HashMap<(usize, bool, usize), i32>,
}

impl FlowPatch {
    pub fn build(input: &[FilePatch], flow: &ReviewFlow, group: usize) -> Self {
        let changes = &flow.changes.groups[group];
        let mut file_lines = HashMap::new();
        let mut patch_lines = HashMap::new();
        let mut raw_lines = HashMap::new();
        let mut source_lines = HashMap::new();
        let mut sections = Vec::new();
        let mut content = String::new();
        let mut spans = Vec::new();
        let mut syntax = Vec::new();
        let mut line = 0;
        let mut names = HashMap::new();
        for entry in &changes.files {
            let name = input[entry.file].path.rsplit('/').next().unwrap();
            *names.entry(name).or_insert(0) += 1;
        }
        let mut files: Vec<_> = changes.files.iter().collect();
        let mut anchors = HashMap::<&str, Vec<(usize, usize, bool)>>::new();
        if let Some(graph) = &flow.graphs[group] {
            let mut nodes: Vec<_> = graph.nodes.iter().collect();
            nodes.sort_by_key(|node| (node.depth, node.sequence));
            for (order, (file, anchor)) in nodes
                .into_iter()
                .flat_map(|node| {
                    node.anchors
                        .iter()
                        .map(|anchor| (node.file.as_str(), anchor))
                })
                .enumerate()
            {
                anchors
                    .entry(file)
                    .or_default()
                    .push((order, anchor.line, anchor.side == "base"));
            }
        }
        let rank = |entry: &super::flow_changes::FileChanges, range: &std::ops::Range<usize>| {
            let file = &input[entry.file];
            hunk_rank(
                &file.patch[range.clone()],
                anchors.get(file.path.as_str()).map_or(&[], Vec::as_slice),
            )
        };
        files.sort_by_key(|entry| {
            entry
                .ranges
                .iter()
                .map(|range| rank(entry, range))
                .min()
                .unwrap_or(usize::MAX)
        });
        for entry in files {
            let file = &input[entry.file];
            let path = &file.path;
            let name = path.rsplit('/').next().unwrap_or(path);
            sections.push(FileSection {
                file: entry.file,
                duplicate_name: names[name] > 1,
            });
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
            let base_syntax = super::diff_syntax::Language::from_path(&file.old_path);
            let head_syntax = super::diff_syntax::Language::from_path(path);
            let mut ranges: Vec<_> = entry.ranges.iter().collect();
            ranges.sort_by_key(|range| rank(entry, range));
            for range in ranges {
                patch_lines.insert((entry.file, range.start), line);
                let mut coordinates = HunkCoordinates::default();
                let mut hunk = super::diff_syntax::Hunk::default();
                for (offset, raw) in raw_patch_rows(&file.patch[range.clone()], range.start) {
                    let row = widgets::display_text(raw);
                    let row = row.as_ref();
                    for (base, n) in coordinates.advance(row) {
                        source_lines.insert((entry.file, base, n), line);
                    }
                    if row.starts_with("diff --git ") {
                        in_hunk = false;
                    }
                    if row.starts_with("@@ ") && in_hunk {
                        std::mem::take(&mut hunk).paint(base_syntax, head_syntax, &mut syntax);
                    }
                    in_hunk |= row.starts_with("@@ ");
                    if !in_hunk
                        && ["diff --git ", "index ", "--- ", "+++ "]
                            .iter()
                            .any(|p| row.starts_with(p))
                    {
                        continue;
                    }
                    raw_lines.insert((entry.file, offset), line);
                    if in_hunk && (base_syntax.is_some() || head_syntax.is_some()) {
                        hunk.push(line, row);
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
                hunk.paint(base_syntax, head_syntax, &mut syntax);
            }
            content.push('\n');
            line += 1;
        }
        Self {
            content,
            spans,
            syntax,
            files: sections,
            file_lines,
            patch_lines,
            raw_lines,
            source_lines,
        }
    }
}

fn raw_patch_rows(raw: &str, start: usize) -> impl Iterator<Item = (usize, &str)> {
    raw.split_inclusive('\n').scan(start, |offset, raw| {
        let start = *offset;
        *offset += raw.len();
        let row = raw
            .strip_suffix('\n')
            .map_or(raw, |row| row.strip_suffix('\r').unwrap_or(row));
        Some((start, row))
    })
}

#[test]
fn patch_row_offsets_use_original_bytes() {
    let rows = raw_patch_rows("+café\r\n-\0\n+last", 10).collect::<Vec<_>>();
    assert_eq!(rows, [(10, "+café"), (18, "-\0"), (21, "+last")]);
}

#[derive(Default)]
struct HunkCoordinates(Option<(usize, usize)>);

impl HunkCoordinates {
    fn advance(&mut self, row: &str) -> impl Iterator<Item = (bool, usize)> {
        let mut lines = [None, None];
        if let Some((old, new)) = model::hunk_lines(row) {
            self.0 = Some((old.start, new.start));
        } else if row.starts_with("diff --git ") {
            self.0 = None;
        } else if let Some((old, new)) = &mut self.0 {
            if row.starts_with([' ', '-']) {
                lines[0] = Some((true, *old));
                *old += 1;
            }
            if row.starts_with([' ', '+']) {
                lines[1] = Some((false, *new));
                *new += 1;
            }
        }
        lines.into_iter().flatten()
    }
}

#[test]
fn maps_both_diff_sides_to_their_own_rows() {
    let mut coordinates = HunkCoordinates::default();
    assert_eq!(coordinates.advance("@@ -12,2 +12,2 @@").count(), 0);
    assert_eq!(
        coordinates.advance("-old").collect::<Vec<_>>(),
        [(true, 12)]
    );
    assert_eq!(
        coordinates.advance("+new").collect::<Vec<_>>(),
        [(false, 12)]
    );
    assert_eq!(
        coordinates.advance(" context").collect::<Vec<_>>(),
        [(true, 13), (false, 13)]
    );
}

fn hunk_rank(patch: &str, anchors: &[(usize, usize, bool)]) -> usize {
    let Some((old, new)) = patch.lines().find_map(model::hunk_lines) else {
        return usize::MAX;
    };
    anchors
        .iter()
        .find(|&&(_, line, base)| {
            if base {
                old.contains(&line)
            } else {
                new.contains(&line)
            }
        })
        .map_or(usize::MAX, |&(order, _, _)| order)
}

#[test]
fn ranks_hunks_by_step_and_source_side() {
    let anchors = [(0, 272, false), (1, 15, true)];
    assert_eq!(hunk_rank("@@ -268,16 +269,33 @@ fn", &anchors), 0);
    assert_eq!(hunk_rank("@@ -14,6 +14,7 @@ imports", &anchors), 1);
    assert_eq!(hunk_rank("@@ -272 +304 @@ other", &anchors), usize::MAX);
}
