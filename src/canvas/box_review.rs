use super::{
    behavior_inspector::BehaviorInspector,
    progress::fingerprint,
    review_flow::{Graph, GraphNode},
    FilePatch, PatchText,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
mod identity;

pub(super) struct BoxReview {
    pub key: String,
    /// Stable operation, independent of display names, coordinates or the PR head.
    pub operation: String,
    /// Flow entry and caller context for distinguishing repeated operations.
    pub occurrence: String,
    pub signature: Option<String>,
    pub source: Option<String>,
    pub file: Option<usize>,
    /// Sorted, distinct changed diff rows represented by the box's own steps.
    pub rows: Vec<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::model::patch_text;
    use serde_json::json;

    #[test]
    fn flow_identity_distinguishes_equal_titles_and_changed_call_edges() {
        let node = json!({
            "id":"a", "title":"First", "layer":"UI", "file":"a", "sequence":0,
            "depth":0, "anchors":[{"kind":"call","line":3,"show":"Start"}]
        });
        let mut other = node.clone();
        other["id"] = json!("b");
        let mut graph: Graph = serde_json::from_value(json!({
            "nodes":[node,other],
            "edges":[{"from":"a","to":"b","kind":"call","label":"Invoke"}]
        }))
        .unwrap();
        let first = BoxReview::flow_key("Submit", 0, &graph);
        assert_ne!(BoxReview::flow_key("Submit", 1, &graph), first);
        graph.nodes.reverse();
        assert_eq!(BoxReview::flow_key("Submit", 0, &graph), first);
        graph.edges[0].label = "Retry".into();
        assert_ne!(BoxReview::flow_key("Submit", 0, &graph), first);
    }

    #[test]
    fn a_box_covers_its_changed_steps_only_once_and_tracks_their_identity() {
        let file = FilePatch {
            path: "app".into(),
            old_path: "app".into(),
            status: "M".into(),
            patch: "@@ -1 +1 @@\n-before\n+after\n@@ -40 +40 @@\n-late\n+later\n".into(),
            file_commit: None,
        };
        let related = FilePatch {
            path: "test".into(),
            old_path: "test".into(),
            ..file.clone()
        };
        let files = vec![file, related];
        let patches = files
            .iter()
            .map(|f| patch_text(&f.patch))
            .collect::<Vec<_>>();
        let paths = HashMap::from([("app".into(), 0), ("test".into(), 1)]);
        let anchor = json!({"kind":"call", "show":"New operation", "line":1,
            "related":[{"file":"test", "line":1, "label":"Checks the operation"}]});
        let mut node: GraphNode = serde_json::from_value(json!({
            "id":"act", "title":"Act", "layer":"UI", "file":"app", "sequence":1, "depth":0,
            "anchors":[anchor,anchor,{"kind":"return", "show":"Unchanged context", "line":82}]
        }))
        .unwrap();
        let build =
            |title: &str, node: &GraphNode| BoxReview::new(title, node, &files, &patches, &paths);
        let original = build("Connect", &node);
        assert_eq!(original.file, Some(0));
        assert_eq!(original.rows, vec![0, 1]);
        assert_ne!(original.key, build("Reconnect", &node).key);
        node.anchors[0].show.push('!');
        assert_ne!(original.key, build("Connect", &node).key);
        node.file = "unchanged".into();
        let context = build("Connect", &node);
        assert!(context.file.is_none() && context.rows.is_empty());
    }
}

impl BoxReview {
    pub(super) fn for_flows(
        graphs: &[Option<Graph>],
        titles: &[String],
        files: &[FilePatch],
        patches: &[PatchText],
        paths: &HashMap<String, usize>,
        merge: &str,
        head: &str,
    ) -> Vec<Vec<Self>> {
        let pinned = identity::load_sources(graphs, files, paths, merge, head);
        graphs
            .iter()
            .zip(titles)
            .enumerate()
            .map(|(index, (graph, title))| {
                let Some(graph) = graph else {
                    return Vec::new();
                };
                let key = Self::flow_key(title, index, graph);
                let mut boxes: Vec<_> = graph
                    .nodes
                    .iter()
                    .map(|node| Self::new(&key, node, files, patches, paths))
                    .collect();
                identity::identify(graph, &mut boxes, &pinned, files, patches, merge, head);
                boxes
            })
            .collect()
    }

    /// Distinguish same-titled diagrams and imported variants with different
    /// connections between the same operations. Node and edge array order
    /// do not change which graph is being reviewed.
    pub fn flow_key(title: &str, group: usize, graph: &Graph) -> String {
        let mut nodes: Vec<_> = graph
            .nodes
            .iter()
            .map(|n| (&n.id, &n.file, n.sequence, n.depth))
            .collect();
        nodes.sort_unstable();
        let mut edges: Vec<_> = graph
            .edges
            .iter()
            .map(|e| (&e.from, &e.to, &e.kind, &e.label))
            .collect();
        edges.sort_unstable();
        let bytes = serde_json::to_vec(&(title, group, nodes, edges))
            .expect("graph identity is primitive JSON data");
        format!("{:x}", Sha256::digest(bytes))
    }

    pub fn new(
        flow_key: &str,
        node: &GraphNode,
        files: &[FilePatch],
        patches: &[PatchText],
        paths: &HashMap<String, usize>,
    ) -> Self {
        let current = paths.get(&node.file).copied();
        let file = current.or_else(|| {
            node.anchors
                .iter()
                .any(|a| a.side == "base")
                .then(|| files.iter().position(|f| f.old_path == node.file))
                .flatten()
        });
        let mut rows = Vec::new();
        if let Some(i) = file {
            let patch = &patches[i];
            for a in &node.anchors {
                if current.is_none() && a.side != "base" {
                    continue;
                }
                if let Some(range) = BehaviorInspector::anchor_rows(patch, a.line, a.side == "base")
                {
                    let changed = patch.review_rows();
                    let start = changed.partition_point(|&r| r < range.start);
                    let end = changed.partition_point(|&r| r < range.end);
                    rows.extend_from_slice(&changed[start..end]);
                }
            }
        }
        rows.sort_unstable();
        rows.dedup();
        // Sign authored content as well as the code it represents. An imported
        // diagram can reuse node IDs for a different review of the same commit.
        let anchors: Vec<_> = node
            .anchors
            .iter()
            .map(|a| {
                let evidence: Vec<_> = a
                    .related
                    .iter()
                    .map(|r| (&r.file, &r.label, r.line, &r.side, &r.source))
                    .collect();
                (&a.kind, &a.show, a.line, &a.side, &a.source, evidence)
            })
            .collect();
        let revision = file.map(|i| (fingerprint(&files[i]), &files[i].file_commit));
        let identity = (
            flow_key,
            &node.id,
            &node.title,
            &node.summary,
            &node.layer,
            &node.file,
            anchors,
            revision,
            &rows,
        );
        let bytes = serde_json::to_vec(&identity).expect("box identity is primitive JSON data");
        let key = format!("{:x}", Sha256::digest(bytes));
        Self {
            key,
            file,
            rows,
            operation: String::new(),
            occurrence: String::new(),
            signature: None,
            source: None,
        }
    }
}
