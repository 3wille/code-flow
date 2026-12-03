//! A bounded, non-executing TypeScript/JavaScript trace over pinned Git blobs.
//! Pi receives small statement IDs, not a request to rediscover/copy source.
mod syntax;
pub(super) use syntax::imports_sibling;

use super::{pinned_sources, Clone, Result, Review};
use crate::canvas::{is_spec, patch_text};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use syntax::{Module, Target};

fn script(path: &str) -> bool {
    matches!(
        path.rsplit('.').next(),
        Some("ts" | "tsx" | "js" | "jsx" | "mjs" | "mts" | "cts" | "cjs")
    ) && !path.ends_with(".d.ts")
        && !is_spec(path)
}

fn join(dir: &str, path: &str) -> Option<String> {
    let mut parts: Vec<_> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "." | "" => (),
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

fn directory(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |p| p.0)
}

struct Resolver {
    tree: BTreeSet<String>,
    packages: HashMap<String, Option<String>>,
    workspace_imports: HashMap<String, HashSet<String>>,
}

impl Resolver {
    fn module(&self, file: &str, spec: &str) -> Option<String> {
        let path = if spec.starts_with("./") || spec.starts_with("../") {
            join(directory(file), spec)?
        } else {
            let mut dir = directory(file);
            let allowed = loop {
                if let Some(deps) = self.workspace_imports.get(dir) {
                    break deps.iter().any(|d| {
                        spec == d
                            || spec
                                .strip_prefix(d)
                                .is_some_and(|tail| tail.starts_with('/'))
                    });
                }
                if dir.is_empty() {
                    break false;
                }
                dir = directory(dir);
            };
            if !allowed {
                return None;
            }
            self.packages.get(spec)?.clone()?
        };
        if self.tree.contains(&path) && script(&path) {
            return Some(path);
        }
        // No guessing when two modules could satisfy the same specifier.
        let stem = path.strip_suffix(".js").unwrap_or(&path);
        let candidates: Vec<_> = ["ts", "tsx", "js", "jsx", "mts", "mjs", "cts", "cjs"]
            .iter()
            .flat_map(|ext| [format!("{stem}.{ext}"), format!("{stem}/index.{ext}")])
            .filter(|p| self.tree.contains(p))
            .collect();
        (candidates.len() == 1).then(|| candidates[0].clone())
    }
}

struct Parsed {
    module: Module,
    lines: Vec<String>,
}

#[derive(Clone)]
struct Row {
    line: usize,
    source: String,
    excerpt: String,
    kind: &'static str,
    changed: bool,
    target: Option<usize>,
}

struct Scope {
    file: String,
    side: &'static str,
    name: String,
    rows: Vec<Row>,
}

#[derive(Default)]
pub(super) struct Index {
    pub changed_scripts: BTreeSet<usize>,
    scopes: Vec<Scope>,
}

impl Index {
    pub fn build(repo: &Clone<'_>, review: &Review) -> Result<Self> {
        let mut index = Self::default();
        for (side, oid) in [("head", &review.head), ("base", &review.merge)] {
            let mut edits = BTreeMap::new();
            for (file_id, file) in review.files.iter().enumerate() {
                let path = if side == "base" {
                    &file.old_path
                } else {
                    &file.path
                };
                if script(path) {
                    let lines: BTreeSet<_> = patch_text(&file.patch)
                        .edited_lines(side == "base")
                        .collect();
                    if !lines.is_empty() {
                        index.changed_scripts.insert(file_id);
                        edits.insert(path.clone(), (file.path.clone(), lines));
                    }
                }
            }
            if !edits.is_empty() {
                index.add_side(repo, oid, side, edits)?;
            }
        }
        Ok(index)
    }

