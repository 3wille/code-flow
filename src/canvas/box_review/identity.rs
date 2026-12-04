use super::{BoxReview, FilePatch, Graph, GraphNode, PatchText};
use crate::backend::pinned_sources;
use crate::canvas::{flow_changes::GroupChanges, model::hunk_lines, review_flow::PinnedContext};
use regex::Regex;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, LazyLock},
};

pub(in crate::canvas) struct Documents(HashMap<String, Document>);

impl Documents {
    pub(in crate::canvas) fn load(
        graphs: &[Option<Graph>],
        files: &[FilePatch],
        paths: &HashMap<String, usize>,
        merge: &str,
        head: &str,
    ) -> Self {
        let mut specs = BTreeSet::new();
        for node in graphs.iter().flatten().flat_map(|g| &g.nodes) {
            let file = paths
                .get(&node.file)
                .map(|&i| &files[i])
                .or_else(|| files.iter().find(|f| f.old_path == node.file));
            let (old, new) = file_paths(&node.file, file);
            if let Some(path) = new {
                specs.insert(format!("{head}:{path}"));
            }
            if let Some(path) = old {
                specs.insert(format!("{merge}:{path}"));
            }
        }
        Self::new(pinned_sources::load(specs).unwrap_or_default())
    }
}

fn file_paths<'a>(
    path: &'a str,
    file: Option<&'a FilePatch>,
) -> (Option<&'a str>, Option<&'a str>) {
    match file {
        Some(f) => (
            (!f.status.starts_with('A')).then_some(f.old_path.as_str()),
            (!f.status.starts_with('D')).then_some(f.path.as_str()),
        ),
        None => (Some(path), Some(path)),
    }
}

impl Documents {
    fn new(sources: pinned_sources::Sources) -> Self {
        Self(
            sources
                .into_iter()
                .map(|(spec, text)| {
                    let path = spec.split_once(':').map_or("", |(_, path)| path);
                    let doc = Document::new(path, text);
                    (spec, doc)
                })
                .collect(),
        )
    }

    pub(in crate::canvas) fn context(
        &self,
        graph: &Graph,
        changes: &GroupChanges,
        paths: &HashMap<String, usize>,
        files: &[FilePatch],
        merge: &str,
        head: &str,
    ) -> PinnedContext {
        let mut anchors = HashMap::new();
        for node in &graph.nodes {
            for anchor in &node.anchors {
                anchors
                    .entry((node.file.as_str(), anchor.side == "base"))
                    .or_insert_with(Vec::new)
                    .push(anchor);
            }
        }
        let mut context = PinnedContext::new();
        for ((path, base), anchors) in anchors {
            let index = paths.get(path).copied().or_else(|| {
                base.then(|| files.iter().position(|f| f.old_path == path))
                    .flatten()
            });
            let file = index.map(|i| &files[i]);
            let (old, new) = file_paths(path, file);
            let (rev, source) = if base { (merge, old) } else { (head, new) };
            let doc = source.and_then(|p| self.0.get(&format!("{rev}:{p}")));
            // Read only headers of this group's hunks, not hunks assigned to other flows.
            let mut covered = Vec::new();
            if let Some(i) = index {
                if let Some(entry) = changes.files.iter().find(|e| e.file == i) {
                    for range in &entry.ranges {
                        let header = files[i].patch[range.clone()].lines().next().unwrap_or("");
                        if let Some((old, new)) = hunk_lines(header) {
                            covered.push(if base { old } else { new });
                        }
                    }
                }
            }
            let in_diff = |line| covered.iter().any(|r| r.contains(&line));
            let mut rows = BTreeMap::new();
            for anchor in anchors.into_iter().filter(|a| !in_diff(a.line)) {
                if let Some(doc) = doc.filter(|d| d.line(anchor.line).is_some()) {
                    for n in anchor.line.saturating_sub(5).max(1)..=anchor.line.saturating_add(5) {
                        if let Some(text) = doc.line(n).filter(|_| !in_diff(n)) {
                            rows.entry(n).or_insert_with(|| text.to_owned());
                        }
                    }
                } else if let Some(quote) = anchor.source.as_deref().and_then(|s| s.lines().next())
                {
                    rows.insert(anchor.line, quote.to_owned());
                } else {
                    rows.entry(anchor.line)
                        .or_insert_with(|| "Source unavailable at this revision.".to_owned());
                }
            }
            if !rows.is_empty() {
                context.insert((path.to_owned(), base), rows);
            }
        }
        context
    }
}

