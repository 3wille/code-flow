//! Keep the pinned Git changes available independently of diagram generation.
use super::{model::hunk_lines, review_flow::ReviewFlow, FilePatch, PatchText};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;

mod locales;

#[derive(Default)]
pub(crate) struct Hunk {
    pub bytes: Range<usize>,
    header: Range<usize>,
    pub old: Range<usize>,
    pub new: Range<usize>,
    pub additions: usize,
    pub deletions: usize,
}

/// Ranges point into the unmodified Git output, including each @@ header.
pub(crate) fn patch_hunks(raw: &str) -> Vec<Hunk> {
    patch_parts(raw)
        .into_iter()
        .filter(|h| !h.bytes.is_empty())
        .collect()
}

fn patch_parts(raw: &str) -> Vec<Hunk> {
    let mut parts = Vec::new();
    let mut header = 0..0;
    let mut in_hunk = false;
    let mut offset = 0;
    for line in raw.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            if !in_hunk && !header.is_empty() {
                parts.push(Hunk {
                    header,
                    ..Default::default()
                });
            }
            header = offset..offset;
            in_hunk = false;
        }
        if line.starts_with("@@ ") {
            if let Some((old, new)) = hunk_lines(line) {
                parts.push(Hunk {
                    header: header.clone(),
                    bytes: offset..offset,
                    old,
                    new,
                    ..Default::default()
                });
                in_hunk = true;
            }
        }
        offset += line.len();
        if in_hunk {
            let hunk = parts.last_mut().unwrap();
            hunk.bytes.end = offset;
            hunk.additions += usize::from(line.starts_with('+'));
            hunk.deletions += usize::from(line.starts_with('-'));
        } else {
            header.end = offset;
        }
    }
    if !in_hunk {
        parts.push(Hunk {
            header,
            ..Default::default()
        });
    }
    parts
}

#[derive(Default)]
pub(super) struct GroupChanges {
    pub files: Vec<FileChanges>,
    pub additions: usize,
    pub deletions: usize,
    pub hunks: usize,
}

pub(super) struct FileChanges {
    pub file: usize,
    pub ranges: Vec<Range<usize>>,
    pub direct_lines: usize,
    pub evidence: Vec<EvidenceHunk>,
}

/// Pin each on-map evidence item to the exact original bytes, including
/// mixed replacement hunks whose old and new sides share a line number.
pub(super) struct EvidenceHunk {
    pub start: usize,
    pub caption: String,
    pub rows: Vec<Range<usize>>,
    source_rows: Vec<(bool, usize)>,
    pub additions: usize,
    pub deletions: usize,
}

impl FileChanges {
    pub fn evidence_review_rows(&self, patch: &PatchText) -> Vec<usize> {
        let all = patch.review_rows();
        let mut rows = BTreeSet::new();
        for item in &self.evidence {
            for &(base, line) in &item.source_rows {
                if let Some((row, _)) = patch.source_row(line, base) {
                    if all.binary_search(&row).is_ok() {
                        rows.insert(row);
                    }
                }
            }
        }
        // A metadata-only patch has one review item and no source coordinates.
        if !self.evidence.is_empty() && patch.edited_lines(false).next().is_none()
            && patch.edited_lines(true).next().is_none()
        {
            rows.extend(all);
        }
        rows.into_iter().collect()
    }

    #[cfg(test)]
    pub fn text(&self, file: &FilePatch) -> String {
        self.ranges
            .iter()
            .map(|range| &file.patch[range.clone()])
            .collect()
    }
}

impl GroupChanges {
    fn add(&mut self, file: usize, hunk: &Hunk) -> bool {
        if self.files.last().is_none_or(|last| last.file != file) {
            self.files.push(FileChanges {
                file,
                ranges: Vec::new(),
                direct_lines: 0,
                evidence: Vec::new(),
            });
        }
        let ranges = &mut self.files.last_mut().unwrap().ranges;
        let new_header = ranges
            .last()
            .is_none_or(|last| last.start < hunk.header.start);
        if new_header {
            ranges.push(hunk.header.clone());
        }
        if !hunk.bytes.is_empty() {
            self.additions += hunk.additions;
            self.deletions += hunk.deletions;
            self.hunks += 1;
            ranges.push(hunk.bytes.clone());
        }
        new_header
    }
}

