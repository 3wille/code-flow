use super::Graph;
use std::collections::HashMap;

#[derive(Default, Clone)]
struct Links {
    left: Option<usize>,
    right: Option<usize>,
    caller: Option<usize>,
    called: Option<usize>,
}

#[derive(Default)]
pub(super) struct BoxNavigation {
    links: Vec<Links>,
    pub first: Option<usize>,
}

impl BoxNavigation {
    pub fn new(graph: &Graph) -> Self {
        let nodes = &graph.nodes;
        let ids: HashMap<_, _> = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.as_str(), i))
            .collect();
        let mut links = vec![Links::default(); nodes.len()];
        // Return-only edges in older diagrams identify the same caller as the
        // corresponding call. If a callee is shared, prefer the closest caller.
        for edge in &graph.edges {
            let (a, b) = (ids[edge.from.as_str()], ids[edge.to.as_str()]);
            let (parent, child) = match edge.kind.as_str() {
                "call" => (a, b),
                "return" => (b, a),
                _ => continue,
            };
            if nodes[parent].depth >= nodes[child].depth {
                continue;
            }
            let distance = |p: usize| {
                (
                    nodes[child].depth - nodes[p].depth,
                    nodes[p].sequence.abs_diff(nodes[child].sequence),
                    nodes[p].sequence,
                )
            };
            if links[child]
                .caller
                .is_none_or(|p| distance(parent) < distance(p))
            {
                links[child].caller = Some(parent);
            }
        }
        // Each sibling band can be traversed end-to-end. Top-level boxes and
        // unconnected components share a band, so the keyboard can reach both.
        let mut siblings: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
        for (i, link) in links.iter().enumerate() {
            siblings.entry(link.caller).or_default().push(i);
        }
        let mut first = None;
        for (parent, mut band) in siblings {
            band.sort_by_key(|&i| (nodes[i].depth, nodes[i].sequence));
            if let Some(parent) = parent {
                links[parent].called = band.first().copied()
            } else {
                first = band.first().copied()
            }
            for pair in band.windows(2) {
                links[pair[0]].right = Some(pair[1]);
                links[pair[1]].left = Some(pair[0]);
            }
        }
        // A handoff can leave a call stack horizontally, as when a browser
        // helper invokes an endpoint in the next top-level column.
        for edge in &graph.edges {
            if !matches!(edge.kind.as_str(), "handoff" | "response" | "sequence") {
                continue;
            }
            let (a, b) = (ids[edge.from.as_str()], ids[edge.to.as_str()]);
            if nodes[a].sequence == nodes[b].sequence {
                continue;
            }
            let (left, right) = if nodes[a].sequence < nodes[b].sequence {
                (a, b)
            } else {
                (b, a)
            };
            links[left].right.get_or_insert(right);
            links[right].left.get_or_insert(left);
        }
        Self { links, first }
    }

    pub fn neighbor(&self, current: usize, direction: &str) -> Option<usize> {
        let link = self.links.get(current)?;
        match direction {
            "left" => link.left,
            "right" => link.right,
            "up" => link.caller,
            "down" => link.called,
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn walk_calls_siblings_and_a_cross_stack_handoff_in_the_drawn_order() {
        let nodes = [
            ("replace", 3, 2),
            ("ui", 0, 0),
            ("rpc", 0, 1),
            ("api", 2, 0),
            ("choose", 2, 1),
            ("lookup", 0, 2),
            ("resume", 1, 2),
            ("nested", 4, 3),
            ("another entry", 6, 0),
        ];
        let edges = [
            ("call", "ui", "rpc"),
            ("handoff", "rpc", "api"),
            ("response", "api", "rpc"),
            ("call", "api", "choose"),
            ("call", "choose", "replace"),
            ("call", "choose", "resume"),
            ("return", "lookup", "choose"),
            ("call", "replace", "nested"),
        ];
        let graph: Graph = serde_json::from_value(json!({
            "nodes": nodes.map(|(id,sequence,depth)| json!({"id":id,"title":id,"file":"f","layer":"",
                "sequence":sequence,"depth":depth,"anchors":[]})),
            "edges": edges.map(|(kind,from,to)| json!({"from":from,"to":to,"label":"","kind":kind}))
        })).unwrap();
        let nav = BoxNavigation::new(&graph);
        assert_eq!(nav.first, Some(1));
        assert_eq!(nav.neighbor(1, "up"), None);
        let mut here = nav.first.unwrap();
        for (direction, expected) in [
            ("down", 2),
            ("right", 3),
            ("down", 4),
            ("down", 5),
            ("right", 6),
            ("right", 0),
            ("down", 7),
            ("up", 0),
            ("left", 6),
            ("up", 4),
            ("up", 3),
            ("right", 8),
        ] {
            here = nav.neighbor(here, direction).unwrap();
            assert_eq!(here, expected);
        }
        assert_eq!(nav.neighbor(here, "right"), None);
    }
}
