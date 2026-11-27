use super::behavior_inspector::BehaviorInspector;
use super::review_flow::{Graph, GraphNode, ReviewFlow};
use super::*;
use crate::theme;

mod routes;

pub(super) struct BehaviorGraph {
    header: gtk::Box,
    legacy: [gtk::Box; 3],
    picker: gtk::ComboBoxText,
    legacy_picker: gtk::ComboBoxText,
    files: gtk::MenuButton,
    file_items: RefCell<Vec<(usize, gtk::MenuItem)>>,
    count: gtk::Label,
    scale: gtk::Button,
    syncing: Cell<bool>,
    selected: Cell<Option<(usize, usize)>>,
    before_detail_height: Cell<Option<f64>>,
    cards: RefCell<Vec<NodeCard>>,
    pub(super) inspector: Rc<BehaviorInspector>,
}

struct NodeCard {
    widget: gtk::Box,
    rows: Vec<NodeRow>,
    rect: Rect,
}

struct NodeRow {
    button: gtk::Button,
    coordinate: gtk::Label,
    line: String,
    excerpt: Option<(usize, std::ops::Range<usize>)>,
}

fn label(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    theme::style(&l, class);
    l
}

fn style(widget: &impl IsA<gtk::Widget>, css: &gtk::CssProvider) {
    widget
        .style_context()
        .add_provider(css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
}

fn scale_styles(z: f64) -> gtk::CssProvider {
    let px = |n: f64| (z * n).round().max(1.);
    theme::provider(&format!(
        ".behavior-title {{ font-size: {}px; }}
         .behavior-path, .behavior-layer, .behavior-coordinate, .behavior-kind, .behavior-evidence {{ font-size: {}px; }}
         .behavior-statement {{ font-size: {}px; }}
         .behavior-summary {{ font-size: {}px; padding: {}px {}px; }}
         .behavior-row {{ padding: {}px {}px; }}
         .behavior-node-head {{ padding: {}px {}px; }}
         .behavior-edge-label label {{ font-size: {}px; }}
         .behavior-depth {{ font-size: {}px; }}",
        px(17.), px(11.), px(14.), px(14.), px(7.), px(10.), px(4.), px(8.), px(8.), px(10.), px(12.), px(11.)
    ))
}

impl BehaviorGraph {
    pub(super) fn new(
        c: &Rc<Canvas>,
        split: &gtk::Paned,
        legacy: [gtk::Box; 3],
        back: &gtk::Button,
        legacy_picker: &gtk::ComboBoxText,
    ) -> Self {
        let header = gtk::Box::new(H, 8);
        header.set_no_show_all(true);
        theme::style(&header, "behavior-header");
        let picker = gtk::ComboBoxText::new();
        picker.set_tooltip_text(Some("Choose a flow"));
        for cell in picker.cells() {
            if let Ok(text) = cell.downcast::<gtk::CellRendererText>() {
                text.set_max_width_chars(48);
                text.set_ellipsize(pango::EllipsizeMode::End);
            }
        }
        header.pack_start(&picker, false, false, 0);
        let files = gtk::MenuButton::new();
        files.set_label("Changed files");
        header.pack_start(&files, false, false, 0);
        let count = label("", "behavior-count");
        count.set_tooltip_text(Some("A file counts as viewed when every change is approved. Shared files count once in this flow."));
        header.pack_start(&count, false, false, 4);
        let folders = gtk::Button::with_label("Back to folders");
        folders.connect_clicked(glib::clone!(@weak back => move |_| back.clicked()));
        header.pack_end(&folders, false, false, 0);
        let controls = gtk::Box::new(H, 2);
        header.pack_end(&controls, false, false, 6);
        let scale = gtk::Button::new();
        for (name, factor) in [("−", 1. / 1.18), ("100%", 0.), ("+", 1.18), ("Fit", -1.)] {
            let b = if factor == 0. {
                scale.clone()
            } else {
                gtk::Button::new()
            };
            b.set_label(name);
            b.connect_clicked(glib::clone!(@weak c => move |_| {
                if factor < 0. { c.fit_all(); } else { c.set_zoom(if factor == 0. { 1. } else { c.zoom.get()*factor }); }
            }));
            controls.pack_start(&b, false, false, 0);
        }
        c.widget.pack_start(&header, false, false, 0);
        c.widget.reorder_child(&header, 0);
        for child in header.children() {
            child.show_all();
        }
        let inspector = BehaviorInspector::new(c);
        split.pack2(&inspector.widget, false, true);
        c.scroll
            .vadjustment()
            .connect_changed(glib::clone!(@weak c => move |adj| {
                let Some(graph)=c.behavior() else {return};
                if graph.before_detail_height.get().is_some_and(|h| adj.page_size()+1. < h) {
                    graph.before_detail_height.set(None);
                // GtkScrolledWindow tries several allocations as the divider
                // appears. Its final adjustment can overwrite an immediate pan.
                glib::idle_add_local_once(glib::clone!(@weak c => move || {
                    if let Some(graph)=c.behavior() {graph.reveal_selected_row(&c);}
                }));
                }
            }));
        inspector
            .widget
            .connect_show(glib::clone!(@weak split => move |_| {
                let height=split.allocated_height();
                if height > 100 && (!split.is_position_set() || split.position() > height*4/5) {
                    split.set_position(height*3/5);
                }
            }));
        picker.connect_changed(glib::clone!(@weak c => move |p| {
            let Some(graph) = c.graph.get() else { return };
            if graph.syncing.get() { return }
            if let Some(i) = p.active() {
                if c.graph_group.replace(i as usize) != i as usize {
                    c.change_graph();
                    if c.behavior().is_none() {
                        graph.legacy_picker.set_active(Some(i));
                    }
                }
            }
        }));
        Self {
            header,
            legacy,
            picker,
            legacy_picker: legacy_picker.clone(),
            files,
            file_items: RefCell::default(),
            count,
            scale,
            syncing: false.into(),
            selected: None.into(),
            before_detail_height: None.into(),
            cards: RefCell::default(),
            inspector,
        }
    }

    fn show_mode(&self, rich: bool) {
        self.header.set_visible(rich);
        for w in &self.legacy {
            w.set_no_show_all(rich);
            w.set_visible(!rich);
        }
        if !rich {
            self.inspector.close();
            self.cards.borrow_mut().clear();
        }
    }

    fn reset(&self) {
        self.selected.set(None);
        self.before_detail_height.set(None);
        self.inspector.close();
    }

    pub(super) fn update_count(&self, c: &Canvas) {
        let flow = c.flow.borrow();
        let Some(f) = flow.as_ref() else { return };
        let ids = self.file_indices(c, f);
        let seen = c.viewed.borrow();
        let done = ids.iter().filter(|i| seen.contains(i)).count();
        self.count
            .set_text(&format!("{done} / {} viewed", ids.len()));
    }

    pub(super) fn show_progress_error(&self, message: &str) {
        self.count
            .set_text(&format!("Could not save approval: {message}"));
    }

    pub(super) fn sync_progress(&self, c: &Canvas) {
        self.update_count(c);
        for (file, item) in self.file_items.borrow().iter() {
            let (done, total) = c.file_progress(*file);
            let path = &c.files[*file].path;
            let mark = c.file_review_marker(*file);
            item.set_label(&format!("{mark}  {path}"));
            item.set_tooltip_text(Some(&format!(
                "{done} of {total} changes approved in {path}"
            )));
            if let Some(accessible) = item.accessible() {
                accessible.set_name(path);
            }
        }
        for card in self.cards.borrow().iter() {
            for row in &card.rows {
                if let Some((file, range)) = &row.excerpt {
                    let (done, total) = c.snippet_progress(*file, range.clone());
                    let mark = if done == 0 {
                        ""
                    } else if done == total {
                        "✓ "
                    } else {
                        "◐ "
                    };
                    row.coordinate.set_text(&format!("{mark}{}", row.line));
                    row.coordinate.set_tooltip_text(Some(&format!(
                        "{done} of {total} changes approved in this source snippet"
                    )));
                }
            }
        }
    }

    fn file_indices(&self, c: &Canvas, f: &ReviewFlow) -> Vec<usize> {
        let group = c.graph_group.get();
        let mut known = HashSet::new();
        let mut files = Vec::new();
        let mut add = |i| {
            if known.insert(i) {
                files.push(i)
            }
        };
        if let Some(graph) = f.graphs.get(group).and_then(Option::as_ref) {
            for node in &graph.nodes {
                if let Some(&i) = c.paths.get(&node.file) {
                    add(i)
                }
                for related in node.anchors.iter().flat_map(|a| &a.related) {
                    if let Some(&i) = c.paths.get(&related.file) {
                        add(i)
                    }
                }
            }
        }
        let mut owned: Vec<_> = f
            .positions
            .iter()
            .enumerate()
            .filter(|(_, p)| p.0 == group)
            .collect();
        owned.sort_by_key(|(_, p)| (p.1, p.2));
        for (i, _) in owned {
            add(i)
        }
        for (_, path) in &f.links[group] {
            if let Some(&i) = c.paths.get(path) {
                add(i)
            }
        }
        files
    }

    fn refresh_header(&self, c: &Rc<Canvas>, f: &ReviewFlow) {
        self.syncing.set(true);
        self.picker.remove_all();
        for title in &f.titles {
            self.picker
                .append_text(title.split_once(" · ").map_or(title.as_str(), |(t, _)| t));
        }
        self.picker.set_active(Some(c.graph_group.get() as u32));
        let title = &f.titles[c.graph_group.get()];
        let tooltip = f
            .author
            .as_ref()
            .map_or_else(|| title.clone(), |credit| format!("{title}\n{credit}"));
        self.picker.set_tooltip_text(Some(&tooltip));
        self.syncing.set(false);
        let menu = gtk::Menu::new();
        let mut items = Vec::new();
        for file in self.file_indices(c, f) {
            let path = &c.files[file].path;
            let item = gtk::MenuItem::with_label(path);
            item.connect_activate(glib::clone!(@weak c => move |_| {
                if let Some(g)=c.behavior() {g.jump(&c,file);}
            }));
            menu.append(&item);
            items.push((file, item));
        }
        self.file_items.replace(items);
        menu.show_all();
        self.files.set_popup(Some(&menu));
        self.scale
            .set_label(&format!("{}%", (c.zoom.get() * 100.).round() as i32));
    }

    fn node_card(
        &self,
        c: &Rc<Canvas>,
        node: &GraphNode,
        index: usize,
        css: &gtk::CssProvider,
    ) -> NodeCard {
        let z = c.zoom.get();
        let px = |n: f64| (n * z).round().max(1.) as i32;
        let width = px(432.);
        let frame = gtk::Box::new(V, 0);
        theme::style(&frame, "behavior-node");
        frame.set_size_request(width, -1);
        if !node.summary.is_empty() {
            let summary = label(&node.summary, "behavior-summary");
            summary.set_line_wrap(true);
            summary.set_line_wrap_mode(pango::WrapMode::WordChar);
            summary.set_max_width_chars(1);
            style(&summary, css);
            frame.style_context().add_class("has-summary");
            frame.pack_start(&summary, false, false, 0);
        }
        let head = gtk::Box::new(V, px(3.));
        theme::style(&head, "behavior-node-head");
        style(&head, css);
        let top = gtk::Box::new(H, px(6.));
        let title = label(&node.title, "behavior-title");
        title.set_ellipsize(pango::EllipsizeMode::End);
        title.set_tooltip_text(Some(&node.title));
        style(&title, css);
        top.pack_start(&title, true, true, 0);
        if !node.layer.is_empty() {
            let layer = label(&node.layer, "behavior-layer");
            style(&layer, css);
            top.pack_end(&layer, false, false, 0);
        }
        head.pack_start(&top, false, false, 0);
        let path = label(&node.file, "behavior-path");
        path.set_ellipsize(pango::EllipsizeMode::Middle);
        path.set_tooltip_text(Some(&node.file));
        style(&path, css);
        head.pack_start(&path, false, false, 0);
        frame.pack_start(&head, false, false, 0);
        let mut rows = Vec::new();
        for (a, anchor) in node.anchors.iter().enumerate() {
            let b = gtk::Button::new();
            theme::style(&b, "behavior-row");
            style(&b, css);
            let h = gtk::Box::new(H, px(6.));
            let changed = c
                .paths
                .get(&node.file)
                .and_then(|&i| c.patches[i].source_row(anchor.line, anchor.side == "base"))
                .map(|(_, kind)| kind);
            let (marker, tag) = match changed {
                Some("add") => ("+", "good"),
                Some("del") => ("−", "bad"),
                _ => ("", ""),
            };
            let coordinate = format!("{marker}{}", anchor.line);
            let line = label(&coordinate, "behavior-coordinate");
            line.set_width_chars(6);
            line.set_xalign(1.);
            style(&line, css);
            if !tag.is_empty() {
                line.style_context().add_class(if tag == "good" {
                    "behavior-add"
                } else {
                    "behavior-del"
                });
            }
            h.pack_start(&line, false, false, 0);
            let k = label(&anchor.kind, "behavior-kind");
            k.set_width_chars(5);
            let class = match anchor.kind.as_str() {
                "if" | "condition" => "behavior-if",
                "error" | "throw" => "behavior-error",
                "write" | "db" => "behavior-write",
                "return" => "behavior-return",
                _ => "behavior-call",
            };
            k.style_context().add_class(class);
            style(&k, css);
            h.pack_start(&k, false, false, 0);
            let s = label(&anchor.show, "behavior-statement");
            s.set_line_wrap(true);
            s.set_line_wrap_mode(pango::WrapMode::WordChar);
            s.set_max_width_chars(1);
            style(&s, css);
            h.pack_start(&s, true, true, 0);
            if !anchor.related.is_empty() {
                let evidence = label(&format!("↗{}", anchor.related.len()), "behavior-evidence");
                style(&evidence, css);
                h.pack_end(&evidence, false, false, 0);
            }
            b.set_tooltip_text(Some(&format!(
                "Inspect {}:{} · {}",
                node.file, anchor.line, anchor.show
            )));
            b.accessible().map(|o| o.set_name(&anchor.show));
            b.add(&h);
            b.connect_clicked(glib::clone!(@weak c => move |_| {
                if let Some(g)=c.behavior() {g.select(&c,index,a,false);}
            }));
            frame.pack_start(&b, false, false, 0);
            let excerpt = c.paths.get(&node.file).and_then(|&i| {
                BehaviorInspector::anchor_rows(&c.patches[i], anchor.line, anchor.side == "base")
                    .map(|range| (i, range))
            });
            rows.push(NodeRow {
                button: b,
                coordinate: line,
                line: coordinate,
                excerpt,
            });
        }
        frame.show_all();
        let height = frame.preferred_height_for_width(width).1;
        frame.set_size_request(width, height);
        NodeCard {
            widget: frame,
            rows,
            rect: Rect {
                x: 0.,
                y: 0.,
                w: width.into(),
                h: height.into(),
            },
        }
    }

    fn render(&self, c: &Rc<Canvas>, f: &ReviewFlow, graph: &Graph) {
        self.refresh_header(c, f);
        let z = c.zoom.get();
        let css = scale_styles(z);
        let board = c.board.borrow();
        for child in board.children() {
            board.remove(&child);
        }
        let mut cards = graph
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| self.node_card(c, n, i, &css))
            .collect::<Vec<_>>();
        let scene = routes::arrange(graph, &mut cards, z);
        let area = gtk::DrawingArea::new();
        area.set_has_window(false);
        area.set_size_request(scene.width, scene.height);
        let paths = scene.lines;
        let active_edge = Rc::new(Cell::new(None));
        area.connect_draw(glib::clone!(@strong active_edge => move |w, ctx| {
            for (index,route) in paths.iter().enumerate() {
                route.draw(w, ctx, z, active_edge.get().map(|i| i==index));
            }
            glib::Propagation::Proceed
        }));
        board.put(&area, 0, 0);
        c.bind_input(&area, None);
        for (depth, y) in scene.levels {
            let text = if depth == 0 {
                "Entry".into()
            } else {
                format!("Depth {depth}")
            };
            let level = label(&text, "behavior-depth");
            style(&level, &css);
            board.put(&level, (6. * z) as i32, (y + 8. * z) as i32);
        }
        for (index, caption) in scene.captions.into_iter().enumerate() {
            let b = gtk::Button::with_label(&caption.text);
            b.set_tooltip_text(Some(&caption.tip));
            b.connect_state_flags_changed(glib::clone!(@weak area, @strong active_edge => move |b, _| {
                let active=b.state_flags().intersects(gtk::StateFlags::PRELIGHT | gtk::StateFlags::FOCUSED);
                if active || active_edge.get()==Some(index) {
                    active_edge.set(active.then_some(index));
                    area.queue_draw();
                }
            }));
            theme::style(&b, "behavior-edge-label");
            if let Some(child) = b.child() {
                style(&child, &css);
            }
            if let Some(l) = b.child().and_then(|w| w.downcast::<gtk::Label>().ok()) {
                let width = l.create_pango_layout(Some(&caption.text)).pixel_size().0 + 8;
                let limit = (f64::from(caption.max_chars) * 7.8 * z) as i32;
                b.set_size_request(width.min(limit).max(15), -1);
                l.set_ellipsize(pango::EllipsizeMode::End);
                l.set_max_width_chars(caption.max_chars);
            }
            let target = caption.to;
            b.connect_clicked(glib::clone!(@weak c => move |_| if let Some(g)=c.behavior() {g.reveal(&c,target);}));
            board.put(&b, caption.x.round() as i32, caption.y.round() as i32);
        }
        for card in &cards {
            board.put(
                &card.widget,
                card.rect.x.round() as i32,
                card.rect.y.round() as i32,
            );
        }
        board.set_size(scene.width as u32, scene.height as u32);
        board.show_all();
        self.cards.replace(cards);
        self.sync_progress(c);
        self.apply_selection();
    }

    fn apply_selection(&self) {
        let target = self.selected.get();
        for (n, card) in self.cards.borrow().iter().enumerate() {
            for (a, row) in card.rows.iter().enumerate() {
                let ctx = row.button.style_context();
                if target == Some((n, a)) {
                    ctx.add_class("behavior-selected")
                } else {
                    ctx.remove_class("behavior-selected")
                }
            }
        }
    }

    fn select(&self, c: &Rc<Canvas>, n: usize, a: usize, reveal: bool) {
        if let Some(node) = c
            .flow
            .borrow()
            .as_ref()
            .and_then(|f| f.graphs[c.graph_group.get()].as_ref())
            .and_then(|g| g.nodes.get(n))
        {
            if a >= node.anchors.len() {
                return;
            }
            self.selected.set(Some((n, a)));
            self.apply_selection();
            if !self.inspector.widget.is_visible() {
                self.before_detail_height
                    .set(Some(c.scroll.vadjustment().page_size()));
            }
            self.inspector.open(node, a);
            if reveal {
                self.reveal_selected_row(c);
            }
        }
    }

    fn reveal_selected_row(&self, c: &Canvas) {
        let Some((n, a)) = self.selected.get() else {
            return;
        };
        let cards = self.cards.borrow();
        let Some(card) = cards.get(n) else { return };
        let row = &card.rows[a].button;
        if let Some((_, y)) = row.translate_coordinates(&card.widget, 0, 0) {
            let top = card.rect.y + f64::from(y);
            c.scroll.vadjustment().clamp_page(
                (top - 12.).max(0.),
                top + f64::from(row.allocated_height()) + 12.,
            );
            let x = card.rect.x;
            c.scroll
                .hadjustment()
                .clamp_page((x - 4.).max(0.), x + card.rect.w + 4.);
        }
    }

    fn reveal(&self, c: &Canvas, n: usize) {
        if let Some(card) = self.cards.borrow().get(n) {
            let r = card.rect;
            let mut end_x = r.x + r.w;
            let mut end_y = r.y + r.h;
            let h = c.scroll.hadjustment();
            let v = c.scroll.vadjustment();
            end_x = end_x.min(r.x + h.page_size() - 12.);
            end_y = end_y.min(r.y + v.page_size() - 12.);
            h.clamp_page((r.x - 8.).max(0.), end_x + 4.);
            v.clamp_page((r.y - 8.).max(0.), end_y + 4.);
            card.widget
                .style_context()
                .add_class("behavior-destination");
            let weak = card.widget.downgrade();
            glib::timeout_add_local_once(std::time::Duration::from_millis(850), move || {
                if let Some(w) = weak.upgrade() {
                    w.style_context().remove_class("behavior-destination");
                }
            });
        }
    }

    pub(super) fn jump(&self, c: &Rc<Canvas>, file: usize) {
        let path = &c.files[file].path;
        let location = {
            let flow = c.flow.borrow();
            let Some(f) = flow.as_ref() else { return };
            let here = c.graph_group.get();
            let (owner, step, _) = f.positions[file];
            [here, owner].into_iter().find_map(|g| {
                let graph = f.graphs.get(g)?.as_ref()?;
                let explicit = graph.nodes.iter().position(|n| {
                    n.file == *path
                        || n.anchors
                            .iter()
                            .any(|a| a.related.iter().any(|r| r.file == *path))
                });
                let node = explicit.or_else(|| {
                    if g != owner {
                        return None;
                    }
                    let id = f.step_nodes[g][step].as_deref()?;
                    graph.nodes.iter().position(|n| n.id == id)
                });
                node.map(|n| (g, n))
            })
        };
        if let Some((group, n)) = location {
            if c.graph_group.replace(group) != group {
                c.change_graph();
            }
            self.reveal(c, n);
        }
        self.selected.set(None);
        self.apply_selection();
        self.inspector.open_file(file);
    }

    pub(super) fn navigate(&self, c: &Rc<Canvas>, direction: &str) {
        let flow = c.flow.borrow();
        let Some(graph) = flow
            .as_ref()
            .and_then(|f| f.graphs[c.graph_group.get()].as_ref())
        else {
            return;
        };
        let (n, a) = self.selected.get().unwrap_or((0, 0));
        let current = &graph.nodes[n];
        let next = match direction {
            "up" if a > 0 => Some((n, a - 1)),
            "down" if a + 1 < current.anchors.len() => Some((n, a + 1)),
            _ => {
                let axis = |node: &GraphNode| {
                    if matches!(direction, "left" | "right") {
                        (node.sequence, node.depth)
                    } else {
                        (node.depth, node.sequence)
                    }
                };
                let (x, y) = axis(current);
                graph
                    .nodes
                    .iter()
                    .enumerate()
                    .filter_map(|(i, node)| {
                        let (nx, ny) = axis(node);
                        if (matches!(direction, "left" | "up") && nx < x)
                            || (matches!(direction, "right" | "down") && nx > x)
                        {
                            Some(((ny.abs_diff(y), nx.abs_diff(x)), i))
                        } else {
                            None
                        }
                    })
                    .min()
                    .map(|(_, i)| (i, 0))
            }
        };
        drop(flow);
        if let Some((n, a)) = next {
            self.select(c, n, a, true);
        }
    }

    pub(super) fn zoom(&self, c: &Rc<Canvas>, zoom: f64, anchor: Option<(f64, f64)>) {
        let old = c.zoom.replace(zoom);
        if (old - zoom).abs() < 0.001 {
            return;
        }
        let (x, y) = c.viewport();
        let point = anchor
            .map(|(ax, ay)| ((x + ax) * zoom / old - ax, (y + ay) * zoom / old - ay))
            .unwrap_or((0., 0.));
        c.render();
        c.after_layout(move |c| c.pan_to(point));
    }
}

impl Canvas {
    pub(super) fn behavior(&self) -> Option<&BehaviorGraph> {
        self.flow
            .borrow()
            .as_ref()?
            .graphs
            .get(self.graph_group.get())?
            .as_ref()?;
        self.graph.get()
    }

    pub(super) fn change_graph(self: &Rc<Self>) {
        if let Some(g) = self.graph.get() {
            g.reset();
        }
        self.active.set(None);
        self.selection.take();
        self.render();
        self.pan_to((0., 0.));
    }

    pub(super) fn render_behavior(self: &Rc<Self>) -> bool {
        let Some(ui) = self.graph.get() else {
            return false;
        };
        let flow = self.flow.borrow();
        let f = flow.as_ref();
        let graph = f.and_then(|v| v.graphs.get(self.graph_group.get())?.as_ref());
        ui.show_mode(graph.is_some());
        let (Some(f), Some(graph)) = (f, graph) else {
            return false;
        };
        self.cancel_render();
        self.cards.borrow_mut().clear();
        self.navigation.replace(model::Navigation::default());
        ui.render(self, f, graph);
        true
    }
}
