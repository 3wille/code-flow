use super::Graph;
use std::collections::HashMap;

/// Locations are (flow, sequence column, call depth, node index). The authored
/// node array need not be in the order the reviewer reads the diagram.
pub(super) fn next_changed_box(
    mut locations: Vec<(usize, usize, usize, usize)>,
    current: Option<(usize, usize)>,
) -> Option<(usize, usize)> {
    locations.sort_unstable();
    let next = current
        .and_then(|location| {
            locations
                .iter()
                .position(|&(group, _, _, node)| (group, node) == location)
        })
        .map_or(0, |index| index + 1);
    let &(group, _, _, node) = locations.get(next).or_else(|| locations.first())?;
    Some((group, node))
}

#[derive(Default, Clone)]
struct Links {
    left: Option<usize>,
    right: Option<usize>,
    caller: Option<usize>,
    called: Option<usize>,
    // Forward links only. Returning a result does not make the callee a caller.
    calls: Vec<usize>,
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
            if matches!(edge.kind.as_str(), "call" | "handoff")
                && a != b
                && !links[a].calls.contains(&b)
            {
                links[a].calls.push(b);
            }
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

    pub fn pending_callee(
        &self,
        caller: usize,
        approved: bool,
        pending: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        if !approved {
            return None;
        }
        self.links
            .get(caller)?
            .calls
            .iter()
            .copied()
            .find(|&i| pending(i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn changed_box_queue_follows_the_drawing_and_crosses_flow_boundaries() {
        let pending = vec![(1, 0, 0, 0), (0, 1, 0, 0), (0, 0, 2, 1), (0, 0, 0, 2)];
        assert_eq!(next_changed_box(pending.clone(), None), Some((0, 2)));
        assert_eq!(
            next_changed_box(pending.clone(), Some((0, 2))),
            Some((0, 1))
        );
        assert_eq!(
            next_changed_box(pending.clone(), Some((0, 0))),
            Some((1, 0))
        );
        assert_eq!(next_changed_box(pending, Some((1, 0))), Some((0, 2)));
        assert_eq!(
            next_changed_box(vec![(1, 3, 1, 4)], Some((0, 2))),
            Some((1, 4))
        );
        assert_eq!(next_changed_box(Vec::new(), None), None);
    }

    #[test]
    fn caller_hint_follows_only_pending_direct_calls_and_handoffs() {
        let ids = ["entry", "first", "handoff", "deeper", "sequenced"];
        let edges = [
            ["call", "entry", "first"],
            ["handoff", "entry", "handoff"],
            ["return", "first", "entry"],
            ["response", "handoff", "entry"],
            ["call", "first", "deeper"],
            ["sequence", "entry", "sequenced"],
        ];
        let graph: Graph = serde_json::from_value(json!({
            "nodes": ids.map(|id| json!({"id":id, "title":id, "layer":"", "file":"f",
                "sequence":0, "depth":0, "anchors":[]})),
            "edges": edges.map(|[kind, from, to]| json!({"kind":kind, "from":from, "to":to, "label":""}))
        }))
        .unwrap();
        let nav = BoxNavigation::new(&graph);
        let mut pending = [false, true, true, true, true];
        assert_eq!(nav.pending_callee(0, false, |i| pending[i]), None);
        assert_eq!(nav.pending_callee(0, true, |i| pending[i]), Some(1));
        pending[1] = false;
        assert_eq!(nav.pending_callee(0, true, |i| pending[i]), Some(2));
        pending[2] = false;
        assert_eq!(nav.pending_callee(0, true, |i| pending[i]), None);
        assert_eq!(nav.pending_callee(1, true, |i| pending[i]), Some(3));
        assert_eq!(nav.pending_callee(1, true, |i| i == 0), None);
        assert_eq!(nav.pending_callee(2, true, |i| i == 0), None);
    }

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