    fn add_side(
        &mut self,
        repo: &Clone<'_>,
        oid: &str,
        side: &'static str,
        edits: BTreeMap<String, (String, BTreeSet<usize>)>,
    ) -> Result<()> {
        let listing = repo.git(&["ls-tree", "-rz", "--name-only", oid])?;
        let tree: BTreeSet<_> = listing
            .split(|&b| b == 0)
            .filter_map(|b| std::str::from_utf8(b).ok())
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect();
        let read = |paths: &BTreeSet<String>| {
            pinned_sources::read(
                &repo.root,
                paths.iter().map(|p| format!("{oid}:{p}")).collect(),
            )
        };
        let mut resolver = Resolver {
            tree,
            packages: HashMap::new(),
            workspace_imports: HashMap::new(),
        };
        let manifests: BTreeSet<_> = resolver
            .tree
            .iter()
            .filter(|p| p.as_str() == "package.json" || p.ends_with("/package.json"))
            .cloned()
            .collect();
        let packages = read(&manifests)?;
        for path in manifests {
            let Some(doc) = packages
                .get(&format!("{oid}:{path}"))
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
            else {
                continue;
            };
            let deps = resolver
                .workspace_imports
                .entry(directory(&path).to_owned())
                .or_default();
            for field in [
                "dependencies",
                "devDependencies",
                "peerDependencies",
                "optionalDependencies",
            ] {
                for (name, version) in doc[field].as_object().into_iter().flatten() {
                    if matches!(
                        version.as_str(),
                        Some("workspace:*" | "workspace:^" | "workspace:~")
                    ) {
                        deps.insert(name.clone());
                    }
                }
            }
            let Some(name) = doc["name"].as_str() else {
                continue;
            };
            deps.insert(name.into());
            // Only explicit, unconditional workspace source exports. Never
            // load a package, tsconfig plugin, or JS from the review checkout.
            let mut export = |key: &str, value: &Value| {
                if let Some(target) = value.as_str().filter(|s| s.starts_with("./")) {
                    if let Some(path) = join(directory(&path), target) {
                        resolver
                            .packages
                            .entry(key.to_owned())
                            .and_modify(|p| *p = None)
                            .or_insert(Some(path));
                    }
                }
            };
            export(name, &doc["exports"]);
            if let Some(entries) = doc["exports"].as_object() {
                for (key, target) in entries {
                    if key == "." {
                        export(name, target)
                    } else if let Some(sub) = key.strip_prefix("./") {
                        export(&format!("{name}/{sub}"), target)
                    }
                }
            }
        }
        let mut parsed: BTreeMap<String, Parsed> = BTreeMap::new();
        let mut batch: BTreeSet<_> = edits.keys().take(256).cloned().collect();
        // Include nearby unchanged callers; prove the binding below, never
        // connect functions merely because they live in the same directory.
        let dirs: HashSet<_> = edits.keys().map(|p| directory(p)).collect();
        batch.extend(
            resolver
                .tree
                .iter()
                .filter(|p| script(p) && dirs.contains(directory(p)) && !edits.contains_key(*p))
                .take(96)
                .cloned(),
        );
        let mut visited = HashSet::new();
        for _ in 0..4 {
            if batch.is_empty() {
                break;
            }
            let blobs = read(&batch)?;
            let mut next = BTreeSet::new();
            visited.extend(batch.iter().cloned());
            for path in batch {
                let Some(source) = blobs.get(&format!("{oid}:{path}")) else {
                    continue;
                };
                let Some(module) = syntax::parse(&path, source) else {
                    continue;
                };
                let targets = module
                    .functions
                    .iter()
                    .flat_map(|f| f.rows.iter().filter_map(|r| r.target.as_ref()));
                for target in targets.chain(module.exports.values()) {
                    if let Target::Import(spec, _) = target {
                        if let Some(p) = resolver
                            .module(&path, spec)
                            .filter(|p| !visited.contains(p))
                        {
                            next.insert(p);
                        }
                    }
                }
                parsed.insert(
                    path,
                    Parsed {
                        module,
                        lines: source.lines().map(str::to_owned).collect(),
                    },
                );
            }
            batch = next
                .into_iter()
                .take(512usize.saturating_sub(visited.len()))
                .collect();
        }
        let mut offsets = HashMap::new();
        let mut offset = self.scopes.len();
        for (path, p) in &parsed {
            offsets.insert(path.as_str(), offset);
            offset += p.module.functions.len();
        }
        let resolve = |file: &str, target: &Target| -> Option<usize> {
            let mut path = file.to_owned();
            let mut target = target;
            for _ in 0..8 {
                match target {
                    Target::Local(i) => return Some(offsets.get(path.as_str())? + i),
                    Target::Import(spec, name) => {
                        path = resolver.module(&path, spec)?;
                        target = parsed.get(&path)?.module.exports.get(name)?;
                    }
                }
            }
            None
        };
        for (file, p) in &parsed {
            let edit = edits.get(file);
            for f in &p.module.functions {
                let mut rows = Vec::new();
                for stmt in &f.rows {
                    // Use the actual edited line if a multi-line guard/return
                    // spans it. Keep the exact source separately from the tiny
                    // bounded, read-only excerpt supplied to the labeler.
                    let end = stmt.end.min(stmt.line + 2).min(p.lines.len());
                    let change = edit.and_then(|e| e.1.range(stmt.line..=end).next().copied());
                    let line = change.unwrap_or(stmt.line);
                    let Some(source) = p.lines.get(line - 1) else {
                        continue;
                    };
                    if source.trim().is_empty() {
                        continue;
                    }
                    let excerpt = p.lines[stmt.line - 1..end]
                        .iter()
                        .map(|s| s.trim())
                        .collect::<Vec<_>>()
                        .join(" ");
                    rows.push(Row {
                        line,
                        kind: stmt.kind,
                        changed: change.is_some(),
                        source: source.clone(),
                        excerpt: excerpt.chars().take(180).collect(),
                        target: stmt.target.as_ref().and_then(|t| resolve(file, t)),
                    });
                }
                self.scopes.push(Scope {
                    file: edit.map_or(file, |e| &e.0).clone(),
                    side,
                    name: f.name.clone(),
                    rows,
                });
            }
        }
        Ok(())
    }

