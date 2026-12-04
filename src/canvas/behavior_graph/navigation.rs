use super::Graph;
use std::collections::{BTreeSet, HashMap};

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
    caller: Option<usize>,
    called: Option<usize>,
    // Forward links only. Returning a result does not make the callee a caller.
    calls: Vec<usize>,
}

#[derive(Default)]
pub(super) struct BoxNavigation {
    links: Vec<Links>,
    review_order: Vec<usize>,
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
        let mut connections = vec![Vec::new(); nodes.len()];
        // Return-only edges in older diagrams identify the same caller as the
        // corresponding call. If a callee is shared, prefer the closest caller.
        for edge in &graph.edges {
            let (a, b) = (ids[edge.from.as_str()], ids[edge.to.as_str()]);
            connections[a].push(b);
            connections[b].push(a);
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
        // The directional caller and sibling controls still use authored connections.
        let mut siblings: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
        for (i, link) in links.iter().enumerate() {
            siblings.entry(link.caller).or_default().push(i);
        }
        let mut first = None;
        for (parent, mut band) in siblings {
            band.sort_by_key(|&i| (nodes[i].depth, nodes[i].sequence, i));
            if let Some(parent) = parent {
                links[parent].called = band.first().copied()
            } else {
                first = band.first().copied()
            }
            for pair in band.windows(2) {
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
            links[right].left.get_or_insert(left);
        }
        let review_order = review_order(graph, &connections, first);
        Self {
            links,
            review_order,
            first,
        }
    }

    pub fn neighbor(&self, current: usize, direction: &str) -> Option<usize> {
        let link = self.links.get(current)?;
        match direction {
            "left" => link.left,
            "right" => self
                .review_order
                .windows(2)
                .find(|pair| pair[0] == current)
                .map(|pair| pair[1]),
            "up" => link.caller,
            "down" => link.called,
            _ => None,
        }
    }

    pub fn next_pending(
        &self,
        current: Option<usize>,
        pending: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        let start = current
            .and_then(|current| self.review_order.iter().position(|&i| i == current))
            .map_or(0, |index| index + 1);
        let (before, after) = self.review_order.split_at(start);
        after
            .iter()
            .chain(before)
            .copied()
            .find(|&node| pending(node))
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

fn review_order(graph: &Graph, connections: &[Vec<usize>], mut first: Option<usize>) -> Vec<usize> {
    let position = |index: usize| {
        let node = &graph.nodes[index];
        (node.sequence, node.depth, index)
    };
    let mut remaining: BTreeSet<_> = (0..graph.nodes.len()).map(position).collect();
    let mut order = Vec::with_capacity(remaining.len());
    // Finish the connected part of the graph before reaching unrelated cards.
    while let Some(start) = first
        .take()
        .or_else(|| remaining.first().map(|&(_, _, index)| index))
    {
        let mut component = BTreeSet::new();
        let mut pending = vec![start];
        while let Some(node) = pending.pop() {
            let position = position(node);
            if remaining.remove(&position) {
                component.insert(position);
                pending.extend(&connections[node]);
            }
        }

        let mut current = position(start);
        while component.remove(&current) {
            let (column, depth, index) = current;
            order.push(index);
            let Some(&next) = component.iter().min_by_key(|&&(x, y, _)| {
                if x == column && y > depth {
                    (0, y, x)
                } else if x > column && y <= depth {
                    (1, depth - y, x)
                } else if x > column {
                    (2, x, y)
                } else {
                    // A connection can point back into an earlier column.
                    (3, x, y)
                }
            }) else {
                break;
            };
            current = next;
        }
    }
    order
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
    fn keeps_call_and_left_navigation_with_the_new_review_order() {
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
        assert_eq!(nav.neighbor(1, "down"), Some(2));
        assert_eq!(nav.neighbor(3, "down"), Some(4));
        assert_eq!(nav.neighbor(4, "down"), Some(5));
        assert_eq!(nav.neighbor(7, "up"), Some(0));
        assert_eq!(nav.neighbor(0, "left"), Some(6));
        assert_eq!(nav.neighbor(6, "up"), Some(4));
        assert_eq!(nav.neighbor(4, "up"), Some(3));
        assert_eq!(nav.review_order, [1, 2, 5, 6, 0, 7, 3, 4, 8]);
    }

    #[test]
    fn next_goes_down_then_right_then_back_up_before_visiting_separate_cards() {
        let nodes = [
            ("aside bottom", 1, 4),
            ("shallower", 4, 1),
            ("entry", 0, 0),
            ("deep right", 2, 3),
            ("deep", 0, 3),
            ("aside top", 1, 0),
            ("middle", 0, 1),
            ("aside right", 6, 0),
            ("up one row", 3, 2),
        ];
        let edges = [
            ("call", "entry", "middle"),
            ("call", "middle", "deep"),
            ("sequence", "deep", "deep right"),
            ("return", "deep right", "up one row"),
            ("handoff", "up one row", "shallower"),
        ];
        let graph: Graph = serde_json::from_value(json!({
            "nodes": nodes.map(|(id, sequence, depth)| json!({
                "id": id, "title": id, "layer": "", "file": "f", "sequence": sequence,
                "depth": depth, "anchors": []
            })),
            "edges": edges.map(|(kind, from, to)| json!({
                "kind": kind, "from": from, "to": to, "label": ""
            }))
        }))
        .unwrap();
        let nav = BoxNavigation::new(&graph);
        let order: Vec<_> =
            std::iter::successors(nav.first, |&node| nav.neighbor(node, "right")).collect();
        assert_eq!(order, [2, 6, 4, 3, 8, 1, 5, 0, 7]);
        assert_eq!(
            nav.next_pending(Some(2), |node| [3, 5].contains(&node)),
            Some(3)
        );
        assert_eq!(nav.next_pending(Some(7), |node| node == 2), Some(2));
    }
}
