use super::*;
use crate::canvas::review_flow::ReviewFlow;
use std::ops::Range;

const COLUMN_GAP: f64 = 100.0;
const LEVEL_GAP: f64 = 88.0;
const TOP: f64 = 85.0;
const COMPACT_LEVEL_GAP: f64 = 32.0;

pub(super) struct FlowCell {
    step: usize,
    grid: (usize, usize),
    heading: gtk::Label,
    heading_height: f64,
    cards: Range<usize>,
    width: f64,
    height: f64,
    natural_height: i64,
}

/// Flowgen sizes sequence columns and call-depth bands from their largest
/// member. Measure native text and controls first so full patches can use
/// exactly the same placement rule at every zoom.
fn tracks(sizes: impl Iterator<Item = (usize, f64)>, start: f64, gap: f64) -> BTreeMap<usize, f64> {
    let mut extents = BTreeMap::<usize, f64>::new();
    for (track, size) in sizes {
        let extent = extents.entry(track).or_default();
        *extent = extent.max(size);
    }
    let mut next = start;
    for size in extents.values_mut() {
        let origin = next;
        next += *size + gap;
        *size = origin;
    }
    extents
}

// A horizontal route reserves its entire column interval. Unrelated calls can
// reuse a lane when their intervals do not meet; siblings from one caller get
// distinct bends instead of forming one apparent chain from child to child.
fn reserve_lane(lanes: &mut Vec<Vec<(usize, usize)>>, from: usize, to: usize) -> usize {
    let interval = (from.min(to), from.max(to));
    let lane = lanes
        .iter()
        .position(|used| {
            used.iter()
                .all(|&(left, right)| right < interval.0 || left > interval.1)
        })
        .unwrap_or(lanes.len());
    if lane == lanes.len() {
        lanes.push(Vec::new());
    }
    lanes[lane].push(interval);
    lane
}

// The source port is on the method heading. The vertical segment uses the
// outside gutter, so additional files in the cell never look like callers.
fn call_route(
    caller: Rect,
    child: Rect,
    lane_y: f64,
    zoom: f64,
    returning: bool,
) -> Vec<(f64, f64)> {
    let (gutter, inlet, fraction) = if returning {
        (40., 48., 0.25)
    } else {
        (23., 24., 0.75)
    };
    let port_y = caller.y + caller.h * fraction;
    let rail_x = caller.x - gutter * zoom;
    let child_x = child.x + inlet * zoom;
    let mut points = vec![
        (caller.x, port_y),
        (rail_x, port_y),
        (rail_x, lane_y),
        (child_x, lane_y),
        (child_x, child.y),
    ];
    if returning {
        points.reverse();
    }
    points
}

struct EdgeBand {
    lanes: Vec<Vec<(usize, usize)>>,
    caption_height: f64,
}
impl EdgeBand {
    fn height(&self, zoom: f64) -> f64 {
        self.caption_height + (self.lanes.len() as f64 * 17. + 30.) * zoom
    }
}
struct Connection {
    child: usize,
    parent: usize,
    depth: usize,
    call_lane: Option<usize>,
    return_lane: Option<usize>,
    captions: Vec<(gtk::Label, f64)>,
    caption_width: f64,
}

/// In the compact view the caption identifies both ends even when the
/// caller is several columns off-screen. A return needs an authored result.
fn edge_caption(text: Option<&str>, parent: usize, returning: bool, full: bool) -> Option<String> {
    let direction = if returning { "↑" } else { "↓" };
    if full {
        return text.map(|text| format!("{direction} {text}"));
    }
    if returning && text.is_none() {
        return None;
    }
    let preposition = if returning { "To" } else { "From" };
    let prefix = format!("{direction} {preposition} {}", parent + 1);
    Some(match text {
        Some(text) => format!("{prefix} · {text}"),
        None => prefix,
    })
}