    pub fn packet(&self, files: &HashSet<&str>) -> Option<Packet<'_>> {
        let changed: HashSet<_> = self
            .scopes
            .iter()
            .enumerate()
            .filter(|(_, s)| files.contains(s.file.as_str()) && s.rows.iter().any(|r| r.changed))
            .map(|(i, _)| i)
            .collect();
        if changed.is_empty() {
            return None;
        }
        let called: HashSet<_> = changed
            .iter()
            .flat_map(|&i| self.scopes[i].rows.iter().filter_map(|r| r.target))
            .collect();
        let head_functions: HashSet<_> = self
            .scopes
            .iter()
            .filter(|s| s.side == "head")
            .map(|s| (&s.file, &s.name))
            .collect();
        let mut ranked: Vec<_> = self
            .scopes
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let caller = s
                    .rows
                    .iter()
                    .any(|r| r.target.is_some_and(|t| changed.contains(&t)));
                if s.rows.is_empty() || !(changed.contains(&i) || caller || called.contains(&i)) {
                    return None;
                }
                Some((
                    (
                        s.side == "base" && head_functions.contains(&(&s.file, &s.name)),
                        !changed.contains(&i),
                        !caller,
                        !called.contains(&i),
                        i,
                    ),
                    i,
                ))
            })
            .collect();
        ranked.sort_unstable();
        // Reserve a representative for each changed focus file before giving
        // a second slot to a file with many changed helpers. Preserve the
        // head/base and call-context ranking within each tier.
        let mut represented = HashSet::new();
        let (first, rest): (Vec<_>, Vec<_>) = ranked.into_iter().map(|(_, i)| i).partition(|i| {
            changed.contains(i) && represented.insert(self.scopes[*i].file.as_str())
        });
        let scopes: Vec<_> = first.into_iter().chain(rest).take(24).collect();
        let mut rows = Vec::new();
        let mut calls = BTreeSet::new();
        let mut functions = Vec::new();
        for (number, &i) in scopes.iter().enumerate() {
            let scope = &self.scopes[i];
            for target in scope
                .rows
                .iter()
                .filter_map(|r| r.target)
                .filter(|t| *t != i)
            {
                if let Some(j) = scopes.iter().position(|s| *s == target) {
                    calls.insert((number, j));
                }
            }
            let mut candidates: Vec<_> = scope.rows.iter().collect();
            candidates.sort_by_key(|r| {
                (
                    !r.changed,
                    !r.target.is_some_and(|t| scopes.contains(&t)),
                    r.kind == "step",
                )
            });
            candidates.truncate(10);
            candidates.sort_by_key(|r| r.line);
            let statements: Vec<_> = candidates.iter().enumerate().map(|(row, r)| {
                json!({"row":row,"kind":r.kind,"changed":r.changed,"code":r.excerpt,"calls":r.target.and_then(|t| scopes.iter().position(|i| *i == t))})
            }).collect();
            rows.push(candidates);
            functions.push(json!({"function":number,"file":scope.file,"side":scope.side,"name":scope.name,"statements":statements}));
        }
        Some(Packet {
            index: self,
            scopes,
            rows,
            functions,
            calls,
        })
    }
}

