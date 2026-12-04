use super::{
    box_review::{BoxReview, Documents},
    Canvas, FilePatch, PatchText,
};
use gtk::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

pub(super) fn legend() -> gtk::Box {
    let key = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    for (label, tip) in [
        ("Call", "The caller invokes the method at the arrowhead."),
        (
            "Return",
            "The called method sends a result or error back to the caller.",
        ),
        (
            "Selected file",
            "The outlined file is the current selection.",
        ),
    ] {
        let entry = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let sample = gtk::DrawingArea::new();
        sample.set_size_request(24, 16);
        sample.set_valign(gtk::Align::Center);
        sample.connect_draw(move |widget, ctx| {
            let returning = label == "Return";
            let color = crate::theme::color(widget, if returning { "muted" } else { "accent" });
            ctx.set_source_rgba(color.red(), color.green(), color.blue(), 1.0);
            ctx.set_line_width(2.0);
            if label == "Selected file" {
                ctx.rectangle(4.0, 3.0, 16.0, 10.0);
                let _ = ctx.stroke();
            } else {
                if returning {
                    ctx.translate(24.0, 0.0);
                    ctx.scale(-1.0, 1.0);
                    ctx.set_dash(&[4.0, 3.0], 0.0);
                }
                ctx.move_to(1.0, 8.0);
                ctx.line_to(18.0, 8.0);
                let _ = ctx.stroke();
                ctx.move_to(16.0, 4.0);
                ctx.line_to(23.0, 8.0);
                ctx.line_to(16.0, 12.0);
                ctx.close_path();
                let _ = ctx.fill();
            }
            glib::Propagation::Proceed
        });
        entry.pack_start(&sample, false, false, 0);
        entry.pack_start(&gtk::Label::new(Some(label)), false, false, 0);
        entry.set_tooltip_text(Some(tip));
        key.pack_start(&entry, false, false, 0);
    }
    key.show_all();
    key.set_no_show_all(true);
    key
}

#[derive(Deserialize)]
struct Bundle {
    format: String,
    merge: String,
    head: String,
    flows: Vec<Flow>,
    author: Option<serde_json::Value>,
    #[serde(default)]
    file_roles: Vec<FileRole>,
}

#[derive(Deserialize)]
struct FileRole {
    path: String,
    why: String,
}

#[derive(Deserialize)]
struct Flow {
    title: String,
    description: Option<String>,
    steps: Vec<Step>,
    graph: Option<Graph>,
}

