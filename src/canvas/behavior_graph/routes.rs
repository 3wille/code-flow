use super::{Graph, NodeCard, Rect};
use crate::theme;
use std::collections::{BTreeMap, HashMap};

type Point = (f64, f64);

pub(super) struct Route {
    pub points: Vec<Point>,
    returning: bool,
}
impl Route {
    pub fn draw(
        &self,
        area: &gtk::DrawingArea,
        ctx: &cairo::Context,
        zoom: f64,
        highlight: Option<bool>,
    ) {
        let color = theme::color(area, if self.returning { "muted" } else { "accent" });
        ctx.set_source_rgba(
            color.red(),
            color.green(),
            color.blue(),
            match highlight {
                Some(false) => 0.20,
                Some(true) => 1.,
                None => 0.82,
            },
        );
        ctx.set_line_width(((if highlight == Some(true) { 2.8 } else { 1.5 }) * zoom).max(0.8));
        let dash = [5.0 * zoom, 4.0 * zoom];
        ctx.set_dash(if self.returning { &dash } else { &[] }, 0.);
        let mut segments = self.points.windows(2).filter(|p| p[0] != p[1]);
        let Some(last) = segments.next_back() else {
            return;
        };
        ctx.move_to(self.points[0].0, self.points[0].1);
        for &(x, y) in &self.points[1..] {
            ctx.line_to(x, y);
        }
        let _ = ctx.stroke();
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
    let scene = layout(graph, &mut rects, z);
    for (card, rect) in cards.iter_mut().zip(rects) {
        card.rect = rect;
    }
    scene
}

fn layout(graph: &Graph, rects: &mut [Rect], z: f64) -> Scene {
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

    let mut bands = BTreeMap::<usize, Band>::new();
    let mut counts = vec![0; graph.nodes.len()];
    let mut routes = Vec::new();
    for edge in &graph.edges {
        let (from, to) = (ids[edge.from.as_str()], ids[edge.to.as_str()]);
        let (a, b) = (&graph.nodes[from], &graph.nodes[to]);
        let lower = if a.depth > b.depth { from } else { to };
        let side_edge = matches!(edge.kind.as_str(), "handoff" | "response" | "sequence")
            && a.sequence != b.sequence;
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
    for w in col_widths.values_mut() {
        let width = *w;
        *w = x;
        x += width + 164. * z;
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
    for &(from, to, lower, route) in &routes {
        if route.is_some() {
            let upper = if from == lower { to } else { from };
            *port_counts.entry(upper).or_insert(0usize) += 1;
        }
    }
    for (edge, (from, to, lower, route)) in graph.edges.iter().zip(routes) {
        let back = matches!(edge.kind.as_str(), "return" | "response");
        let (path, caption_x, caption_y, symbol, max_chars) = if let Some((lane, caption)) = route {
            let upper = if lower == to { from } else { to };
            let (u, l) = (rects[upper], rects[lower]);
            let band = &bands[&graph.nodes[lower].depth];
            let port = upper_ports.entry(upper).or_insert(0usize);
            let frac = (*port + 1) as f64 / (port_counts[&upper] + 1) as f64;
            *port += 1;
            // Endpoints span separate ports on the parent. The text sits by
            // the receiving box even when that parent is several screens away.
            let ux = u.x + u.w * (0.18 + 0.62 * frac);
            let lx = l.x + (24. + (caption % 8) as f64 * 12.) * z;
            let lane_y = l.y - (band.captions as f64 * 20. + lane as f64 * 9. + 12.) * z;
            let mut p = vec![(ux, u.y + u.h), (ux, lane_y), (lx, lane_y), (lx, l.y)];
            if lower == from {
                p.reverse();
            }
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
            let (ly, ry) = (
                l.y + l.h * (if back { 0.72 } else { 0.36 }),
                r.y + r.h * (if back { 0.72 } else { 0.36 }),
            );
            let left = l.x + l.w;
            let middle = left + (if back { 100. } else { 70. }) * z;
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
        let scene = layout(&graph, &mut r, 1.);
        assert!(r[2].x > r[1].x && r[1].y > r[0].y);
        assert_eq!(scene.lines[0].points[0].0, r[1].x + r[1].w);
        assert_eq!(scene.lines[0].points.last().unwrap().0, r[2].x);
        assert_eq!(scene.lines[1].points.last().unwrap().0, r[1].x + r[1].w);
        assert!(!scene.lines[0].returning && scene.lines[1].returning);
        assert_eq!(scene.lines[2].points.last().unwrap().1, r[1].y);
        assert_eq!(scene.lines[3].points.last().unwrap().1, r[0].y + r[0].h);
        assert_eq!(scene.captions[1].to, 1);
    }
}