pub(super) struct Packet<'a> {
    index: &'a Index,
    scopes: Vec<usize>,
    rows: Vec<Vec<&'a Row>>,
    pub functions: Vec<Value>,
    pub calls: BTreeSet<(usize, usize)>,
}

#[derive(Deserialize)]
struct Choice {
    boxes: Vec<Explanation>,
}
#[derive(Deserialize)]
struct Explanation {
    function: usize,
    title: String,
    summary: String,
    rows: Vec<Label>,
}
#[derive(Deserialize)]
struct Label {
    row: usize,
    show: String,
}

/// Place callers above their callees, even if Pi described the result first.
/// Recursion and shared callees are edges to existing boxes, not new boxes.
fn call_grid(children: &[Vec<usize>]) -> Vec<(usize, usize)> {
    fn visit(
        i: usize,
        col: &mut usize,
        depth: usize,
        children: &[Vec<usize>],
        cells: &mut [Option<(usize, usize)>],
    ) {
        cells[i] = Some((*col, depth));
        let mut descended = false;
        for &child in &children[i] {
            if cells[child].is_none() {
                if descended {
                    *col += 1;
                }
                visit(child, col, depth + 1, children, cells);
                descended = true;
            }
        }
    }
    let targets: HashSet<_> = children.iter().flatten().copied().collect();
    let indices = 0..children.len();
    let mut cells = vec![None; children.len()];
    let mut col = 0;
    for i in indices
        .clone()
        .filter(|i| !targets.contains(i))
        .chain(indices)
    {
        if cells[i].is_none() {
            visit(i, &mut col, 0, children, &mut cells);
            col += 1;
        }
    }
    cells.into_iter().map(Option::unwrap).collect()
}