impl FileChanges {
    fn map_evidence(
        &mut self,
        hunk: &Hunk,
        new_header: bool,
        raw: &str,
        anchors: &HashSet<(usize, bool, usize)>,
    ) {
        // A shared header can precede several hunks assigned to this group.
        if new_header && !hunk.header.is_empty() {
            let mut offset = hunk.header.start;
            let rows = raw[hunk.header.clone()]
                .split_inclusive('\n')
                .filter_map(|line| {
                    let range = offset..offset + line.len();
                    offset = range.end;
                    (!["diff --git ", "index ", "--- ", "+++ "]
                        .iter()
                        .any(|p| line.starts_with(p)))
                    .then_some(range)
                })
                .collect::<Vec<_>>();
            if !rows.is_empty() || hunk.bytes.is_empty() {
                self.evidence.push(EvidenceHunk {
                    start: hunk.header.start,
                    caption: "File change".into(),
                    rows,
                    source_rows: Vec::new(),
                    additions: 0,
                    deletions: 0,
                });
            }
        }
        let mut lines = raw[hunk.bytes.clone()].split_inclusive('\n');
        let Some(header) = lines.next() else { return };
        let mut item = EvidenceHunk {
            start: hunk.bytes.start,
            caption: header.trim_end().into(),
            rows: Vec::new(),
            source_rows: Vec::new(),
            additions: 0,
            deletions: 0,
        };
        let (mut old, mut new) = (hunk.old.start, hunk.new.start);
        let mut offset = hunk.bytes.start + header.len();
        for line in lines {
            let range = offset..offset + line.len();
            offset = range.end;
            let base = match line.as_bytes()[0] {
                b'-' => true,
                b'+' => false,
                b' ' => {
                    old += 1;
                    new += 1;
                    continue;
                }
                _ => continue,
            };
            let number = if base { &mut old } else { &mut new };
            if anchors.contains(&(self.file, base, *number)) {
                self.direct_lines += 1;
            } else {
                item.rows.push(range);
                item.source_rows.push((base, *number));
                item.additions += usize::from(!base);
                item.deletions += usize::from(base);
            }
            *number += 1;
        }
        if !item.rows.is_empty() {
            self.evidence.push(item);
        }
    }
}

#[derive(Default)]
pub(super) struct ChangeIndex {
    pub all: GroupChanges,
    pub groups: Vec<GroupChanges>,
}

use locales::Links;

impl ChangeIndex {
    pub fn load(
        flow: &mut ReviewFlow,
        merge: &str,
        head: &str,
        paths: &HashMap<String, usize>,
        files: &[FilePatch],
        patches: &[PatchText],
    ) -> Self {
        let consumers = locales::consumers(merge, head, files, patches);
        let index = Self::group(flow, paths, files, patches, &consumers);
        locales::attach(&mut flow.graphs, files, patches, &consumers);
        index
    }

