//! Build the ordered changes list and its navigation index without GTK.
use super::{model, review_flow::ReviewFlow, FilePatch};
use crate::widgets;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;
use std::ops::{Range, RangeInclusive};

pub(super) struct FileSection {
    pub file: usize,
    pub duplicate_name: bool,
}

pub(super) struct ContextBlock {
    pub path: String,
    pub base: bool,
    pub first: usize,
    pub rows: Range<i32>,
}

impl ContextBlock {
    pub fn row(&self, path: &str, base: bool, line: usize) -> Option<i32> {
        if self.path != path || self.base != base {
            return None;
        }
        let offset = line.checked_sub(self.first)?;
        (offset < self.rows.len()).then(|| self.rows.start + offset as i32)
    }
}

enum Part<'a> {
    Hunk(usize, &'a Range<usize>),
    Context {
        path: &'a str,
        base: bool,
        range: RangeInclusive<usize>,
        lines: &'a BTreeMap<usize, String>,
    },
}

struct Section<'a> {
    path: &'a str,
    file: Option<usize>,
    parts: Vec<(usize, Part<'a>)>,
}

/// Keep source-only steps in the same traversal order as steps inside hunks.
fn ordered_sections<'a>(
    input: &'a [FilePatch],
    flow: &'a ReviewFlow,
    group: usize,
) -> Vec<Section<'a>> {
    let changes = &flow.changes.groups[group];
    let mut sections = Vec::new();
    let mut paths = HashMap::new();
    for entry in &changes.files {
        let path = input[entry.file].path.as_str();
        paths.insert(path, sections.len());
        sections.push(Section {
            path,
            file: Some(entry.file),
            parts: Vec::new(),
        });
    }
    for (i, entry) in changes.files.iter().enumerate() {
        paths
            .entry(input[entry.file].old_path.as_str())
            .or_insert(i);
    }
    let mut anchors = HashMap::<usize, Vec<(usize, usize, bool)>>::new();
    if let Some(graph) = &flow.graphs[group] {
        let mut nodes: Vec<_> = graph.nodes.iter().collect();
        nodes.sort_by_key(|node| (node.depth, node.sequence));
        let mut order = 0;
        for node in nodes {
            let section = *paths.entry(node.file.as_str()).or_insert_with(|| {
                let i = sections.len();
                sections.push(Section {
                    path: &node.file,
                    file: None,
                    parts: Vec::new(),
                });
                i
            });
            let anchors = anchors.entry(section).or_default();
            for anchor in &node.anchors {
                anchors.push((order, anchor.line, anchor.side == "base"));
                order += 1;
            }
        }
    }
    for (section, entry) in changes.files.iter().enumerate() {
        let anchors = anchors.get(&section).map_or(&[][..], Vec::as_slice);
        for range in &entry.ranges {
            let rank = hunk_rank(&input[entry.file].patch[range.clone()], anchors);
            sections[section]
                .parts
                .push((rank, Part::Hunk(entry.file, range)));
        }
    }
    for ((path, base), lines) in &flow.context[group] {
        let section = paths[path.as_str()];
        let mut numbers = lines.keys().copied().peekable();
        while let Some(first) = numbers.next() {
            let mut last = first;
            while let Some(next) = numbers.next_if(|next| last.checked_add(1) == Some(*next)) {
                last = next;
            }
            let range = first..=last;
            if let Some(&(order, _, _)) = anchors[&section]
                .iter()
                .find(|&&(_, n, side)| side == *base && range.contains(&n))
            {
                sections[section].parts.push((
                    order,
                    Part::Context {
                        path,
                        base: *base,
                        range,
                        lines,
                    },
                ));
            }
        }
    }
    for section in &mut sections {
        section.parts.sort_by_key(|(rank, _)| *rank);
    }
    sections.sort_by_key(|section| section.parts.first().map_or(usize::MAX, |(rank, _)| *rank));
    sections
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
    pub context: Vec<ContextBlock>,
}