impl Packet<'_> {
    /// The response cannot set a path, edge, line number, side, or grid cell.
    pub fn diagram(
        &self,
        choice: Value,
        title: &str,
        description: &str,
        files: &HashSet<&str>,
    ) -> Result<Value> {
        let choice: Choice = serde_json::from_value(choice)
            .map_err(|e| format!("Invalid evidence selection: {e}"))?;
        if choice.boxes.is_empty() {
            return Err("Select at least one behavior box.".into());
        }
        let mut nodes = vec![];
        let mut owners = HashMap::new();
        let mut steps = vec![];
        let mut assigned = HashSet::new();
        let mut changed_files = HashSet::new();
        let mut selected = vec![];
        for (i, b) in choice.boxes.into_iter().enumerate() {
            if b.title.trim().is_empty() || b.summary.trim().is_empty() || b.rows.is_empty() {
                return Err("Each box needs a title, summary and at least one source row.".into());
            }
            let &s = self
                .scopes
                .get(b.function)
                .ok_or_else(|| format!("Unknown function {} in box '{}'.", b.function, b.title))?;
            let scope = &self.index.scopes[s];
            if let Some(previous) = owners.insert(s, i) {
                return Err(format!(
                    "Box '{}' repeats function {} ({}) from box {}. Combine its rows into one box.",
                    b.title,
                    b.function,
                    scope.name,
                    previous + 1
                ));
            }
            let candidates = &self.rows[b.function];
            let mut anchors = vec![];
            let mut chosen: Vec<&Row> = vec![];
            for label in b.rows {
                let &row = candidates.get(label.row).ok_or_else(|| {
                    format!(
                    "Function {} ({}) has row numbers 0 through {}. Replace row {} in box '{}'.",
                    b.function, scope.name, candidates.len() - 1, label.row, b.title
                )
                })?;
                if chosen.iter().any(|&r| std::ptr::eq(r, row)) {
                    return Err(format!(
                        "Box '{}' repeats row {}. Keep the row only once.",
                        b.title, label.row
                    ));
                }
                if label.show.trim().is_empty() {
                    return Err(format!(
                        "Give row {} in box '{}' a nonempty show label.",
                        label.row, b.title
                    ));
                }
                if row.changed {
                    changed_files.insert(scope.file.as_str());
                }
                anchors.push(json!({"kind":row.kind,"show":label.show,"line":row.line,"source":row.source,"side":scope.side}));
                chosen.push(row);
            }
            let id = format!("box{}", i + 1);
            if files.contains(scope.file.as_str()) && assigned.insert(&scope.file) {
                steps.push(json!({"node":id,"purpose":b.summary,"files":[scope.file]}));
            }
            nodes.push(json!({"id":id,"title":b.title,"summary":b.summary,"layer":if scope.side == "base" {"Base revision"} else {""},"file":scope.file,"anchors":anchors}));
            selected.push((s, chosen));
        }
        // A connected pair elsewhere in the flow cannot stand in for the
        // changed execution path the planner identified in another file.
        let mut missing = BTreeMap::<&str, String>::new();
        for (function, candidates) in self.rows.iter().enumerate() {
            let path = self.index.scopes[self.scopes[function]].file.as_str();
            if files.contains(path) && !changed_files.contains(path) {
                if let Some(row) = candidates.iter().position(|r| r.changed) {
                    missing
                        .entry(path)
                        .or_insert_with(|| format!("{path} (e.g. function {function}, row {row})"));
                }
            }
        }
        if !missing.is_empty() {
            let hints = missing.into_values().collect::<Vec<_>>().join(", ");
            return Err(format!(
                "Select a changed statement from each missing runtime focus file: {hints}."
            ));
        }
        let mut edges = vec![];
        let mut children = vec![Vec::new(); nodes.len()];
        for (i, (scope, rows)) in selected.iter().enumerate() {
            let mut linked = HashSet::new();
            for r in &self.index.scopes[*scope].rows {
                let Some(j) = r.target.and_then(|t| owners.get(&t)).copied() else {
                    continue;
                };
                if i == j || !linked.insert(j) {
                    continue;
                }
                // Include the witnessed call site even when Pi selected the
                // guard and outcome instead. Never connect two selected files
                // by adjacency, and never cross the base/head boundary.
                let anchors = nodes[i]["anchors"].as_array_mut().unwrap();
                let a = rows.iter().position(|&row| std::ptr::eq(row,r)).unwrap_or_else(|| {
                    anchors.push(json!({"kind":"call","show":r.excerpt,"line":r.line,"source":r.source,"side":self.index.scopes[*scope].side}));
                    anchors.len()-1
                });
                edges.push(json!({"from":nodes[i]["id"],"to":nodes[j]["id"],"kind":"call","label":nodes[j]["title"],"fromAnchor":a}));
                if let Some(ret) = selected[j].1.iter().position(|row| row.kind == "return") {
                    edges.push(json!({"from":nodes[j]["id"],"to":nodes[i]["id"],"kind":"return","label":nodes[j]["anchors"][ret]["show"],"fromAnchor":ret}));
                }
                children[i].push(j);
            }
        }
        if edges.is_empty() {
            if let Some((a, b)) = self.calls.iter().find(|&&(a, b)| {
                [a, b].iter().any(|&n| {
                    let s = &self.index.scopes[self.scopes[n]];
                    files.contains(s.file.as_str()) && s.rows.iter().any(|r| r.changed)
                })
            }) {
                return Err(format!("Choose a verified caller and callee, e.g. functions {a} and {b}, plus the changed statement. Do not replace the path with isolated boxes."));
            }
        }
        for (node, (column, depth)) in nodes.iter_mut().zip(call_grid(&children)) {
            node["sequence"] = json!(column);
            node["depth"] = json!(depth);
        }
        let mut connected = HashSet::from([0]);
        loop {
            let count = connected.len();
            for edge in &edges {
                let a = nodes.iter().position(|n| n["id"] == edge["from"]).unwrap();
                let b = nodes.iter().position(|n| n["id"] == edge["to"]).unwrap();
                if connected.contains(&a) || connected.contains(&b) {
                    connected.extend([a, b]);
                }
            }
            if connected.len() == count {
                break;
            }
        }
        let description = if connected.len() < nodes.len() {
            format!("{description} Boxes without a connecting arrow have source evidence, but no call between them was verified.")
        } else {
            description.to_owned()
        };
        Ok(
            json!({"title":title,"description":description,"steps":steps,"graph":{"nodes":nodes,"edges":edges}}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn trace_requires_changed_evidence_in_each_available_runtime_focus_file() {
        let scope = |file: &str, name: String| Scope {
            file: file.into(),
            side: "head",
            name,
            rows: vec![Row {
                line: 1,
                source: "return result".into(),
                excerpt: "return result".into(),
                kind: "return",
                changed: true,
                target: None,
            }],
        };
        // One large file must not crowd the second entry point out of the packet.
        let mut scopes: Vec<_> = (0..30)
            .map(|i| scope("large.ts", format!("helper{i}")))
            .collect();
        let mut transmit = scope("invoice.ts", "transmit".into());
        for line in 2..=4 {
            transmit.rows.push(Row {
                line,
                ..transmit.rows[0].clone()
            });
        }
        scopes.push(transmit);
        let index = Index {
            scopes,
            ..Index::default()
        };
        let files = HashSet::from(["large.ts", "invoice.ts", "translations.json"]);
        let packet = index.packet(&files).unwrap();
        let box_for = |function: usize, row: usize| json!({"function":function,"title":"Act","summary":"Return a result.","rows":[{"row":row,"show":"Return result"}]});
        let id_for = |file: &str| {
            packet
                .functions
                .iter()
                .position(|f| f["file"] == file)
                .unwrap()
        };
        let first = id_for("large.ts");
        let second = id_for("invoice.ts");
        let draft =
            |boxes: Value| packet.diagram(json!({"boxes":boxes}), "Journey", "Result", &files);
        let missing = draft(json!([box_for(first, 0)])).unwrap_err();
        assert!(
            missing.contains("invoice.ts")
                && missing.contains(&format!("function {second}, row 0"))
        );
        assert!(!missing.contains("translations.json"));
        // Rows are local to the explicit function. A cross-function index
        // cannot spill into statements from the next function.
        let error = draft(json!([box_for(first, 1)])).unwrap_err();
        assert!(error.contains("row numbers 0 through 0") && error.contains("helper0"));
        let error = draft(json!([box_for(second, 0), box_for(second, 0)])).unwrap_err();
        assert!(error.contains("transmit") && error.contains("from box 1"));
        let mut complete = box_for(second, 0);
        complete["rows"] = json!((0..4)
            .map(|row| json!({"row":row,"show":format!("Action {row}")}))
            .collect::<Vec<_>>());
        let group = draft(json!([box_for(first, 0), complete])).unwrap();
        assert_eq!(
            group["graph"]["nodes"][1]["anchors"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        assert!(group["graph"]["edges"].as_array().unwrap().is_empty());
    }

    #[test]
    fn places_callers_above_callees_without_breaking_cycles_or_shared_calls() {
        assert_eq!(
            call_grid(&[vec![], vec![2, 0], vec![0], vec![]]),
            [(0, 2), (0, 0), (0, 1), (1, 0)]
        );
        assert_eq!(call_grid(&[vec![1], vec![0]]), [(0, 0), (0, 1)]);
    }

    #[test]
    fn deferred_callbacks_own_their_statements_and_lookalike_packages_do_not_bind() {
        let m = syntax::parse("caller.ts","function persist() { return 1 }\nexport function register() { later(() => persist()); }").unwrap();
        let register = m.functions.iter().find(|f| f.name == "register").unwrap();
        assert!(register
            .rows
            .iter()
            .all(|r| r.target.is_none() && r.kind != "return"));
        assert!(m.functions.iter().any(|f| f.name.ends_with("callback")
            && f.rows
                .iter()
                .any(|r| matches!(r.target, Some(Target::Local(0))))));
        let resolver = Resolver {
            tree: BTreeSet::from(["pkg/index.ts".into()]),
            packages: HashMap::from([("pkg".into(), Some("pkg/index.ts".into()))]),
            workspace_imports: HashMap::from([
                ("app".into(), HashSet::from(["pkg".into()])),
                ("vendor".into(), HashSet::new()),
            ]),
        };
        assert_eq!(
            resolver.module("app/lib/a.ts", "pkg").as_deref(),
            Some("pkg/index.ts")
        );
        assert!(resolver.module("vendor/lib/a.ts", "pkg").is_none());
        assert!(resolver.module("app/a.ts", "pkg-other").is_none());
    }

    #[test]
    fn traces_bound_calls_not_names_from_both_pinned_revisions() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = Clone {
            root: tmp.path().into(),
            cancel: None,
        };
        repo.git(&["init", "-q"]).unwrap();
        let write = |name: &str, s: &str| fs::write(tmp.path().join(name), s).unwrap();
        let commit = || {
            repo.git(&["add", "-A"]).unwrap();
            repo.git(&[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "fixture",
            ])
            .unwrap();
            repo.resolve("HEAD").unwrap()
        };
        write(
            "worker.ts",
            "export function save() {\n  return 'before';\n}\n",
        );
        write(
            "old.ts",
            "export function retire() {\n  return 'retired';\n}\n",
        );
        write("api.ts","import { save as persist } from './barrel';\nexport function submit() {\n  return persist();\n}\nexport function shadow(persist: Function) {\n  return persist();\n}\nexport function refOnly() { return persist }\n");
        write("barrel.ts", "export { save } from './worker';\n");
        let merge = commit();
        write(
            "worker.ts",
            "export function save() {\n  return 'after';\n}\n",
        );
        fs::remove_file(tmp.path().join("old.ts")).unwrap();
        let head = commit();
        let review = Review {
            base: merge.clone(),
            files: super::super::comparison_patches(&merge, &head, |a| repo.git(a), |_, _, _| {})
                .unwrap(),
            merge,
            head,
            scope: "test".into(),
        };
        write("worker.ts", "// dirty working tree, not evidence");
        let index = Index::build(&repo, &review).unwrap();
        let files = HashSet::from(["worker.ts"]);
        let packet = index.packet(&files).unwrap();
        let statement = |name: &str| {
            let function = packet
                .functions
                .iter()
                .position(|f| f["name"] == name && f["side"] == "head")
                .unwrap();
            let row = packet.rows[function]
                .iter()
                .position(|r| r.target.is_some() || r.kind == "return")
                .unwrap();
            (function, row)
        };
        let boxes = |a: (usize, usize), b: (usize, usize)| {
            json!({"boxes":[
                {"function":a.0,"title":"Submit","summary":"Submit the operation.","rows":[{"row":a.1,"show":"Save it"}]},
                {"function":b.0,"title":"Save","summary":"Return the changed result.","rows":[{"row":b.1,"show":"Return after"}]}
            ]})
        };
        let (a, b) = (statement("submit"), statement("save"));
        let g = packet
            .diagram(boxes(a, b), "Submit", "The result changes.", &files)
            .unwrap();
        let graph = &g["graph"];
        assert_eq!(graph["edges"][0]["kind"], "call");
        assert_eq!(graph["edges"][1]["kind"], "return");
        assert_eq!(graph["nodes"][1]["anchors"][0]["line"], 2);
        assert_eq!(
            graph["nodes"][1]["anchors"][0]["source"],
            "  return 'after';"
        );
        assert!(!packet
            .functions
            .iter()
            .any(|f| f["name"] == "shadow" || f["name"] == "refOnly"));
        assert!(packet
            .diagram(boxes(a, (b.0, usize::MAX)), "Bad", "Bad", &files)
            .is_err());
        let removed = index.packet(&HashSet::from(["old.ts"])).unwrap();
        assert!(removed
            .functions
            .iter()
            .any(|f| f["side"] == "base" && f["name"] == "retire"));
        assert!(!removed.functions.iter().any(|f| f["side"] == "head"));
    }
}