    fn group(
        flow: &ReviewFlow,
        paths: &HashMap<String, usize>,
        files: &[FilePatch],
        patches: &[PatchText],
        consumers: &Links,
    ) -> Self {
        let hunks: Vec<_> = files.iter().map(|f| patch_parts(&f.patch)).collect();
        let locate = |file: usize, base: bool, line: usize| {
            hunks[file].iter().position(|h| {
                let lines = if base { &h.old } else { &h.new };
                lines.contains(&line)
            })
        };
        let mut evidence: Vec<_> = hunks
            .iter()
            .map(|h| vec![BTreeSet::new(); h.len()])
            .collect();
        let mut references = vec![BTreeSet::new(); files.len()];
        let mut direct = vec![HashSet::new(); flow.graphs.len()];
        for (group, graph) in flow.graphs.iter().enumerate() {
            let mut mark = |path: &str, base: bool, line: Option<usize>| {
                let file = paths.get(path).copied().or_else(|| {
                    if base {
                        files.iter().position(|f| f.old_path == path)
                    } else {
                        None
                    }
                });
                if let Some(file) = file {
                    references[file].insert(group);
                    if let Some(hunk) = line.and_then(|n| locate(file, base, n)) {
                        evidence[file][hunk].insert(group);
                    }
                }
            };
            for (_, path) in &flow.links[group] {
                mark(path, false, None);
            }
            for node in graph.iter().flat_map(|g| &g.nodes) {
                for anchor in &node.anchors {
                    let base = anchor.side == "base";
                    if let Some(file) = paths.get(&node.file).copied().or_else(|| {
                        base.then(|| files.iter().position(|f| f.old_path == node.file))
                            .flatten()
                    }) {
                        let patch = &patches[file];
                        if let Some(rows) = super::behavior_inspector::BehaviorInspector::anchor_rows(patch, anchor.line, base) {
                            for &row in patch.review_rows().iter().filter(|row| rows.contains(*row)) {
                                for side in [true, false] {
                                    if let Some(line) = patch.source_line(row, side) {
                                        direct[group].insert((file, side, line));
                                    }
                                }
                            }
                        }
                    }
                    mark(&node.file, base, Some(anchor.line));
                    for related in &anchor.related {
                        mark(&related.file, related.side == "base", related.line);
                    }
                }
            }
        }
        for (&(file, row), uses) in consumers {
            let hunk = [false, true]
                .into_iter()
                .find_map(|base| locate(file, base, patches[file].source_line(row, base)?));
            let Some(hunk) = hunk else { continue };
            for &(consumer, base, lines) in uses {
                let known = locate(consumer, base, lines.key)
                    .map(|h| &evidence[consumer][h])
                    .filter(|groups| !groups.is_empty());
                let groups = known
                    .cloned()
                    .unwrap_or_else(|| BTreeSet::from([flow.positions[consumer].0]));
                evidence[file][hunk].extend(groups);
            }
        }
        let mut index = Self {
            all: GroupChanges::default(),
            groups: flow
                .titles
                .iter()
                .map(|_| GroupChanges::default())
                .collect(),
        };
        // Walk Git's list so an unanchored edit (or a file with no text) always
        // has a place. Bundle validation supplies exactly one fallback per file.
        for (file, hunks) in hunks.iter().enumerate() {
            let owner = flow.positions[file].0;
            // A whole-file reference only needs a fallback when this flow has
            // no more specific evidence for the same file.
            let whole_file = &mut references[file];
            whole_file.retain(|group| !evidence[file].iter().any(|h| h.contains(group)));
            for (number, hunk) in hunks.iter().enumerate() {
                index.all.add(file, hunk);
                let groups = &mut evidence[file][number];
                if groups.is_empty() {
                    groups.insert(owner);
                }
                groups.extend(whole_file.iter().copied());
                for &group in groups.iter() {
                    let changes = &mut index.groups[group];
                    let new_header = changes.add(file, hunk);
                    changes.files.last_mut().unwrap().map_evidence(
                        hunk,
                        new_header,
                        &files[file].patch,
                        &direct[group],
                    );
                }
            }
        }
        index
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::patch_text;
    use serde_json::json;

    #[test]
    fn graphless_groups_draw_every_assigned_change_including_deletions() {
        let files = vec![FilePatch {
            path: "old.json".into(),
            old_path: "old.json".into(),
            status: "D".into(),
            patch: "@@ -1,2 +0,0 @@\n-old title\n-old hint\n".into(),
            file_commit: None,
        }];
        let paths = HashMap::from([("old.json".into(), 0)]);
        let bundle = json!({"format":"flowgen-pr-review-v1","merge":"base","head":"tip","flows":[
            {"title":"Unassigned changes","steps":[{"purpose":"Review removed labels","files":["old.json"]}]}
        ]});
        let flow = ReviewFlow::parse(&serde_json::to_vec(&bundle).unwrap(), "base", "tip", &paths)
            .unwrap();
        let patches = vec![patch_text(&files[0].patch)];
        let index = ChangeIndex::group(&flow, &paths, &files, &patches, &HashMap::new());
        let entry = &index.groups[0].files[0];
        assert_eq!(entry.direct_lines, 0);
        let rows: Vec<_> = entry
            .evidence
            .iter()
            .flat_map(|h| &h.rows)
            .map(|r| &files[0].patch[r.clone()])
            .collect();
        assert_eq!(rows, ["-old title\n", "-old hint\n"]);
    }

    #[test]
    fn both_editor_behaviors_show_their_translations_and_the_union_keeps_every_edit() {
        let file = |path: &str, patch: &str| FilePatch {
            path: path.into(),
            old_path: path.into(),
            patch: patch.into(),
            status: "M".into(),
            file_commit: None,
        };
        let files = vec![
            file("editor.json", "--- a/editor.json\n+++ b/editor.json\n@@ -3,0 +4 @@\n+\"BalanceBlock.italianDiscountHint\": \"Hint\",\n@@ -90,0 +92 @@\n+\"ItalianDiscountPreviewModal.back\": \"Back\"\n"),
            file("balance.tsx", "@@ -8 +8 @@\n-old()\n+showBalanceHint()\n@@ -80 +80 @@\n-oldFallback()\n+fallback()\n"),
            FilePatch { old_path: "before.tsx".into(), ..file("modal.tsx", "@@ -1 +1 @@\n-oldPreview()\n+showModal()\n") },
            file("script", "diff --git a/script b/script\nold mode 100644\nnew mode 100755\n"),
        ];
        let paths = files
            .iter()
            .enumerate()
            .map(|(i, f)| (f.path.clone(), i))
            .collect();
        let patches: Vec<_> = files.iter().map(|f| patch_text(&f.patch)).collect();
        let graph = |file, line| {
            json!({"edges":[],"nodes":[{
            "id":"action","title":"Action","layer":"UI","file":file,"sequence":0,"depth":0,
            "anchors":[{"kind":"step","show":"Show the message","line":line}]}]})
        };
        let mut preview = graph("before.tsx", 1);
        let anchor = &mut preview["nodes"][0]["anchors"][0];
        anchor["side"] = json!("base");
        anchor["related"] = json!([{"label":"Translations","file":"editor.json"},
                                   {"label":"Runner permissions","file":"script"}]);
        let bundle = json!({"format":"flowgen-pr-review-v1","merge":"base","head":"tip","flows":[
            {"title":"Balance","steps":[{"purpose":"Show totals","files":["balance.tsx","modal.tsx","editor.json","script"],"references":["modal.tsx"]}],"graph":graph("balance.tsx",8)},
            {"title":"Preview","steps":[],"graph":preview}
        ]});
        let flow = ReviewFlow::parse(&serde_json::to_vec(&bundle).unwrap(), "base", "tip", &paths)
            .unwrap();
        let call = |line| locales::CallLines {
            start: line,
            key: line,
        };
        let consumers = HashMap::from([
            ((0, 0), vec![(1, false, call(8))]),
            ((0, 1), vec![(2, false, call(1))]),
        ]);
        let result = ChangeIndex::group(&flow, &paths, &files, &patches, &consumers);
        assert_eq!(
            (
                result.all.files.len(),
                result.all.hunks,
                result.all.additions,
                result.all.deletions
            ),
            (4, 5, 5, 3)
        );
        let balance = &result.groups[0].files;
        let modal = &result.groups[1].files;
        assert!(balance[0].text(&files[0]).contains("BalanceBlock."));
        assert!(!balance[0]
            .text(&files[0])
            .contains("ItalianDiscountPreviewModal."));
        assert!(modal[0]
            .text(&files[0])
            .contains("ItalianDiscountPreviewModal."));
        assert!(!modal[0].text(&files[0]).contains("BalanceBlock."));
        assert_eq!(balance[1].text(&files[1]), files[1].patch); // includes the unanchored fallback
        assert_eq!(balance[2].text(&files[2]), files[2].patch); // whole-file reference
        assert_eq!(modal[2].text(&files[3]), files[3].patch); // metadata-only related change
        let drawn_rows = |entry: &FileChanges| {
            let raw = &files[entry.file].patch;
            entry
                .evidence
                .iter()
                .flat_map(|h| &h.rows)
                .map(|r| &raw[r.clone()])
                .collect::<String>()
        };
        assert_eq!(balance[1].direct_lines, 2);
        assert_eq!(
            drawn_rows(&balance[1]),
            "-oldFallback()\n+fallback()\n"
        );
        assert_eq!(modal[1].direct_lines, 2); // both sides of the replacement, through the old path
        assert_eq!(drawn_rows(&modal[1]), "");
        assert_eq!(
            drawn_rows(&modal[0]),
            "+\"ItalianDiscountPreviewModal.back\": \"Back\"\n"
        );
        assert_eq!(drawn_rows(&modal[2]), "old mode 100644\nnew mode 100755\n");
        let review_rows = |entry: &FileChanges| {
            let patch = &patches[entry.file];
            entry.evidence_review_rows(patch).into_iter()
                .map(|row| (patch.source_line(row, true), patch.source_line(row, false)))
                .collect::<Vec<_>>()
        };
        assert!(review_rows(&modal[1]).is_empty());
        assert_eq!(review_rows(&balance[1]), [(Some(80), None), (None, Some(80))]);
        assert_eq!(review_rows(&modal[2]), [(None, None)]);
        for group in &result.groups {
            let mapped: usize = group
                .files
                .iter()
                .map(|f| {
                    f.direct_lines
                        + f.evidence
                            .iter()
                            .map(|h| h.additions + h.deletions)
                            .sum::<usize>()
                })
                .sum();
            assert_eq!(mapped, group.additions + group.deletions);
        }
        for all in &result.all.files {
            let input = &files[all.file].patch;
            assert_eq!(all.text(&files[all.file]), *input);
            let ranges: BTreeSet<_> = result
                .groups
                .iter()
                .flat_map(|group| &group.files)
                .filter(|f| f.file == all.file)
                .flat_map(|f| f.ranges.iter().map(|r| (r.start, r.end)))
                .collect();
            let union: String = ranges
                .into_iter()
                .map(|(start, end)| &input[start..end])
                .collect();
            assert_eq!(union, *input);
        }
    }
}