struct Document {
    text: Arc<str>,
    starts: Vec<usize>,
    // Sorted (zero-based start line, name) of verifiable declarations.
    declarations: Vec<(usize, String)>,
}

#[derive(Clone, Copy)]
struct Region<'a> {
    name: &'a str,
    text: &'a str,
    first: usize,
}

impl Document {
    fn new(path: &str, text: Arc<str>) -> Self {
        let mut offset = 0;
        let mut starts: Vec<_> = text
            .split_inclusive('\n')
            .map(|line| {
                let start = offset;
                offset += line.len();
                start
            })
            .collect();
        starts.push(text.len());
        let declarations = match path.rsplit('.').next() {
            Some("ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs") => {
                declarations(&text)
            }
            _ => Vec::new(),
        };
        Self {
            text,
            starts,
            declarations,
        }
    }

    fn line(&self, line: usize) -> Option<&str> {
        let span = self.starts.get(line.checked_sub(1)?..=line)?;
        Some(self.text[span[0]..span[1]].trim_end_matches(['\r', '\n']))
    }

    fn whole(&self) -> Region<'_> {
        Region {
            name: "",
            text: &self.text,
            first: 0,
        }
    }

    fn region(&self, index: usize) -> Region<'_> {
        let (start, name) = &self.declarations[index];
        let end = self
            .declarations
            .get(index + 1)
            .map_or(self.text.len(), |(line, _)| self.starts[*line]);
        // Blank space between declarations belongs to neither operation.
        let text = self.text[self.starts[*start]..end].trim_end_matches(['\r', '\n']);
        Region {
            name,
            text,
            first: *start,
        }
    }

    fn named(&self, name: &str) -> Option<Region<'_>> {
        let mut matching = self
            .declarations
            .iter()
            .enumerate()
            .filter(|(_, (_, n))| n == name);
        let (i, _) = matching.next()?;
        matching.next().is_none().then(|| self.region(i))
    }

    fn anchored(&self, node: &GraphNode, side: &str) -> Option<Region<'_>> {
        let mut anchors = node.anchors.iter().filter(|a| a.side == side).peekable();
        let first = anchors.peek()?.line.checked_sub(1)?;
        let Some(index) = self
            .declarations
            .partition_point(|(line, _)| *line <= first)
            .checked_sub(1)
        else {
            return Some(self.whole());
        };
        let (start, name) = &self.declarations[index];
        let end = self
            .declarations
            .get(index + 1)
            .map_or(usize::MAX, |(line, _)| *line);
        if anchors.all(|a| a.line > *start && a.line <= end) {
            return Some(self.named(name).unwrap_or_else(|| self.whole()));
        }
        Some(self.whole())
    }
}

/// Split ordinary JS/TS modules at top-level named declarations. In files
/// with ambiguous syntax use the whole pinned blob, so edits cannot be lost
/// through a guessed closing brace or a declaration inside a string.
fn declarations(source: &str) -> Vec<(usize, String)> {
    static DECL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^(?:export\s+(?:default\s+)?)?(?:declare\s+)?(?:async\s+)?(?:function\s*\*?\s+|(?:const|let|class|interface|enum|type)\s+)([a-zA-Z_$][a-zA-Z0-9_$]*)"
    ).unwrap()
    });
    let mut result = Vec::new();
    let mut stack = Vec::new();
    let mut block_comment = false;
    for (line, text) in source.lines().enumerate() {
        let mut chars = text.chars().peekable();
        let mut quote = None;
        if !block_comment && stack.is_empty() {
            if text.trim_start().starts_with('@') {
                return Vec::new();
            }
            if let Some(c) = DECL.captures(text) {
                result.push((line, c[1].to_owned()));
            }
        }
        while let Some(c) = chars.next() {
            if block_comment {
                if c == '*' && chars.next_if_eq(&'/').is_some() {
                    block_comment = false;
                }
            } else if let Some(delimiter) = quote {
                if c == '\\' {
                    chars.next();
                } else if c == delimiter {
                    quote = None;
                }
            } else {
                match c {
                    '/' if chars.next_if_eq(&'/').is_some() => break,
                    '/' if chars.next_if_eq(&'*').is_some() => block_comment = true,
                    // Regex literals, multiline templates and JSX can contain
                    // arbitrary delimiters. Use file granularity when uncertain.
                    '/' => return Vec::new(),
                    '\'' | '"' | '\x60' => quote = Some(c),
                    '(' => stack.push(')'),
                    '[' => stack.push(']'),
                    '{' => stack.push('}'),
                    ')' | ']' | '}' if stack.pop() != Some(c) => return Vec::new(),
                    _ => (),
                }
            }
        }
        if quote.is_some() {
            return Vec::new();
        }
    }
    if stack.is_empty() && !block_comment {
        result
    } else {
        Vec::new()
    }
}

