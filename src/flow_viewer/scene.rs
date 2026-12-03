//! Cairo scene for standalone flow diagrams and file snapshots.
use super::*;

#[derive(Clone)]
pub(super) struct Card {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) title: String,
    pub(super) kind: String,
    pub(super) hint: String,
    pub(super) path: String,
    pub(super) line: i64,
    pub(super) patch: Option<String>,
}
#[derive(Default)]
pub(super) struct Scene {
    pub(super) cards: Vec<Card>,
    pub(super) edges: Vec<(usize, usize, String)>,
    pub(super) labels: Vec<(f64, f64, String)>,
    pub(super) bands: Vec<(f64, f64, f64)>,
    pub(super) size: (i32, i32),
}
impl Scene {
    pub(super) fn flow(f: Flow, positions: Positions) -> Self {
        let right = positions
            .values()
            .map(|(x, _)| x + 420)
            .max()
            .unwrap_or(1100);
        let bottom = positions
            .values()
            .map(|(_, y)| y + 260)
            .max()
            .unwrap_or(500);
        let mut scene = Self {
            size: (right, bottom),
            ..Self::default()
        };
        for region in &f.regions {
            let mut ys = f
                .nodes
                .iter()
                .filter(|n| n.region == region.id)
                .map(|n| positions[&n.id].1)
                .collect::<Vec<_>>();
            ys.sort_unstable();
            if let (Some(top), Some(bottom)) = (ys.first(), ys.last()) {
                scene
                    .bands
                    .push(((top - 42) as f64, (bottom + 204) as f64, right as f64));
                scene
                    .labels
                    .push((30., (top - 18) as f64, region.label.clone()));
            }
        }
        scene.bands.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut nodes = f.nodes;
        nodes.sort_by(|a, b| a.id.cmp(&b.id));
        let mut ids = std::collections::HashMap::new();
        for n in nodes {
            let (x, y) = positions[&n.id];
            ids.insert(n.id, scene.cards.len());
            scene.cards.push(Card {
                x: x as f64,
                y: y as f64,
                title: n.title,
                kind: n.kind,
                hint: n.hint,
                path: n.source.file,
                line: n.source.line as i64,
                patch: None,
            });
        }
        let mut edges = f.edges;
        edges.sort_by(|a, b| (&a.from, &a.to, &a.kind).cmp(&(&b.from, &b.to, &b.kind)));
        for e in edges {
            let (i, j) = (ids[&e.from], ids[&e.to]);
            let relation = &f.edge_types[&e.kind].relation;
            let (a, b) = (&scene.cards[i], &scene.cards[j]);
            let mut text = e.label;
            if matches!(relation.as_str(), "handoff" | "response" | "loop") {
                text = format!("{}: {text}", e.kind);
            }
            if e.origin == "uncertain" {
                text = format!("? UNVERIFIED {text}");
            }
            if !text.is_empty() {
                scene
                    .labels
                    .push(((a.x + W + b.x) / 2., (a.y + b.y) / 2. + H / 2. - 12., text));
            }
            scene.edges.push((i, j, relation.clone()));
        }
        scene
    }