impl Layout {
    pub(super) fn draw_flow_card(
        &mut self,
        c: &Rc<Canvas>,
        flow: &ReviewFlow,
        group: usize,
        index: usize,
    ) {
        let z = self.zoom;
        let (_, step, _) = flow.positions[index];
        if self.column != Some(group) {
            if self.column.is_some() {
                self.column_x = self.right + 1.6 * COLUMN_GAP * z;
            }
            self.column = Some(group);
            let title = self.styles.label(&flow.titles[group], "panel", "node", z);
            let (w, _) = self.put(&title, self.column_x, 25.0 * z);
            self.right = self.column_x + w;
        }

        if self.flow_cells.last().is_none_or(|cell| cell.step != step) {
            let purpose = format!("{}. {}", step + 1, flow.steps[group][step]);
            let heading = self.styles.label(&purpose, "panel", "node", z);
            heading.set_line_wrap(true);
            heading.set_max_width_chars(72);
            let (w, h) = self.put(&heading, self.column_x, 0.0);
            self.flow_cells.push(FlowCell {
                step,
                grid: flow.grid[group][step],
                heading,
                heading_height: h,
                cards: self.cards.len()..self.cards.len(),
                width: w,
                height: h + 12.0 * z,
                natural_height: i64::from(c.natural_sizes.folder_height(&purpose, z, h as i32))
                    + 12,
            });
        }
        let (frame, header, text) = c.make_card(index, &self.styles, z);
        let (w, h) = self.put(&frame, self.column_x, 0.0);
        let natural = c
            .natural_sizes
            .card_height(c, index, &header, text.as_ref(), h as i32, z);
        let cell = self.flow_cells.last_mut().unwrap();
        if !cell.cards.is_empty() {
            cell.height += 20.0 * z;
            cell.natural_height += 20;
        }
        self.cards.push(Card {
            index,
            rect: Rect {
                x: 0.0,
                y: cell.height,
                w,
                h,
            },
            frame,
            text,
        });
        self.slots.push(model::Slot {
            file: index,
            column: 0,
            top: cell.natural_height,
            bottom: cell.natural_height + i64::from(natural),
        });
        cell.width = cell.width.max(w);
        cell.height += h;
        cell.natural_height += i64::from(natural);
        cell.cards.end += 1;
        if self
            .order
            .get(self.index + 1)
            .is_none_or(|&(next, _)| next != group)
        {
            self.place_flow(c, flow, group);
        }
    }