fn digest(value: impl Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&value).expect("primitive evidence"))
    )
}

struct Evidence {
    operation: String,
    code: Option<String>,
    source: Option<String>,
    // Source-relative positions in original anchor order, for case-to-call edges.
    positions: Vec<(bool, usize)>,
}

fn evidence(
    node: &GraphNode,
    item: &BoxReview,
    docs: &Documents,
    files: &[FilePatch],
    patches: &[PatchText],
    merge: &str,
    head: &str,
) -> Evidence {
    let file = item.file.map(|i| &files[i]);
    let (old_path, path) = file_paths(&node.file, file);
    let base = old_path.and_then(|p| docs.0.get(&format!("{merge}:{p}")));
    let current = path.and_then(|p| docs.0.get(&format!("{head}:{p}")));
    let old = base.and_then(|d| d.anchored(node, "base"));
    let new = current.and_then(|d| d.anchored(node, "head"));
    let primary = new.or(old);
    let name = primary.map_or("", |s| s.name);
    let old = old.or_else(|| base.map(|doc| doc.named(name).unwrap_or_else(|| doc.whole())));
    let new = new.or_else(|| current.map(|doc| doc.named(name).unwrap_or_else(|| doc.whole())));
    let operation = digest((&node.file, name));
    let mut result = Evidence {
        operation,
        code: None,
        source: None,
        positions: Vec::new(),
    };
    let Some(primary) = primary else {
        return result;
    };
    if path.is_some() != current.is_some() || old_path.is_some() != base.is_some() {
        return result;
    }
    let mut anchors = Vec::new();
    for a in &node.anchors {
        let (doc, scope) = if a.side == "base" {
            (base, old)
        } else {
            (current, new)
        };
        let Some((line, scope)) = doc.and_then(|d| d.line(a.line)).zip(scope) else {
            return result;
        };
        if a.source.as_deref().is_some_and(|s| s != line) {
            return result;
        }
        let position = (a.side == "base", a.line - scope.first);
        result.positions.push(position);
        anchors.push((position, line));
    }
    anchors.sort_unstable();
    let mut edits = Vec::new();
    if let Some(index) = item.file {
        let patch = &patches[index];
        let mut rows = item.rows.iter().copied().peekable();
        for (i, displayed) in patch.content.lines().enumerate() {
            if rows.next_if_eq(&i).is_none() {
                continue;
            }
            // Drop only the two rendered line-number columns. Keep the diff
            // side, indentation and source bytes used to credit this row.
            let width = |old| {
                patch
                    .source_line(i, old)
                    .map_or(5, |n| n.to_string().len().max(5))
            };
            let Some(line) = displayed.get(width(true) + width(false) + 3..) else {
                return result;
            };
            edits.push(line);
        }
        if rows.peek().is_some() {
            return result;
        }
    }
    result.source = (primary.text.len() <= 64 * 1024).then(|| primary.text.to_owned());
    result.code = Some(digest((
        old.map(|r| r.text),
        new.map(|r| r.text),
        anchors,
        edits,
    )));
    result
}

