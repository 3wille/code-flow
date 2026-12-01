use super::{Graph, NodeCard, Rect};
use crate::theme;
use std::collections::{BTreeMap, HashMap, HashSet};

type Point = (f64, f64);

pub(super) fn branch_ink(anchor: usize) -> &'static str {
    ["accent", "purple", "active_tab", "good"][anchor % 4]
}

pub(super) struct Route {
    pub points: Vec<Point>,
    returning: bool,
    paired_return: bool,
    anchor: Option<usize>,
}
impl Route {
    /// GTK resolves actual row heights after wrapping and allocating the
    /// visible card. Only this first, horizontal leg depends on that height.
    pub(super) fn align_outlet(&mut self, center_y: f64) {
        if self.anchor.is_some() {
            self.points[0].1 = center_y;
            self.points[1].1 = center_y;
        }
    }

    pub fn draw(
        &self,
        area: &gtk::DrawingArea,
        ctx: &cairo::Context,
        zoom: f64,
        highlight: Option<bool>,
    ) {
        let ink =
            self.anchor
                .map(branch_ink)
                .unwrap_or(if self.returning { "muted" } else { "accent" });
        let color = theme::color(area, ink);
        ctx.set_line_join(cairo::LineJoin::Round);
        let mut segments = self.points.windows(2).filter(|p| p[0] != p[1]);
        let Some(last) = segments.next_back() else {
            return;
        };
        ctx.move_to(self.points[0].0, self.points[0].1);
        for &(x, y) in &self.points[1..] {
            ctx.line_to(x, y);
        }
        // A thin break in the underlying rail distinguishes a crossing from a junction.
        if self.anchor.is_some() && highlight != Some(false) {
            let bg = theme::color(area, "bg");
            ctx.set_dash(&[], 0.);
            ctx.set_source_rgb(bg.red(), bg.green(), bg.blue());
            ctx.set_line_width((5.0 * zoom).max(2.5));
            let _ = ctx.stroke_preserve();
        }
        ctx.set_source_rgba(
            color.red(),
            color.green(),
            color.blue(),
            match highlight {
                Some(false) => 0.20,
                Some(true) => 1.,
                None if self.anchor.is_some() => 1.,
                None if self.paired_return => 0.30,
                None => 0.82,
            },
        );
        let width = if highlight == Some(true) {
            3.
        } else if self.anchor.is_some() {
            2.
        } else {
            1.5
        };
        ctx.set_line_width((width * zoom).max(0.8));
        let dash = [5.0 * zoom, 4.0 * zoom];
        ctx.set_dash(if self.returning { &dash } else { &[] }, 0.);
        let _ = ctx.stroke();
        if self.anchor.is_some() {
            let (x, y) = self.points[0];
            ctx.arc(x, y, (3.4 * zoom).max(1.5), 0., std::f64::consts::TAU);
            let _ = ctx.fill();
        }
        ctx.set_dash(&[], 0.);
        let ((x, y), (ax, ay)) = (last[1], last[0]);
        let angle = (y - ay).atan2(x - ax);
        let len = (8. * zoom).max(3.);
        ctx.move_to(x, y);
        for a in [angle - 0.48, angle + 0.48] {
            ctx.line_to(x - len * a.cos(), y - len * a.sin());
        }
        ctx.close_path();
        let _ = ctx.fill();
    }
}

pub(super) struct Caption {
    pub to: usize,
    pub tip: String,
    pub text: String,
    pub max_chars: i32,
    pub x: f64,
    pub y: f64,
}
pub(super) struct Scene {
    pub lines: Vec<Route>,
    pub captions: Vec<Caption>,
    pub levels: Vec<(usize, f64)>,
    pub width: i32,
    pub height: i32,
}

// Only crossing horizontal spans need separate routing lanes. Vertical call
// and return rails occupy different ports even when they have the same ends.
fn lane_at(used: &mut Vec<Vec<(usize, usize)>>, a: usize, b: usize) -> usize {
    let span = (a.min(b), a.max(b));
    let i = used
        .iter()
        .position(|row| row.iter().all(|&(l, r)| r < span.0 || l > span.1))
        .unwrap_or(used.len());
    if i == used.len() {
        used.push(vec![]);
    }
    used[i].push(span);
    i
}

#[derive(Default)]
struct Band {
    lanes: Vec<Vec<(usize, usize)>>,
    captions: usize,
}