    fn place_flow(&mut self, c: &Rc<Canvas>, flow: &ReviewFlow, group: usize) {
        let z = self.zoom;
        let cells = std::mem::take(&mut self.flow_cells);
        let visible: BTreeMap<_, _> = cells.iter().map(|cell| (cell.step, cell)).collect();
        let mut bands = BTreeMap::<usize, EdgeBand>::new();
        let mut connections = BTreeMap::new();
        let full = c.all_connections.is_active();
        let gap = if full { LEVEL_GAP } else { COMPACT_LEVEL_GAP };
        let caption_x = if full { 57. } else { 32. };
        for child in &cells {
            let Some(parent) = flow.parents[group][child.step].and_then(|p| visible.get(&p)) else {
                continue;
            };
            let depth = child.grid.1;
            let band = bands.entry(depth).or_insert_with(|| EdgeBand {
                lanes: Vec::new(),
                caption_height: 0.,
            });
            let call = flow.call_labels[group][child.step].as_deref();
            let returned = flow.return_labels[group][child.step].as_deref();
            let call_lane =
                full.then(|| reserve_lane(&mut band.lanes, parent.grid.0, child.grid.0));
            let return_lane = (full && returned.is_some())
                .then(|| reserve_lane(&mut band.lanes, parent.grid.0, child.grid.0));
            let mut captions = Vec::new();
            let mut caption_width: f64 = 0.;
            let mut caption_height = 0.;
            for (text, returning, color) in [(call, false, "accent"), (returned, true, "muted")] {
                if let Some(caption) = edge_caption(text, parent.step, returning, full) {
                    let label = self.styles.label(&caption, "bg", color, z);
                    // GtkLayout allocates a child's minimum requisition.
                    // Wrapping here would let it allocate only one word per
                    // line after the band has been measured for a single line.
                    label.set_single_line_mode(true);
                    label.set_tooltip_text(Some(&format!(
                        "{} → {}\n{caption}",
                        flow.steps[group][if returning { child.step } else { parent.step }],
                        flow.steps[group][if returning { parent.step } else { child.step }]
                    )));
                    let (w, h) = self.put(&label, self.column_x, 0.);
                    label.set_size_request(
                        round(w) - label.margin_start() - label.margin_end(),
                        round(h),
                    );
                    caption_width = caption_width.max(w + (caption_x + 3.) * z);
                    caption_height += h;
                    captions.push((label, h));
                }
            }
            band.caption_height = band.caption_height.max(caption_height);
            connections.insert(
                child.step,
                Connection {
                    child: child.step,
                    parent: parent.step,
                    depth,
                    call_lane,
                    return_lane,
                    captions,
                    caption_width,
                },
            );
        }
        let mut levels = tracks(cells.iter().map(|s| (s.grid.1, s.height)), TOP * z, gap * z);
        let mut extra = 0.;
        for (depth, y) in &mut levels {
            if let Some(band) = bands.get(depth) {
                extra += (band.height(z) - gap * z).max(0.);
            }
            *y += extra;
        }
        let mut gutter: f64 = 0.0;
        if levels.keys().any(|&depth| depth > 0) {
            for (depth, y) in &levels {
                let label = self
                    .styles
                    .label(&format!("Level {depth}"), "bg", "muted", z);
                label.set_tooltip_text(Some(if *depth == 0 {
                    "Top-level actions"
                } else {
                    "Called methods"
                }));
                let (width, _) = self.put(&label, self.column_x, *y);
                gutter = gutter.max(width + 54.0 * z);
            }
        }
        let cols = tracks(
            cells.iter().map(|s| {
                (
                    s.grid.0,
                    connections
                        .get(&s.step)
                        .map_or(s.width, |e| s.width.max(e.caption_width)),
                )
            }),
            self.column_x + gutter,
            COLUMN_GAP * z,
        );
        let logical_levels = tracks(
            cells.iter().map(|s| (s.grid.1, s.natural_height as f64)),
            TOP,
            gap,
        );
        let nav_cols: BTreeMap<_, _> = cols
            .keys()
            .copied()
            .zip(self.flow_column_offset..)
            .collect();
        self.flow_column_offset += cols.len();
        let mut positions = BTreeMap::new();
        for cell in &cells {
            let (col, level) = cell.grid;
            let x = cols[&col];
            let y = levels[&level];
            cell.heading.set_size_request(
                round(cell.width) - cell.heading.margin_start() - cell.heading.margin_end(),
                -1,
            );
            self.board.move_(&cell.heading, round(x), round(y));
            for i in cell.cards.clone() {
                let card = &mut self.cards[i];
                card.rect.x = x;
                card.rect.y += y;
                self.board.move_(&card.frame, round(x), round(card.rect.y));
                self.slots[i].column = nav_cols[&col];
                self.slots[i].top += logical_levels[&level] as i64;
                self.slots[i].bottom += logical_levels[&level] as i64;
            }
            self.right = self.right.max(x + cell.width);
            self.bottom = self.bottom.max(y + cell.height);
            positions.insert(
                cell.step,
                Rect {
                    x,
                    y,
                    w: cell.width,
                    h: cell.heading_height,
                },
            );
        }

        for edge in connections.values() {
            let child = positions[&edge.child];
            let caller = positions[&edge.parent];
            let band = &bands[&edge.depth];
            let lane_y =
                |lane: usize| child.y - band.caption_height - (lane as f64 * 17. + 18.) * z;
            if let Some(lane) = edge.call_lane {
                self.flow_edge(c, &call_route(caller, child, lane_y(lane), z, false), false);
            } else {
                let x = child.x + 17. * z;
                self.flow_edge(c, &[(x, child.y - 18. * z), (x, child.y)], false);
            }
            if let Some(lane) = edge.return_lane {
                self.flow_edge(c, &call_route(caller, child, lane_y(lane), z, true), true);
            }
            let mut y = child.y - 3. * z - edge.captions.iter().map(|(_, h)| h).sum::<f64>();
            for (label, height) in &edge.captions {
                self.board
                    .move_(label, round(child.x + caption_x * z), round(y));
                y += height;
            }
            self.right = self.right.max(child.x + edge.caption_width);
        }

        for cell in cells.iter().filter(|cell| cell.grid.1 == 0).skip(1) {
            let rect = positions[&cell.step];
            let label = self.styles.label("Next →", "bg", "muted", z);
            label.set_tooltip_text(Some("Continue reading at this top-level step"));
            let (w, h) = self.put(&label, rect.x, rect.y);
            self.board.move_(
                &label,
                round(rect.x - w - 5. * z),
                round(rect.y - h - 2. * z),
            );
        }
    }