pub(super) fn identify(
    graph: &Graph,
    boxes: &mut [BoxReview],
    docs: &Documents,
    files: &[FilePatch],
    patches: &[PatchText],
    merge: &str,
    head: &str,
) {
    let evidence: Vec<_> = graph
        .nodes
        .iter()
        .zip(boxes.iter())
        .map(|(node, item)| evidence(node, item, docs, files, patches, merge, head))
        .collect();
    let indices: HashMap<_, _> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let mut counts = HashMap::new();
    for e in &evidence {
        *counts.entry(&e.operation).or_insert(0usize) += 1;
    }
    let mut callers = HashMap::new();
    for edge in &graph.edges {
        if matches!(edge.kind.as_str(), "call" | "handoff" | "sequence") {
            let from = &evidence[indices[edge.from.as_str()]];
            let case = edge.from_anchor.and_then(|row| from.positions.get(row));
            callers
                .entry(edge.to.as_str())
                .or_insert_with(Vec::new)
                .push((&from.operation, &edge.kind, case));
        }
    }
    let mut entries: Vec<_> = indices
        .iter()
        .filter(|(id, _)| !callers.contains_key(**id))
        .map(|(_, &index)| &evidence[index].operation)
        .collect();
    entries.sort_unstable();
    for ((node, item), e) in graph.nodes.iter().zip(boxes).zip(&evidence) {
        item.operation.clone_from(&e.operation);
        let mut parents = callers.remove(node.id.as_str()).unwrap_or_default();
        parents.sort_unstable();
        item.occurrence = digest((&entries, parents));
        item.source.clone_from(&e.source);
        let Some(code) = &e.code else { continue };
        let mut routes = Vec::new();
        for edge in graph.edges.iter().filter(|edge| edge.from == node.id) {
            let to = &evidence[indices[edge.to.as_str()]];
            let case = edge.from_anchor.map(|row| e.positions[row]);
            let disambiguator =
                (counts[&to.operation] > 1 || to.code.is_none()).then_some(&edge.to);
            routes.push((&edge.kind, &to.operation, disambiguator, case));
        }
        routes.sort_unstable();
        item.signature = Some(digest(("source-and-routes-v1", code, routes)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MAIN: &str = "export function choose() {\n  return connect();\n}\n\nexport function connect() {\n  return save();\n}\n";

    fn graph(src: &str) -> Graph {
        let nodes = ["return connect();", "return save();"].iter().enumerate().map(|(i, needle)| {
            let (line, text) = src.lines().enumerate().find(|(_, line)| line.trim() == *needle).unwrap();
            json!({"id":i.to_string(),"file":"app.ts","layer":"service","title":needle,"sequence":i,
                "depth":0,"anchors":[{"kind":"call","line":line+1,"source":text,"show":"Call"}]})
        }).collect::<Vec<_>>();
        serde_json::from_value(json!({"nodes":nodes,"edges":[{"from":"0","to":"1",
            "kind":"call","label":"Connect","fromAnchor":0}]}))
        .unwrap()
    }

    fn boxes(graph: &Graph, base: &str, head: &str) -> Vec<BoxReview> {
        let docs = Documents::new(HashMap::from([
            ("head:app.ts".into(), Arc::from(head)),
            ("base:app.ts".into(), Arc::from(base)),
        ]));
        let mut items = graph
            .nodes
            .iter()
            .map(|n| BoxReview::new("flow", n, &[], &[], &HashMap::new()))
            .collect::<Vec<_>>();
        identify(graph, &mut items, &docs, &[], &[], "base", "head");
        items
    }

    #[test]
    fn pinned_context_uses_the_authored_side_and_skips_only_this_groups_diff() {
        use crate::canvas::flow_changes::FileChanges;

        let raw = "@@ -2,2 +2,1 @@\n-removed\n keep\n@@ -8 +7 @@\n-old\n+new\n";
        let next = raw.find("@@ -8").unwrap();
        let files = [FilePatch {
            path: "new.txt".into(),
            old_path: "old.txt".into(),
            status: "R".into(),
            patch: raw.into(),
            file_commit: None,
        }];
        let paths = HashMap::from([("new.txt".to_owned(), 0)]);
        let changes = GroupChanges {
            files: vec![FileChanges {
                file: 0,
                ranges: vec![0..next],
                direct_lines: 0,
                evidence: vec![],
            }],
            ..Default::default()
        };
        let node = |file, side, line| {
            json!({"id":file,"file":file,"title":file,"layer":"App",
            "sequence":0,"depth":0,"anchors":[{"side":side,"kind":"read","show":"Read","line":line}]})
        };
        let graph: Graph = serde_json::from_value(json!({"edges":[],"nodes":[
            node("old.txt", "base", 5), node("new.txt", "head", 5), node("other", "head", 1)
        ]}))
        .unwrap();
        let docs = Documents::new(HashMap::from([
            (
                "base:old.txt".into(),
                Arc::from("first\nremoved\nkeep\n4\n  before\n6\n7\nold\n9\n10\n11\n"),
            ),
            (
                "tip:new.txt".into(),
                Arc::from("first\nkeep\n4\n  after\n5\n6\nnew\n8\n9\n10\n11"),
            ),
            ("tip:other".into(), Arc::from("untouched\r\n\r\n  neighbor")),
        ]));
        let context = docs.context(&graph, &changes, &paths, &files, "base", "tip");
        let old = &context[&("old.txt".into(), true)];
        assert_eq!(
            old.keys().copied().collect::<Vec<_>>(),
            [1, 4, 5, 6, 7, 8, 9, 10]
        );
        assert_eq!(old[&5], "  before");
        assert_eq!(old[&8], "old"); // the other group's hunk is visible here as source
        let head = &context[&("new.txt".into(), false)];
        assert!(!head.contains_key(&2));
        assert_eq!(head[&3], "4");
        assert_eq!(head[&4], "  after");
        let other = &context[&("other".into(), false)];
        assert_eq!(
            other.values().map(String::as_str).collect::<Vec<_>>(),
            ["untouched", "", "  neighbor"]
        );
    }

    #[test]
    fn unavailable_pinned_context_shows_only_quoted_lines_or_an_explanation() {
        let mut graph = graph(MAIN);
        graph.nodes[0].anchors[0].source = Some("  quoted\r\nnot a second row".into());
        graph.nodes[1].anchors[0].source = None;
        let docs = Documents::new(HashMap::new());
        let context = docs.context(
            &graph,
            &GroupChanges::default(),
            &HashMap::new(),
            &[],
            "base",
            "tip",
        );
        let rows = &context[&("app.ts".into(), false)];
        assert_eq!(rows.keys().copied().collect::<Vec<_>>(), [2, 6]);
        assert_eq!(rows[&2], "  quoted");
        assert!(rows[&6].contains("unavailable"));
    }

    #[test]
    fn unchanged_callers_survive_a_callee_guard_and_presentation_changes() {
        let original = boxes(&graph(MAIN), MAIN, MAIN);
        assert!(original.iter().all(|b| b.signature.is_some()));
        let next = format!(
            "import {{ z }} from 'lib';\n{}",
            MAIN.replace(
                "  return save();",
                "  if (blocked()) throw new Error();\n  return save();"
            )
        );
        let mut graph = graph(&next);
        graph.nodes[0].title = "Reworded".into();
        graph.nodes[0].anchors[0].show = "Different wording".into();
        graph.nodes[0].sequence = 42;
        graph.edges[0].label = "Save account".into();
        let revised = boxes(&graph, MAIN, &next);
        assert_eq!(original[0].operation, revised[0].operation);
        assert_eq!(original[0].signature, revised[0].signature);
        assert_eq!(original[1].operation, revised[1].operation);
        assert_ne!(original[1].signature, revised[1].signature);
        assert!(revised[1]
            .source
            .as_ref()
            .unwrap()
            .contains("if (blocked())"));
        graph.edges.clear();
        assert_ne!(
            boxes(&graph, MAIN, &next)[0].signature,
            revised[0].signature
        );
    }

    #[test]
    fn base_side_changes_and_unverifiable_anchors_cannot_receive_an_old_approval() {
        let mut g = graph(MAIN);
        let before = boxes(&g, MAIN, MAIN);
        let changed_base = MAIN.replace("  return save();", "  return save(old);");
        let after = boxes(&g, &changed_base, MAIN);
        assert_eq!(before[0].signature, after[0].signature);
        assert_ne!(before[1].signature, after[1].signature);
        g.nodes[1].anchors[0].side = "base".into();
        assert!(boxes(&g, &changed_base, MAIN)[1].signature.is_none());
        // The stored text really was present only on the base side.
        g.nodes[1].anchors[0].source = Some("  return save(old);".into());
        let deleted = boxes(&g, &changed_base, MAIN);
        assert!(deleted[1].signature.is_some());
        assert!(deleted[1].source.as_ref().unwrap().contains("save(old)"));
    }

    #[test]
    fn identical_appearances_in_the_same_calling_context_remain_ambiguous() {
        let mut g = graph(MAIN);
        let original = boxes(&g, MAIN, MAIN);
        g.nodes[1].title = "Reworded".into();
        let duplicate = boxes(&g, MAIN, MAIN);
        assert_eq!(original[1].operation, duplicate[1].operation);
        assert_eq!(original[1].occurrence, duplicate[1].occurrence);
        g.edges.clear();
        let independent = boxes(&g, MAIN, MAIN);
        assert_eq!(original[1].operation, independent[1].operation);
        assert_ne!(original[1].occurrence, independent[1].occurrence);
    }

    #[test]
    fn unsupported_syntax_covers_the_whole_file() {
        let unscoped = Document::new(
            "app.ts",
            Arc::from("export const text = \x60\nexport function fictive() {\n\x60;\n"),
        );
        assert!(unscoped.declarations.is_empty());
        let opaque = Document::new("app.rb", Arc::from("def one; end\ndef two; end"));
        assert!(opaque.declarations.is_empty());
    }
}