impl FlowPatch {
    pub fn build(input: &[FilePatch], flow: &ReviewFlow, group: usize) -> Self {
        let changes = &flow.changes.groups[group];
        let mut file_lines = HashMap::new();
        let mut patch_lines = HashMap::new();
        let mut raw_lines = HashMap::new();
        let mut source_lines = HashMap::new();
        let mut context = Vec::new();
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
        for section in ordered_sections(input, flow, group) {
            let path = section.path;
            let file_id = section.file;
            if let Some(file) = file_id {
                let name = path.rsplit('/').next().unwrap_or(path);
                sections.push(FileSection {
                    file,
                    duplicate_name: names[name] > 1,
                });
                file_lines.insert(file, line);
            }
            content.push_str(&widgets::display_text(path));
            content.push('\n');
            spans.push(("file-heading", line, line + 1));
            line += 1;
            if file_id.is_some_and(|file| flow.positions[file].0 == group) {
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
            for (_, part) in section.parts {
                let (id, range) = match part {
                    Part::Hunk(id, range) => (id, range),
                    Part::Context {
                        path,
                        base,
                        range,
                        lines,
                    } => {
                        let first = *range.start();
                        let side = if base { "base" } else { "head" };
                        writeln!(
                            content,
                            "Source context · {side} · lines {first}–{}",
                            range.end()
                        )
                        .unwrap();
                        spans.push(("context", line, line + 1));
                        line += 1;
                        let start = line;
                        let language = super::diff_syntax::Language::from_path(path);
                        let mut hunk = super::diff_syntax::Hunk::default();
                        for (_, code) in lines.range(range) {
                            let offset = content.len();
                            writeln!(content, " {}", widgets::display_text(code)).unwrap();
                            if language.is_some() {
                                hunk.push(line, &content[offset..content.len() - 1]);
                            }
                            line += 1;
                        }
                        hunk.paint(None, language, &mut syntax);
                        context.push(ContextBlock {
                            path: path.into(),
                            base,
                            first,
                            rows: start..line,
                        });
                        continue;
                    }
                };
                let file = &input[id];
                let base_syntax = super::diff_syntax::Language::from_path(&file.old_path);
                let head_syntax = super::diff_syntax::Language::from_path(path);
                patch_lines.insert((id, range.start), line);
                let mut coordinates = HunkCoordinates::default();
                let mut hunk = super::diff_syntax::Hunk::default();
                for (offset, raw) in raw_patch_rows(&file.patch[range.clone()], range.start) {
                    let row = widgets::display_text(raw);
                    let row = row.as_ref();
                    for (base, n) in coordinates.advance(row) {
                        source_lines.insert((id, base, n), line);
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
                    raw_lines.insert((id, offset), line);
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
            context,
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

#[test]
fn renamed_file_keeps_base_and_head_steps_with_their_own_source() {
    let file = FilePatch {
        old_path: "before".into(),
        path: "after".into(),
        status: "R".into(),
        patch: "@@ -20 +20 @@\n-old value\n+new value\n".into(),
        file_commit: None,
    };
    let node = |path, sequence, side, quote| {
        serde_json::json!({
            "id":path,"title":path,"file":path,"sequence":sequence,"depth":0,"layer":"App",
            "anchors":[{"line":5,"kind":"return","show":"Return value","side":side,"source":quote}]
        })
    };
    let bundle = serde_json::json!({"format":"flowgen-pr-review-v1","merge":"base","head":"tip",
        "flows":[{"title":"Choose value","steps":[{"purpose":"Review rename","files":["after"]}],
        "graph":{"edges":[],"nodes":[node("before",0,"base","base quote"),node("after",1,"head","head quote")]}}]});
    let patches = [model::patch_text(&file.patch)];
    let files = [file];
    let flow = ReviewFlow::load(
        &serde_json::to_vec(&bundle).unwrap(),
        "base",
        "tip",
        &HashMap::from([("after".into(), 0)]),
        &files,
        &patches,
    )
    .unwrap();
    let patch = FlowPatch::build(&files, &flow, 0);
    let rows: Vec<_> = patch.content.lines().collect();
    let step = |path, base| {
        patch
            .context
            .iter()
            .find_map(|b| b.row(path, base, 5))
            .unwrap() as usize
    };
    let base = step("before", true);
    let head = step("after", false);
    let change = patch.source_lines[&(0, false, 20)] as usize;
    assert_eq!(rows[0], "after");
    assert_eq!(
        (rows[base], rows[head], rows[change]),
        (" base quote", " head quote", "+new value")
    );
    assert!(0 < base && base < head && head < change);
    assert!(!rows.contains(&"before"));
}