    pub(super) fn draw(&self, cr: &cairo::Context, root: &Path, light: bool) -> Result<()> {
        let palette = |dark, day| if light { day } else { dark };
        let color = |rgb: (f64, f64, f64)| cr.set_source_rgb(rgb.0, rgb.1, rgb.2);
        let text = |x: f64, y: f64, value: &str, size: f64, rgb| -> Result<()> {
            color(rgb);
            cr.set_font_size(size);
            cr.move_to(x, y);
            cr.show_text(&display_text(value))?;
            Ok(())
        };
        let ink = palette((0.82, 0.85, 0.91), (0.12, 0.15, 0.19));
        color(palette((0.075, 0.09, 0.12), (1., 1., 1.)));
        cr.paint()?;
        for (i, &(top, bottom, right)) in self.bands.iter().enumerate() {
            color(
                [
                    palette((0.105, 0.14, 0.19), (0.94, 0.96, 0.98)),
                    palette((0.13, 0.12, 0.18), (0.96, 0.94, 0.98)),
                    palette((0.10, 0.16, 0.15), (0.92, 0.97, 0.95)),
                ][i % 3],
            );
            cr.rectangle(8., top, right - 16., bottom - top);
            cr.fill()?;
            color(palette((0.32, 0.39, 0.47), (0.54, 0.60, 0.66)));
            cr.set_line_width(1.);
            cr.move_to(8., top);
            cr.line_to(right - 8., top);
            cr.move_to(8., bottom);
            cr.line_to(right - 8., bottom);
            cr.stroke()?;
        }
        for (i, j, kind) in &self.edges {
            let (a, b) = (&self.cards[*i], &self.cards[*j]);
            let pts = match kind.as_str() {
                "call" => vec![(a.x + W / 2., a.y + H), (b.x + W / 2., b.y)],
                "return" => vec![
                    (a.x + W, a.y + H / 2.),
                    (b.x + W / 2., a.y + H / 2.),
                    (b.x + W / 2., b.y + H),
                ],
                _ => vec![
                    (a.x + W, a.y + H / 2.),
                    (a.x + W + 24., a.y + H / 2.),
                    (a.x + W + 24., b.y + H / 2.),
                    (b.x, b.y + H / 2.),
                ],
            };
            color(if kind == "return" {
                palette((0.66, 0.8, 0.56), (0.15, 0.42, 0.23))
            } else {
                palette((0.58, 0.74, 0.98), (0.11, 0.34, 0.62))
            });
            cr.set_line_width(2.);
            if kind == "return" {
                cr.set_dash(&[7., 5.], 0.);
            }
            cr.move_to(pts[0].0, pts[0].1);
            for &(x, y) in &pts[1..] {
                cr.line_to(x, y);
            }
            cr.stroke()?;
            cr.set_dash(&[], 0.);
            let (x, y) = pts[pts.len() - 1];
            let (px, py) = pts[pts.len() - 2];
            let angle = (y - py).atan2(x - px);
            cr.move_to(x, y);
            for angle in [angle - 0.45, angle + 0.45] {
                cr.line_to(x - 10. * angle.cos(), y - 10. * angle.sin());
            }
            cr.close_path();
            cr.fill()?;
        }
        let (x1, y1, x2, y2) = cr.clip_extents()?;
        for (x, y, s) in &self.labels {
            text(*x, *y, s, 13., ink)?;
        }
        for n in &self.cards {
            let (x, y) = (n.x, n.y);
            if x > x2 || y > y2 || x + W < x1 || y + H < y1 {
                continue;
            }
            let (bg, accent, name) = match n.kind.as_str() {
                "condition" => (
                    palette((0.25, 0.20, 0.10), (1., 0.95, 0.82)),
                    palette((0.98, 0.73, 0.27), (0.44, 0.29, 0.04)),
                    "IF · DECISION",
                ),
                "throw" => (
                    palette((0.29, 0.12, 0.16), (1., 0.91, 0.91)),
                    palette((1., 0.46, 0.5), (0.62, 0.12, 0.17)),
                    "THROW · STOP",
                ),
                "return" => (
                    palette((0.10, 0.23, 0.18), (0.88, 0.96, 0.91)),
                    palette((0.39, 0.85, 0.62), (0.08, 0.38, 0.19)),
                    "RETURN · DONE",
                ),
                _ => (
                    palette((0.12, 0.18, 0.27), (0.89, 0.94, 1.)),
                    palette((0.42, 0.68, 1.), (0.10, 0.32, 0.62)),
                    "CALL · FUNCTION",
                ),
            };
            color(bg);
            cr.rectangle(x, y, W, H);
            cr.fill()?;
            color(accent);
            cr.set_line_width(2.);
            cr.rectangle(x + 1., y + 1., W - 2., H - 2.);
            cr.stroke()?;
            if n.kind == "condition" {
                cr.move_to(x + 20., y + 9.);
                cr.line_to(x + 28., y + 17.);
                cr.line_to(x + 20., y + 25.);
                cr.line_to(x + 12., y + 17.);
                cr.close_path();
                cr.stroke()?;
            } else {
                cr.arc(x + 20., y + 17., 5., 0., std::f64::consts::TAU);
                cr.fill()?;
            }
            text(x + 36., y + 21., name, 10., accent)?;
            text(
                x + 12.,
                y + 46.,
                &n.title.chars().take(43).collect::<String>(),
                13.,
                ink,
            )?;
            let path = format!("{}:{}", root.join(&n.path).display(), n.line);
            let mut line = String::new();
            let mut ty = y + 70.;
            cr.set_font_size(11.);
            for ch in path.chars() {
                let old = line.len();
                line.push(ch);
                if old > 0 && cr.text_extents(&line)?.width() > W - 24. {
                    line.truncate(old);
                    text(
                        x + 12.,
                        ty,
                        &line,
                        11.,
                        palette((0.48, 0.74, 1.), (0.04, 0.31, 0.58)),
                    )?;
                    ty += 15.;
                    line.clear();
                    line.push(ch);
                }
            }
            text(
                x + 12.,
                ty,
                &line,
                11.,
                palette((0.48, 0.74, 1.), (0.04, 0.31, 0.58)),
            )?;
            text(
                x + 12.,
                y + H - 15.,
                &n.hint,
                11.,
                palette((0.64, 0.7, 0.78), (0.28, 0.33, 0.39)),
            )?;
        }
        Ok(())
    }
}