    fn flow_edge(&self, c: &Rc<Canvas>, points: &[(f64, f64)], returning: bool) {
        // Each drawing area covers only one thin segment, including the arrowhead.
        // A large rectangular overlay would intercept input over intermediate cards.
        let z = self.zoom;
        let pad = (7.0 * z).max(3.0);
        let end_segment = points.windows(2).rposition(|p| p[0] != p[1]);
        for (i, segment) in points.windows(2).enumerate() {
            let ((ax, ay), (bx, by)) = (segment[0], segment[1]);
            if (ax, ay) == (bx, by) {
                continue;
            }
            let (left, top) = (ax.min(bx) - pad, ay.min(by) - pad);
            let (dx, dy) = (bx - ax, by - ay);
            let line = gtk::DrawingArea::new();
            line.set_size_request(
                (dx.abs() + 2.0 * pad).ceil() as i32,
                (dy.abs() + 2.0 * pad).ceil() as i32,
            );
            let arrow = Some(i) == end_segment;
            line.connect_draw(move |widget, ctx| {
                let color = theme::color(widget, if returning { "muted" } else { "accent" });
                ctx.set_source_rgba(color.red(), color.green(), color.blue(), 1.0);
                ctx.set_line_width((2.2 * z).max(1.0));
                if returning {
                    ctx.set_dash(&[(6.0 * z).max(2.0), (4.0 * z).max(2.0)], 0.0);
                }
                ctx.move_to(ax - left, ay - top);
                ctx.line_to(bx - left, by - top);
                let _ = ctx.stroke();
                if arrow {
                    let len = dx.hypot(dy);
                    let (ux, uy) = (dx / len, dy / len);
                    let (x, y) = (bx - left, by - top);
                    ctx.move_to(x, y);
                    ctx.line_to(
                        x - pad * 1.4 * ux + pad * 0.65 * uy,
                        y - pad * 1.4 * uy - pad * 0.65 * ux,
                    );
                    ctx.line_to(
                        x - pad * 1.4 * ux - pad * 0.65 * uy,
                        y - pad * 1.4 * uy + pad * 0.65 * ux,
                    );
                    ctx.close_path();
                    let _ = ctx.fill();
                }
                glib::Propagation::Proceed
            });
            self.put(&line, left, top);
            c.bind_input(&line, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_captions_keep_sibling_calls_attributed_to_their_caller() {
        assert_eq!(
            edge_caption(Some("matching VAT"), 3, false, false).as_deref(),
            Some("↓ From 4 · matching VAT")
        );
        assert_eq!(
            edge_caption(Some("connected"), 3, true, false).as_deref(),
            Some("↑ To 4 · connected")
        );
        assert_eq!(
            edge_caption(None, 0, false, false).as_deref(),
            Some("↓ From 1")
        );
        assert_eq!(edge_caption(None, 3, true, false), None);
        assert_eq!(
            edge_caption(Some("connected"), 3, true, true).as_deref(),
            Some("↑ connected")
        );
    }
    #[test]
    fn siblings_use_distinct_lanes_while_disjoint_edges_can_share() {
        let mut lanes = Vec::new();
        assert_eq!(reserve_lane(&mut lanes, 1, 1), 0);
        assert_eq!(reserve_lane(&mut lanes, 1, 3), 1);
        assert_eq!(reserve_lane(&mut lanes, 4, 5), 0);
        assert_eq!(reserve_lane(&mut lanes, 2, 0), 2);
    }
    #[test]
    fn call_and_return_touch_method_ports_outside_the_diff_stack() {
        let caller = Rect {
            x: 120.,
            y: 40.,
            w: 500.,
            h: 20.,
        };
        let child = Rect {
            x: 320.,
            y: 600.,
            w: 300.,
            h: 24.,
        };
        let outgoing = call_route(caller, child, 530., 1., false);
        assert_eq!(outgoing[0], (120., 55.));
        assert_eq!(outgoing[4], (344., 600.));
        assert!(outgoing[1].0 < caller.x && outgoing[2].0 < caller.x);
        let incoming = call_route(caller, child, 510., 1., true);
        assert_eq!(incoming[0], (368., 600.));
        assert_eq!(incoming[4], (120., 45.));
        assert!(incoming[1].1 < outgoing[3].1);
    }
    #[test]
    fn variable_size_steps_share_sequence_columns_and_depth_bands() {
        // Leftmost action calls down; the continuation on the right stays
        // on the top row, even when its patch is taller or its helper is wider.
        let cells = [(0, 0, 420., 120.), (0, 1, 650., 600.), (3, 0, 400., 300.)];
        let cols = tracks(cells.iter().map(|&(x, _, w, _)| (x, w)), 40., 100.);
        let rows = tracks(cells.iter().map(|&(_, y, _, h)| (y, h)), 85., 88.);
        assert_eq!((cols[&0], rows[&0]), (40., 85.));
        assert_eq!((cols[&0], rows[&1]), (40., 473.));
        assert_eq!((cols[&3], rows[&0]), (790., 85.));
    }
}