#[derive(Deserialize)]
struct Step {
    purpose: String,
    node: Option<String>,
    sequence: Option<usize>,
    depth: Option<usize>,
    parent: Option<usize>,
    call_label: Option<String>,
    return_label: Option<String>,
    files: Vec<String>,
    #[serde(default)]
    references: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(super) struct Graph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(super) struct GraphNode {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    pub layer: String,
    pub file: String,
    pub sequence: usize,
    pub depth: usize,
    pub anchors: Vec<GraphAnchor>,
}

fn head_side() -> String {
    "head".into()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(super) struct GraphAnchor {
    pub kind: String,
    pub show: String,
    pub line: usize,
    #[serde(default = "head_side")]
    pub side: String,
    pub source: Option<String>,
    #[serde(default)]
    pub related: Vec<GraphRelated>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(super) struct GraphRelated {
    pub file: String,
    pub label: String,
    pub line: Option<usize>,
    pub source: Option<String>,
    #[serde(default = "head_side")]
    pub side: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(super) struct GraphEdge {
    pub from: String,
    pub to: String,
    pub kind: String,
    pub label: String,
    /// Index within the source node's authored statements. Older diagrams
    /// specify only a node-to-node connection.
    #[serde(rename = "fromAnchor")]
    pub from_anchor: Option<usize>,
}

impl Graph {
    pub(super) fn chat_diagram(&self, focused: Option<&str>) -> (Option<Value>, bool) {
        const MAX_DIAGRAM_BYTES: usize = 60_000;
        let fits =
            |map: &Value| serde_json::to_vec(map).is_ok_and(|data| data.len() <= MAX_DIAGRAM_BYTES);
        let full = json!(self);
        if fits(&full) {
            return (Some(full), false);
        }

        // Keep the focused box and its direct connections together on large maps.
        let mut nearby = HashSet::new();
        if let Some(id) = focused {
            nearby.insert(id);
            for edge in &self.edges {
                if edge.from == id {
                    nearby.insert(edge.to.as_str());
                } else if edge.to == id {
                    nearby.insert(edge.from.as_str());
                }
            }
        }
        let nodes: Vec<_> = self
            .nodes
            .iter()
            .filter(|n| nearby.contains(n.id.as_str()))
            .collect();
        let edges: Vec<_> = self
            .edges
            .iter()
            .filter(|e| nearby.contains(e.from.as_str()) && nearby.contains(e.to.as_str()))
            .collect();
        if nodes.is_empty() {
            return (None, true);
        }
        let local = json!({"nodes": nodes, "edges": edges});
        (fits(&local).then_some(local), true)
    }

    // Before summaries lived on the nodes, a linked review step could carry
    // the same prose in "method · purpose". Never borrow it from a different
    // use of the same source file.
    fn restore_summaries(&mut self, steps: &[Step]) {
        for node in &mut self.nodes {
            let distinct = |s: &&str| {
                !s.is_empty()
                    && !s.eq_ignore_ascii_case(&node.title)
                    && !s.eq_ignore_ascii_case(&node.id)
            };
            let authored = Some(node.summary.trim()).filter(distinct);
            let purpose = steps
                .iter()
                .filter(|step| step.node.as_ref() == Some(&node.id))
                .map(|step| step.purpose.trim())
                .filter(|p| !p.contains(" · ") || p.matches(" · ").count() == 1)
                .map(|p| {
                    p.split_once(" · ")
                        .map_or(p, |(_, explanation)| explanation.trim())
                })
                .find(|p| {
                    distinct(p)
                        && p.contains(char::is_whitespace)
                        && !node.anchors.iter().any(|a| a.show.trim() == *p)
                });
            // Some earlier diagrams contain only source snippets. Use prose
            // from an authored anchor when available; raw code stays in its row.
            let fallback = node
                .anchors
                .iter()
                .filter(|a| {
                    a.source
                        .as_deref()
                        .is_none_or(|source| source.trim() != a.show.trim())
                })
                .map(|a| a.show.trim())
                .find(distinct);
            if let Some(sentence) = authored.or(purpose).or(fallback) {
                let mut sentence = sentence.to_owned();
                if !sentence.ends_with(['.', '!', '?', '…', '。', '！', '？']) {
                    sentence.push('.');
                }
                node.summary = sentence;
            } else {
                node.summary.clear();
            }
        }
    }

    fn validate(&self, steps: &[Step], paths: &HashMap<String, usize>) -> Result<(), String> {
        let mut anchor_counts = HashMap::new();
        let mut cells = HashSet::new();
        if self.nodes.is_empty() {
            return Err("Flow graph has no behavior nodes".into());
        }
        for node in &self.nodes {
            if node.id.trim().is_empty()
                || node.title.trim().is_empty()
                || node.file.trim().is_empty()
                || anchor_counts.insert(&node.id, node.anchors.len()).is_some()
                || !cells.insert((node.sequence, node.depth))
                || node.anchors.is_empty()
            {
                return Err(format!("Invalid or repeated behavior node: {}", node.id));
            }
            for row in &node.anchors {
                if row.line == 0
                    || row.show.trim().is_empty()
                    || row.kind.trim().is_empty()
                    || !matches!(row.side.as_str(), "head" | "base")
                {
                    return Err(format!("Invalid source anchor in {}", node.id));
                }
                for link in &row.related {
                    if !paths.contains_key(&link.file)
                        || link.label.trim().is_empty()
                        || link.line == Some(0)
                        || !matches!(link.side.as_str(), "head" | "base")
                    {
                        return Err(format!("Invalid related change: {}", link.file));
                    }
                }
            }
        }
        for edge in &self.edges {
            if !anchor_counts.contains_key(&edge.from)
                || !anchor_counts.contains_key(&edge.to)
                || !matches!(
                    edge.kind.as_str(),
                    "call" | "return" | "handoff" | "response" | "sequence"
                )
            {
                return Err(format!(
                    "Invalid flow connection: {} → {}",
                    edge.from, edge.to
                ));
            }
            if let Some(row) = edge.from_anchor {
                if row >= anchor_counts[&edge.from] {
                    return Err(format!(
                        "Unknown source anchor {row} on connection {} → {}",
                        edge.from, edge.to
                    ));
                }
            }
        }
        for node in steps.iter().filter_map(|step| step.node.as_ref()) {
            if !anchor_counts.contains_key(node) {
                return Err(format!("Unknown behavior node for review files: {node}"));
            }
        }
        Ok(())
    }
}

fn flow_grid(steps: &[Step]) -> Result<Vec<(usize, usize)>, String> {
    if steps
        .iter()
        .all(|s| s.depth.is_none() && s.sequence.is_none() && s.parent.is_none())
    {
        // Previous authored reviews and generic rules carry only their review order.
        return Ok((0..steps.len()).map(|index| (index, 0)).collect());
    }
    let mut occupied = HashSet::new();
    let mut cells = Vec::with_capacity(steps.len());
    for step in steps {
        let cell = step
            .sequence
            .zip(step.depth)
            .ok_or("Missing sequence or depth in review step")?;
        match (cell.1, step.parent) {
            (0, None) => (),
            (d, Some(p))
                if d.checked_sub(1).is_some_and(|expected| {
                    steps
                        .get(p)
                        .is_some_and(|caller| caller.depth == Some(expected))
                }) => {}
            _ => return Err(format!("Invalid caller for review step '{}'", step.purpose)),
        }
        if !occupied.insert(cell) {
            return Err(format!(
                "Multiple review steps at sequence {}, depth {}",
                cell.0, cell.1
            ));
        }
        cells.push(cell);
    }
    Ok(cells)
}

/// Source lines not already displayed in a group's diff, keyed by the authored path and side.
pub(super) type PinnedContext = HashMap<(String, bool), BTreeMap<usize, String>>;

pub(super) struct ReviewFlow {
    pub changes: super::flow_changes::ChangeIndex,
    pub context: Vec<PinnedContext>,
    pub titles: Vec<String>,
    pub descriptions: Vec<Option<String>>,
    pub file_roles: HashMap<String, String>,
    pub graphs: Vec<Option<Graph>>,
    pub box_reviews: Vec<Vec<BoxReview>>,
    pub step_nodes: Vec<Vec<Option<String>>>,
    pub grid: Vec<Vec<(usize, usize)>>,
    pub parents: Vec<Vec<Option<usize>>>,
    pub call_labels: Vec<Vec<Option<String>>>,
    pub return_labels: Vec<Vec<Option<String>>>,
    pub author: Option<String>,
    pub links: Vec<Vec<(String, String)>>,
    pub steps: Vec<Vec<String>>,
    // Indexed by the original diff card, including cards hidden by filters.
    pub positions: Vec<(usize, usize, usize)>,
}

impl ReviewFlow {
    pub(super) fn has_connections(&self) -> bool {
        self.graphs.iter().any(Option::is_some)
            || self.parents.iter().flatten().any(Option::is_some)
    }

    pub(super) fn load(
        bytes: &[u8],
        merge: &str,
        head: &str,
        paths: &HashMap<String, usize>,
        files: &[FilePatch],
        patches: &[PatchText],
    ) -> Result<Self, String> {
        let mut flow = Self::parse(bytes, merge, head, paths)?;
        let docs = Documents::load(&flow.graphs, files, paths, merge, head);
        flow.box_reviews = BoxReview::for_flows(&flow, &docs, files, patches, paths, merge, head);
        // Runtime translation links must not change previously saved box approvals.
        flow.changes =
            super::flow_changes::ChangeIndex::load(&mut flow, merge, head, paths, files, patches);
        for (group, graph) in flow.graphs.iter().enumerate() {
            if let Some(graph) = graph {
                flow.context[group] = docs.context(
                    graph,
                    &flow.changes.groups[group],
                    paths,
                    files,
                    merge,
                    head,
                );
            }
        }
        Ok(flow)
    }

    pub fn parse(
        bytes: &[u8],
        merge: &str,
        head: &str,
        paths: &HashMap<String, usize>,
    ) -> Result<Self, String> {
        let bundle: Bundle = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if bundle.format != "flowgen-pr-review-v1" {
            return Err("Expected a Flowgen PR review export".into());
        }
        if bundle.head != head || bundle.merge != merge {
            return Err("This flow was generated for a different PR comparison".into());
        }
        let mut positions = vec![None; paths.len()];
        let mut titles = Vec::new();
        let mut descriptions = Vec::new();
        let mut graphs = Vec::new();
        let mut step_nodes = Vec::new();
        let mut grid = Vec::new();
        let mut parents = Vec::new();
        let mut call_labels = Vec::new();
        let mut return_labels = Vec::new();
        let mut links = Vec::new();
        let mut steps = Vec::new();
        for (column, mut flow) in bundle.flows.into_iter().enumerate() {
            if flow.title.trim().is_empty() || (flow.steps.is_empty() && flow.graph.is_none()) {
                return Err("Missing flow title or steps".into());
            }
            titles.push(flow.title);
            descriptions.push(flow.description.filter(|text| !text.trim().is_empty()));
            if let Some(graph) = &mut flow.graph {
                graph.validate(&flow.steps, paths)?;
                graph.restore_summaries(&flow.steps);
            }
            graphs.push(flow.graph);
            step_nodes.push(flow.steps.iter().map(|s| s.node.clone()).collect());
            grid.push(flow_grid(&flow.steps)?);
            parents.push(flow.steps.iter().map(|s| s.parent).collect());
            let mut labels = Vec::new();
            let mut calls = Vec::new();
            let mut returns = Vec::new();
            let mut related = Vec::new();
            for (row, step) in flow.steps.into_iter().enumerate() {
                if step.purpose.trim().is_empty()
                    || (step.files.is_empty() && step.references.is_empty())
                {
                    return Err("Missing step purpose or files".into());
                }
                for path in step.references {
                    if !paths.contains_key(&path) {
                        return Err(format!("Unknown reference: {path}"));
                    }
                    related.push((step.purpose.clone(), path));
                }
                labels.push(step.purpose);
                calls.push(step.call_label);
                returns.push(step.return_label);
                for (order, path) in step.files.into_iter().enumerate() {
                    let index = *paths
                        .get(&path)
                        .ok_or_else(|| format!("Unknown changed file: {path}"))?;
                    if positions[index].replace((column, row, order)).is_some() {
                        return Err(format!("Repeated changed file: {path}"));
                    }
                }
            }
            steps.push(labels);
            call_labels.push(calls);
            return_labels.push(returns);
            links.push(related);
        }
        let positions = positions
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or("Flow omits changed files")?;
        if titles.is_empty() {
            return Err("No flows in export".into());
        }
        Ok(Self {
            changes: Default::default(),
            context: graphs.iter().map(|_| HashMap::new()).collect(),
            file_roles: bundle
                .file_roles
                .into_iter()
                .map(|r| (r.path, r.why))
                .collect(),
            author: bundle.author.map(|r| {
                if r["source"] == "flowgen" {
                    return format!(
                        "Flowgen diagram · {}",
                        head.chars().take(10).collect::<String>()
                    );
                }
                format!(
                    "Generated by Pi · {} · {} · {}",
                    r["model"].as_str().unwrap_or("unknown model"),
                    r["effort"].as_str().unwrap_or("default effort"),
                    head.chars().take(10).collect::<String>()
                )
            }),
            links,
            titles,
            descriptions,
            graphs,
            box_reviews: Vec::new(),
            step_nodes,
            grid,
            parents,
            call_labels,
            return_labels,
            steps,
            positions,
        })
    }
}

impl Canvas {
    pub(crate) fn validate_review(
        bytes: &[u8],
        review: &crate::backend::Review,
    ) -> Result<(), String> {
        let paths = review
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| (f.path.clone(), i))
            .collect();
        ReviewFlow::parse(bytes, &review.merge, &review.head, &paths).map(|_| ())
    }

    /// Older installations stored exact box keys. Rebuild that comparison's
    /// catalog from its saved diagram and Git objects before opening a newer head.
    pub fn restore_earlier_box_approvals(
        root: &std::path::Path,
        review: &crate::backend::Review,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<(), String> {
        let current = super::progress::Progress::open(&review.scope, &review.merge, &review.head)?;
        let Some((merge, head)) = current
            .uncatalogued_comparison()
            .map_err(|e| e.to_string())?
        else {
            return Ok(());
        };
        let Some(bundle) = crate::backend::authored::cached_comparison(&merge, &head)? else {
            return Ok(());
        };
        let files = crate::backend::historical_patches(root, &merge, &head, cancel)?;
        let paths = files
            .iter()
            .enumerate()
            .map(|(i, f)| (f.path.clone(), i))
            .collect();
        let patches = files
            .iter()
            .map(|f| super::patch_text(&f.patch))
            .collect::<Vec<_>>();
        let flow = ReviewFlow::load(&bundle, &merge, &head, &paths, &files, &patches)?;
        super::progress::Progress::open(&review.scope, &merge, &head)?
            .reconcile_boxes(&flow.box_reviews, &files)
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub(super) fn toggle_review_flow(
        self: &Rc<Self>,
        button: &gtk::Button,
        merge: &str,
        head: &str,
    ) {
        if self.flow.borrow().is_some() {
            self.flow.take();
            button.set_label("Import flow JSON");
            self.clear_selection();
            self.active.set(None);
            self.render();
            self.pan_to((0.0, 0.0));
            return;
        }
        let parent = self
            .widget
            .toplevel()
            .and_then(|w| w.downcast::<gtk::Window>().ok());
        let chooser = gtk::FileChooserDialog::with_buttons(
            Some("Open Flowgen PR review"),
            parent.as_ref(),
            gtk::FileChooserAction::Open,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Open", gtk::ResponseType::Ok),
            ],
        );
        let path = (chooser.run() == gtk::ResponseType::Ok)
            .then(|| chooser.filename())
            .flatten();
        chooser.close();
        if let Some(path) = path {
            match std::fs::read(path)
                .map_err(|e| e.to_string())
                .and_then(|bytes| {
                    ReviewFlow::load(&bytes, merge, head, &self.paths, &self.files, &self.patches)
                }) {
                Ok(flow) => {
                    self.flow.replace(Some(flow));
                    button.set_label("Back to folders");
                    self.clear_selection();
                    self.active.set(None);
                    self.render();
                    self.pan_to((0.0, 0.0));
                }
                Err(message) => {
                    let dialog = gtk::MessageDialog::new(
                        parent.as_ref(),
                        gtk::DialogFlags::MODAL,
                        gtk::MessageType::Error,
                        gtk::ButtonsType::Close,
                        &message,
                    );
                    dialog.run();
                    dialog.close();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_chat_diagram_keeps_the_focused_box_and_its_connections() {
        let box_node = |id: &str, summary: &str| {
            json!({"id":id,"title":id,"summary":summary,"layer":"App","file":"a.ts",
                "sequence":0,"depth":0,"anchors":[]})
        };
        let graph: Graph = serde_json::from_value(json!({
            "nodes": [box_node("focus", "Show the hint"), box_node("callee", ""), box_node("other", &"x".repeat(60_001))],
            "edges": [{"from":"focus","to":"callee","kind":"call","label":"Check eligibility"}],
        })).unwrap();
        let (map, truncated) = graph.chat_diagram(Some("focus"));
        assert!(truncated);
        let map = map.unwrap();
        assert_eq!(map["nodes"].as_array().unwrap().len(), 2);
        assert_eq!(map["nodes"][0]["summary"], "Show the hint");
        assert_eq!(map["edges"][0]["to"], "callee");
    }

    #[test]
    fn imports_source_coordinates_independent_of_step_array_order() {
        let step = |sequence, depth, parent: Option<usize>| {
            serde_json::from_value::<Step>(
            json!({"purpose":"Trace method","files":["x"],"sequence":sequence,"depth":depth,"parent":parent})
        ).unwrap()
        };
        assert_eq!(
            flow_grid(&[step(4, 1, Some(1)), step(2, 0, None)]).unwrap(),
            [(4, 1), (2, 0)]
        );
        assert!(flow_grid(&[step(0, 1, None)]).is_err());
        assert!(flow_grid(&[step(0, 0, None), step(0, 0, None)]).is_err());
        assert!(flow_grid(&[step(0, 0, None), step(1, 2, Some(0))]).is_err());
        let legacy: Step =
            serde_json::from_value(json!({"purpose":"Legacy","files":["x"]})).unwrap();
        assert_eq!(flow_grid(&[legacy]).unwrap(), [(0, 0)]);
    }
    #[test]
    fn import_associates_call_and_return_labels_with_the_child() {
        let paths = HashMap::from([("main".into(), 0), ("helper".into(), 1)]);
        let bundle = json!({"format":"flowgen-pr-review-v1","merge":"base","head":"tip",
        "flows":[{"title":"Connect","steps":[
            {"purpose":"main","files":["main"],"sequence":0,"depth":0},
            {"purpose":"helper","files":["helper"],"sequence":0,"depth":1,"parent":0,
             "call_label":"matching VAT","return_label":"account ID"}
        ]}]});
        let flow = ReviewFlow::parse(bundle.to_string().as_bytes(), "base", "tip", &paths).unwrap();
        assert_eq!(flow.call_labels[0], [None, Some("matching VAT".into())]);
        assert_eq!(flow.return_labels[0], [None, Some("account ID".into())]);
    }

    #[test]
    fn graph_keeps_rpc_round_trip_and_distinct_uses_of_one_file() {
        let paths = HashMap::from([("client.ts".into(), 0), ("client.spec.ts".into(), 1)]);
        let node = |id: &str, depth, file: &str, line| {
            json!({
                "id":id,"title":id,"layer":"Client","file":file,"sequence":0,"depth":depth,
                "anchors":[{"kind":"if","show":"Handle duplicate VAT","line":line,
                    "related":[{"file":"client.spec.ts","label":"Verifies the conflict"}]}]
            })
        };
        let mut bundle = json!({"format":"flowgen-pr-review-v1","merge":"base","head":"tip",
            "flows":[{"title":"Connect","steps":[{"purpose":"Connect","node":"UI","files":["client.ts","client.spec.ts"]}],
            "graph":{"nodes":[node("UI",0,"client.ts",36),node("RPC",1,"client.ts",58),node("API",2,"unchanged.ts",99)],
            "edges":[{"from":"RPC","to":"API","kind":"handoff","label":"connect RPC"},
                {"from":"API","to":"RPC","kind":"response","label":"connection or error"}]}}]});
        let parse = |j: &serde_json::Value| {
            ReviewFlow::parse(&serde_json::to_vec(j).unwrap(), "base", "tip", &paths)
        };
        let flow = parse(&bundle).unwrap();
        let graph = flow.graphs[0].as_ref().unwrap();
        assert_eq!(graph.nodes[1].anchors[0].line, 58);
        assert_eq!(graph.edges[1].to, "RPC");
        assert_eq!(flow.step_nodes[0][0].as_deref(), Some("UI"));
        bundle["flows"][0]["graph"]["edges"][0]["to"] = json!("missing");
        assert!(parse(&bundle).is_err());
        bundle["flows"][0]["graph"]["edges"] = json!([]);
        bundle["flows"][0]["graph"]["nodes"][0]["anchors"][0]["related"][0]["file"] =
            json!("missing");
        assert!(parse(&bundle).is_err());
    }

    #[test]
    fn calls_bind_to_the_authored_case_or_remain_box_level() {
        let node = |id, col, cases: &[&str]| {
            let anchors = cases
                .iter()
                .enumerate()
                .map(|(i, show)| json!({"kind":"if", "line": i + 1, "show": show}))
                .collect::<Vec<_>>();
            json!({"id":id,"title":id,"file":"shared.ts","layer":"Service","depth":0,
                "sequence":col,"anchors":anchors})
        };
        let mut json = json!({"nodes":[node("choose",0,&["Eligible","Already pending"]),
            node("claim",1,&["Claim request"]),node("resume",2,&["Resume request"])],
            "edges":[{"from":"choose","to":"claim","kind":"call","label":"pending","fromAnchor":1},
                     {"from":"choose","to":"resume","kind":"call","label":"pending","fromAnchor":1},
                     {"from":"choose","to":"resume","kind":"call","label":"Eligible"}]});
        let graph: Graph = serde_json::from_value(json.clone()).unwrap();
        graph.validate(&[], &HashMap::new()).unwrap();
        assert_eq!(
            graph
                .edges
                .iter()
                .map(|e| e.from_anchor)
                .collect::<Vec<_>>(),
            [Some(1), Some(1), None]
        );
        json["edges"][0]["fromAnchor"] = json!(2);
        let invalid: Graph = serde_json::from_value(json).unwrap();
        assert!(invalid
            .validate(&[], &HashMap::new())
            .unwrap_err()
            .contains("source anchor 2"));
    }

    #[test]
    fn shows_authored_and_legacy_purposes_for_their_own_behavior() {
        let node = |id, summary, show| {
            json!({"id":id,"title":id,"summary":summary,
            "file":"shared.ts","layer":"Service","depth":0,"sequence":0,
            "anchors":[{"kind":"return","line":2,"show":show,"source":"return result"}]})
        };
        let mut graph: Graph = serde_json::from_value(json!({"nodes":[
            node("Connect","Send the request and preserve its typed error.","Send the request"),
            node("Retry","Retry","Look up an account"),node("Confirm","","Finish the replacement"),
            node("Source","","return result")
        ],"edges":[]}))
        .unwrap();
        let steps = serde_json::from_value::<Vec<Step>>(json!([
            {"node":"Connect","purpose":"Earlier description","files":["shared.ts"]},
            {"node":"Retry","purpose":"retryAccount · Resume work with the existing account","files":["test.ts"]}
        ])).unwrap();
        graph.restore_summaries(&steps);
        let summaries: Vec<_> = graph.nodes.iter().map(|n| n.summary.as_str()).collect();
        assert_eq!(
            summaries,
            [
                "Send the request and preserve its typed error.",
                "Resume work with the existing account.",
                "Finish the replacement.",
                ""
            ]
        );
    }
    #[test]
    fn validates_snapshot_coverage_and_authored_order() {
        let paths = HashMap::from([("deleted".into(), 0), ("added".into(), 1)]);
        let parse = |head, files| {
            let b = json!({"format":"flowgen-pr-review-v1","merge":"base","head":head,
                "flows":[{"title":"Switch accounts","steps":[{"purpose":"Replace lookup","files":files}]}]});
            ReviewFlow::parse(b.to_string().as_bytes(), "base", "tip", &paths)
        };
        assert_eq!(
            parse("tip", vec!["added", "deleted"]).unwrap().positions,
            [(0, 0, 1), (0, 0, 0)]
        );
        for files in [vec!["added"], vec!["added", "added"], vec!["unknown"]] {
            assert!(parse("tip", files).is_err());
        }
        assert!(parse("old", vec!["added", "deleted"]).is_err());
    }
}
