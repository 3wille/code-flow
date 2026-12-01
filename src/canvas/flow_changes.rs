//! Keep the pinned Git changes available independently of diagram generation.
use super::{model::hunk_lines, review_flow::ReviewFlow, FilePatch, PatchText};
use std::collections::{BTreeSet, HashMap};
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
    ranges: Vec<Range<usize>>,
}

impl FileChanges {
    pub fn text(&self, file: &FilePatch) -> String {
        self.ranges
            .iter()
            .map(|range| &file.patch[range.clone()])
            .collect()
    }
}

impl GroupChanges {
    fn add(&mut self, file: usize, hunk: &Hunk) {
        if self.files.last().is_none_or(|last| last.file != file) {
            self.files.push(FileChanges {
                file,
                ranges: Vec::new(),
            });
        }
        let ranges = &mut self.files.last_mut().unwrap().ranges;
        if ranges
            .last()
            .is_none_or(|last| last.start < hunk.header.start)
        {
            ranges.push(hunk.header.clone());
        }
        if !hunk.bytes.is_empty() {
            self.additions += hunk.additions;
            self.deletions += hunk.deletions;
            self.hunks += 1;
            ranges.push(hunk.bytes.clone());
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
                    mark(&node.file, anchor.side == "base", Some(anchor.line));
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
                    index.groups[group].add(file, hunk);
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