pub(super) fn arrange(graph: &Graph, cards: &mut [NodeCard], z: f64) -> Scene {
    let mut rects: Vec<_> = cards.iter().map(|c| c.rect).collect();
    let outlets: Vec<_> = cards.iter().map(|c| &c.outlet_centers).collect();
    let scene = layout(graph, &mut rects, &outlets, z);
    for (card, rect) in cards.iter_mut().zip(rects) {
        card.rect = rect;
    }
    scene
}

fn layout(graph: &Graph, rects: &mut [Rect], outlets: &[&HashMap<usize, f64>], z: f64) -> Scene {
    let mut col_widths = BTreeMap::<usize, f64>::new();
    let mut row_heights = BTreeMap::<usize, f64>::new();
    let mut ids = HashMap::new();
    for (i, (node, r)) in graph.nodes.iter().zip(rects.iter()).enumerate() {
        let w = col_widths.entry(node.sequence).or_default();
        *w = w.max(r.w);
        let h = row_heights.entry(node.depth).or_default();
        *h = h.max(r.h);
        ids.insert(node.id.as_str(), i);
    }

    // Ports start at their actual row height. Place the highest downward
    // departure on the outermost track so it clears the lower row stems.
    let mut tracks = vec![None; graph.edges.len()];
    let mut col_tracks = HashMap::<usize, usize>::new();
    for (i, ports) in outlets.iter().enumerate() {
        let mut ports: Vec<_> = ports
            .iter()
            .filter(|(edge, _)| graph.edges[**edge].from_anchor.is_some())
            .collect();
        ports.sort_by(|(ea, ya), (eb, yb)| yb.total_cmp(ya).then(ea.cmp(eb)));
        let n = col_tracks.entry(graph.nodes[i].sequence).or_default();
        *n = (*n).max(ports.len());
        for (rank, (&edge, &center)) in ports.into_iter().enumerate() {
            tracks[edge] = Some((center, (18. + 10. * rank as f64) * z));
        }
    }
    let mut bands = BTreeMap::<usize, Band>::new();
    let mut counts = vec![0; graph.nodes.len()];
    let mut routes = Vec::new();
    let mut branch_calls = HashSet::new();
    for (index, edge) in graph.edges.iter().enumerate() {
        let (from, to) = (ids[edge.from.as_str()], ids[edge.to.as_str()]);
        let (a, b) = (&graph.nodes[from], &graph.nodes[to]);
        let anchored = tracks[index].is_some();
        let lower = if a.depth > b.depth && !anchored {
            from
        } else {
            to
        };
        if anchored && edge.kind == "call" && a.depth < b.depth {
            branch_calls.insert((from, to));
        }
        // A forward handoff can reach the adjacent column directly from its
        // row. A leftward or long branch travels above the destination boxes.
        let next_column = col_widths
            .range((
                std::ops::Bound::Excluded(a.sequence),
                std::ops::Bound::Unbounded,
            ))
            .next();
        let side_edge = matches!(edge.kind.as_str(), "handoff" | "response" | "sequence")
            && a.sequence != b.sequence
            && (!anchored || next_column.is_some_and(|(&col, _)| col == b.sequence));
        let route = if side_edge {
            None
        } else {
            let band = bands.entry(graph.nodes[lower].depth).or_default();
            let lane = lane_at(&mut band.lanes, a.sequence, b.sequence);
            let n = counts[lower];
            counts[lower] += 1;
            band.captions = band.captions.max(n + 1);
            Some((lane, n))
        };
        routes.push((from, to, lower, route));
    }
    let mut x = 66. * z;
    let mut col_right = BTreeMap::new();
    for (&col, w) in &mut col_widths {
        let width = *w;
        *w = x;
        col_right.insert(col, x + width);
        let track_count = col_tracks.get(&col).copied().unwrap_or_default();
        x += width + (164_f64.max(44. + 10. * track_count as f64)) * z;
    }
    let mut y = 36. * z;
    for (d, h) in &mut row_heights {
        let height = *h;
        if let Some(b) = bands.get(d) {
            y += (24. + b.captions as f64 * 20. + b.lanes.len() as f64 * 9.) * z;
        }
        *h = y;
        y += height + 32. * z;
    }
    let mut scene = Scene {
        width: (x - 140. * z).ceil() as i32,
        height: (y + 8. * z).ceil() as i32,
        levels: row_heights.iter().map(|(&d, &y)| (d, y)).collect(),
        captions: vec![],
        lines: vec![],
    };
    for (i, node) in graph.nodes.iter().enumerate() {
        rects[i].x = col_widths[&node.sequence];
        rects[i].y = row_heights[&node.depth];
    }
    let mut upper_ports = HashMap::new();
    let mut port_counts = HashMap::new();
    for (i, &(from, to, lower, route)) in routes.iter().enumerate() {
        if route.is_some() && tracks[i].is_none() {
            let upper = if from == lower { to } else { from };
            *port_counts.entry(upper).or_insert(0usize) += 1;
        }
    }
    for (i, (edge, (from, to, lower, route))) in graph.edges.iter().zip(routes).enumerate() {
        let back = matches!(edge.kind.as_str(), "return" | "response");
        let (path, caption_x, caption_y, symbol, max_chars) = if let Some((lane, caption)) = route {
            let upper = if lower == to { from } else { to };
            let (u, l) = (rects[upper], rects[lower]);
            let band = &bands[&graph.nodes[lower].depth];
            let lx = l.x + (24. + (caption % 8) as f64 * 12.) * z;
            let lane_y = l.y - (band.captions as f64 * 20. + lane as f64 * 9. + 12.) * z;
            let p = if let Some((center, offset)) = tracks[i] {
                let source_y = u.y + center;
                let rail_x = col_right[&graph.nodes[from].sequence] + offset;
                scene.width = scene.width.max((rail_x + 14. * z).ceil() as i32);
                vec![
                    (u.x + u.w, source_y),
                    (rail_x, source_y),
                    (rail_x, lane_y),
                    (lx, lane_y),
                    (lx, l.y),
                ]
            } else {
                let port = upper_ports.entry(upper).or_insert(0usize);
                let frac = (*port + 1) as f64 / (port_counts[&upper] + 1) as f64;
                *port += 1;
                let ux = u.x + u.w * (0.18 + 0.62 * frac);
                let mut p = vec![(ux, u.y + u.h), (ux, lane_y), (lx, lane_y), (lx, l.y)];
                if lower == from {
                    p.reverse();
                }
                p
            };
            (
                p,
                l.x + (43. + counts[lower].min(8) as f64 * 12.) * z,
                l.y - (counts[lower] - caption) as f64 * 20. * z - 2. * z,
                if from == lower { "↑" } else { "↓" },
                38,
            )
        } else {
            let (a, b) = (rects[from], rects[to]);
            let forward = a.x < b.x;
            let (l, r) = if forward { (a, b) } else { (b, a) };
            let left = l.x + l.w;
            let ry = r.y + r.h * (if back { 0.72 } else { 0.36 });
            let (ly, middle) = if let Some((center, offset)) = tracks[i] {
                (
                    l.y + center,
                    col_right[&graph.nodes[from].sequence] + offset,
                )
            } else {
                (
                    l.y + l.h * (if back { 0.72 } else { 0.36 }),
                    left + (if back { 100. } else { 70. }) * z,
                )
            };
            let mut p = vec![(left, ly), (middle, ly), (middle, ry), (r.x, ry)];
            if !forward {
                p.reverse();
            }
            (
                p,
                left + 4. * z,
                if forward { ry - 20. * z } else { ly + 2. * z },
                if forward { "→" } else { "←" },
                19,
            )
        };
        scene.lines.push(Route {
            points: path,
            returning: back,
            paired_return: back && branch_calls.contains(&(to, from)),
            anchor: tracks[i].and(edge.from_anchor),
        });
        scene.captions.push(Caption {
            to,
            tip: format!(
                "{} → {} · {}",
                graph.nodes[from].title, graph.nodes[to].title, edge.label
            ),
            text: if edge.label.is_empty() {
                format!("{symbol} {}", edge.kind)
            } else {
                format!("{symbol} {}", edge.label)
            },
            x: caption_x,
            y: caption_y,
            max_chars,
        });
    }
    scene
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_outlet_routes_from_its_own_scaled_row_to_its_callee_without_entering_a_card() {
        let nodes = [
            ("choose", 1, 1),
            ("lookup", 0, 2),
            ("claim", 2, 2),
            ("replace", 2, 3),
            ("register", 1, 2),
        ];
        let branches = [("lookup", 0), ("claim", 1), ("replace", 1), ("register", 2)];
        let graph: Graph = serde_json::from_value(json!({
            "nodes":nodes.map(|(id,sequence,depth)|json!({"id":id,"title":id,"file":"f",
                "layer":"","sequence":sequence,"depth":depth,"anchors":[]})),
            "edges":branches.map(|(to,anchor)|
                json!({"from":"choose","to":to,"kind":"call","label":"", "fromAnchor":anchor}))
        }))
        .unwrap();
        for zoom in [0.57, 1.0, 1.72] {
            let mut rects = [Rect {
                x: 0.,
                y: 0.,
                w: 432. * zoom,
                h: 260. * zoom,
            }; 5];
            let ports: HashMap<_, _> = [112., 152., 172., 222.]
                .into_iter()
                .enumerate()
                .map(|(edge, y)| (edge, y * zoom))
                .collect();
            let empty = HashMap::new();
            let scene = layout(
                &graph,
                &mut rects,
                &[&ports, &empty, &empty, &empty, &empty],
                zoom,
            );
            let source = rects[0];
            let mut last_rail = f64::INFINITY;
            for (i, line) in scene.lines.iter().enumerate() {
                let target = rects[scene.captions[i].to];
                assert_eq!(line.anchor, graph.edges[i].from_anchor);
                assert_eq!(line.points[0], (source.x + source.w, source.y + ports[&i]));
                let rail = line.points[1].0;
                assert!(rail > source.x + source.w && rail < last_rail);
                last_rail = rail;
                let &(x, y) = line.points.last().unwrap();
                assert_eq!(y, target.y);
                assert!(target.x < x && x < target.x + target.w);
                for span in line.points.windows(2) {
                    let ((ax, ay), (bx, by)) = (span[0], span[1]);
                    assert!(ax == bx || ay == by);
                    assert!(
                        rects.iter().all(|r| {
                            (ax.max(bx) <= r.x || ax.min(bx) >= r.x + r.w)
                                || (ay.max(by) <= r.y || ay.min(by) >= r.y + r.h)
                        }),
                        "Route {i} crosses a card: {span:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn browser_handoff_and_response_connect_the_two_independent_entry_columns() {
        let nodes = [("ui", 0, 0), ("browser", 0, 1), ("endpoint", 1, 0)];
        let graph:Graph=serde_json::from_value(json!({
            "nodes":nodes.map(|(id,sequence,depth)|json!({"id":id,"title":id,"file":"f","layer":"","sequence":sequence,"depth":depth,"anchors":[]})),
            "edges":[{"from":"browser","to":"endpoint","kind":"handoff","label":"connect RPC"},
                     {"from":"endpoint","to":"browser","kind":"response","label":"typed error"},
                     {"from":"ui","to":"browser","kind":"call","label":"request"},
                     {"from":"browser","to":"ui","kind":"return","label":"data"}]
        })).unwrap();
        let mut r = [Rect {
            x: 0.,
            y: 0.,
            w: 400.,
            h: 120.,
        }; 3];
        let no_outlets = HashMap::new();
        let scene = layout(&graph, &mut r, &[&no_outlets; 3], 1.);
        assert!(r[2].x > r[1].x && r[1].y > r[0].y);
        assert_eq!(scene.lines[0].points[0].0, r[1].x + r[1].w);
        assert_eq!(scene.lines[0].points.last().unwrap().0, r[2].x);
        assert_eq!(scene.lines[1].points.last().unwrap().0, r[1].x + r[1].w);
        assert!(!scene.lines[0].returning && scene.lines[1].returning);
        assert_eq!(scene.lines[2].points.last().unwrap().1, r[1].y);
        assert_eq!(scene.lines[3].points.last().unwrap().1, r[0].y + r[0].h);
        assert_eq!(scene.captions[1].to, 1);

        // An authored side handoff keeps the horizontal connection between
        // stacks and uses the live step height once GTK has allocated it.
        let mut graph = graph;
        graph.edges[0].from_anchor = Some(1);
        graph.edges[2].from_anchor = Some(2);
        let ui = HashMap::from([(2, 75.)]);
        let browser = HashMap::from([(0, 62.)]);
        let mut scene = layout(&graph, &mut r, &[&ui, &browser, &no_outlets], 1.);
        let handoff = &mut scene.lines[0];
        assert_eq!(handoff.points[0], (r[1].x + r[1].w, r[1].y + 62.));
        assert_eq!(handoff.points.last().unwrap().0, r[2].x);
        assert_eq!(scene.captions[0].text, "→ connect RPC");
        let old_target = handoff.points[2..].to_vec();
        handoff.align_outlet(r[1].y + 82.);
        assert!(handoff.points[..2].iter().all(|p| p.1 == r[1].y + 82.));
        assert_eq!(handoff.points[2..], old_target);
        assert!(!scene.lines[1].paired_return);
        assert!(scene.lines[3].paired_return);
    }
}
