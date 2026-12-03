//! Composes graph cards and connectors from the current flow and zoom.
use super::*;

impl BehaviorGraph {
    fn node_card(
        &self,
        c: &Rc<Canvas>,
        graph: &Graph,
        index: usize,
        css: &gtk::CssProvider,
    ) -> NodeCard {
        let node = &graph.nodes[index];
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
        let title_row = gtk::Box::new(H, px(5.));
        head.pack_start(&title_row, false, false, 0);
        let select = gtk::Button::new();
        theme::style(&select, "behavior-box-title");
        select.set_tooltip_text(Some(&format!("Inspect {}", node.title)));
        if let Some(a) = select.accessible() {
            a.set_name(&format!("Select box: {}", node.title));
        }
        select.connect_clicked(glib::clone!(@weak c => move |_| {
            if let Some(g) = c.behavior() {g.select(&c,index,0,true);}
        }));
        let top = gtk::Box::new(H, px(6.));
        select.add(&top);
        title_row.pack_start(&select, true, true, 0);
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
        let meta = gtk::Box::new(H, px(6.));
        head.pack_start(&meta, false, false, 0);
        let path_button = gtk::Button::new();
        theme::style(&path_button, "behavior-box-title");
        path_button.set_can_focus(false);
        path_button.connect_clicked(glib::clone!(@weak select => move |_| select.clicked()));
        let path = label(&node.file, "behavior-path");
        path.set_ellipsize(pango::EllipsizeMode::Middle);
        path.set_tooltip_text(Some(&node.file));
        style(&path, css);
        path_button.add(&path);
        meta.pack_start(&path_button, true, true, 0);
        let revision = label("", "behavior-layer");
        style(&revision, css);
        revision.set_no_show_all(true);
        meta.pack_end(&revision, false, false, 0);
        let called_change = gtk::Button::new();
        theme::style(&called_change, "behavior-box-title");
        called_change.set_no_show_all(true);
        let hint = label("", "behavior-evidence");
        hint.set_markup("<u>Called box changed</u>");
        style(&hint, css);
        called_change.add(&hint);
        hint.show();
        if let Some(a) = called_change.accessible() {
            a.set_name("Called box changed");
        }
        called_change.connect_clicked(glib::clone!(@weak c => move |_| {
            if let Some(g) = c.behavior() {
                if let Some(to) = g.pending_callee(&c, index) {
                    g.show_changed_box(&c, c.graph_group.get(), to);
                }
            }
        }));
        meta.pack_end(&called_change, false, false, 0);
        let approved = super::super::review_widgets::approval(
            &format!("Approve box: {}", node.title),
            "Approve this box and the changes covered by its steps (V)",
        );
        if let Some(child) = approved.child() {
            style(&child, css);
        }
        approved.connect_toggled(glib::clone!(@weak c => move |button| {
            let Some(g) = c.behavior() else {return};
            if g.syncing.get() {return}
            let requested = button.is_active();
            if g.selected.get().map(|(n,_)| n) != Some(index) || g.inspector.in_file_review() {
                g.select_box(&c,index);
            }
            c.set_box_approved(index,requested);
        }));
        title_row.pack_end(&approved, false, false, 0);
        frame.pack_start(&head, false, false, 0);
        let mut rows = Vec::new();
        let mut outlets = Vec::new();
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
            if let Some(o) = b.accessible() {
                o.set_name(&anchor.show);
            }
            b.add(&h);
            b.connect_clicked(glib::clone!(@weak c => move |_| {
                if let Some(g)=c.behavior() {g.select(&c,index,a,false);}
            }));
            let mut outgoing = graph
                .edges
                .iter()
                .enumerate()
                .filter(|(_, e)| e.from == node.id && e.from_anchor == Some(a))
                .peekable();
            if outgoing.peek().is_some() {
                let group = gtk::Box::new(V, 0);
                theme::style(&group, "behavior-branch-group");
                group.pack_start(&b, false, false, 0);
                for (e, edge) in outgoing {
                    let Some(to) = graph.nodes.iter().position(|n| n.id == edge.to) else {
                        continue;
                    };
                    let target = &graph.nodes[to].title;
                    let port = gtk::Button::new();
                    theme::style(&port, "behavior-outlet");
                    port.set_halign(gtk::Align::End);
                    let dest = label(&format!("{target}  →"), "behavior-outlet-name");
                    dest.set_ellipsize(pango::EllipsizeMode::Middle);
                    dest.set_max_width_chars(36);
                    style(&dest, css);
                    branch_color(&dest, a);
                    port.add(&dest);
                    port.set_tooltip_text(Some(&format!(
                        "{} → {target}\n{}",
                        anchor.show, edge.label
                    )));
                    if let Some(accessible) = port.accessible() {
                        accessible.set_name(&format!("Follow {} to {target}", anchor.show));
                    }
                    port.connect_clicked(glib::clone!(@weak c => move |_| {
                        if let Some(g) = c.behavior() { g.select_box(&c, to); }
                    }));
                    group.pack_start(&port, false, false, 0);
                    outlets.push((e, a, port));
                }
                frame.pack_start(&group, false, false, 0);
            } else {
                frame.pack_start(&b, false, false, 0);
            }
            rows.push(b);
        }
        frame.show_all();
        NodeCard {
            widget: frame,
            approved,
            revision,
            called_change,
            rows,
            outlets,
            outlet_centers: HashMap::new(),
            rect: Rect {
                x: 0.,
                y: 0.,
                w: width.into(),
                h: 0.,
            },
        }
    }

    pub(super) fn render(&self, c: &Rc<Canvas>, f: &ReviewFlow, graph: &Graph) {
        self.refresh_header(c, f);
        let navigation = BoxNavigation::new(graph);
        if self.selected.get().is_none() && !self.inspector.widget.is_visible() {
            self.selected.set(navigation.first.map(|n| (n, 0)));
            if let Some(n) = navigation.first {
                let node = &graph.nodes[n];
                if !node.anchors.is_empty() {
                    self.inspector.open(n, node, 0);
                    c.changes.focus_step(c, node, 0);
                }
            }
        }
        self.navigation.replace(navigation);
        let z = c.zoom.get();
        let css = scale_styles(z);
        let board = c.board.borrow();
        for child in board.children() {
            board.remove(&child);
        }
        let area = gtk::DrawingArea::new();
        area.set_has_window(false);
        board.put(&area, 0, 0);
        self.connectors.replace(Some(area.clone()));
        let mut cards = graph
            .nodes
            .iter()
            .enumerate()
            .map(|(i, _)| self.node_card(c, graph, i, &css))
            .collect::<Vec<_>>();
        // Measure with the review window's actual font and theme, including wrapped
        // statements and outlet buttons. The GTK layout owns the final pixel positions.
        for card in &mut cards {
            board.put(&card.widget, 0, 0);
            let width = card.rect.w as i32;
            let height = card.widget.preferred_height_for_width(width).1;
            card.widget.set_size_request(width, height);
            card.widget
                .size_allocate(&gtk::Allocation::new(0, 0, width, height));
            card.rect.h = height.into();
            for (order, (e, _, port)) in card.outlets.iter().enumerate() {
                // Before realization only the vertical order matters for assigning tracks.
                let center = port
                    .translate_coordinates(&card.widget, 0, port.allocated_height() / 2)
                    .map_or(order as f64, |(_, y)| f64::from(y));
                card.outlet_centers.insert(*e, center);
            }
        }
        let scene = routes::arrange(graph, &mut cards, z);
        area.set_size_request(scene.width, scene.height);
        self.evidence_section.take();
        let highlight = Rc::new(ConnectionHighlight::default());
        let mut ports = HashMap::new();
        for (n, card) in cards.iter().enumerate() {
            let mut watched = HashSet::new();
            for (e, a, port) in &card.outlets {
                ports.insert(*e, ((n, *a), port.downgrade()));
                watch_connection(port, ConnectionFocus::Edge(*e), &highlight, &area);
                port.connect_size_allocate(
                    glib::clone!(@weak area => move |_, _| area.queue_draw()),
                );
                if watched.insert(*a) {
                    watch_connection(
                        &card.rows[*a],
                        ConnectionFocus::Step(n, *a),
                        &highlight,
                        &area,
                    );
                }
            }
        }
        let paths = RefCell::new(scene.lines);
        area.connect_draw(glib::clone!(@strong highlight, @weak c => @default-return glib::Propagation::Proceed, move |w, ctx| {
            let selected = c.behavior().and_then(|g| {
                if !g.inspector.widget.is_visible() || g.inspector.in_file_review() { return None; }
                let pair = g.selected.get()?;
                ports.values().any(|(source,_)| *source == pair).then_some(ConnectionFocus::Step(pair.0,pair.1))
            });
            let focus = highlight.hover.get().or(highlight.keyboard.get()).or(selected);
            let mut lines = paths.borrow_mut();
            for (index, (_, port)) in &ports {
                if let Some(port) = port.upgrade() {
                    if let Some((_, y)) = port.translate_coordinates(w, 0, port.allocated_height()/2) {
                        lines[*index].align_outlet(f64::from(y));
                    }
                }
            }
            let active = |i| match focus {
                Some(ConnectionFocus::Edge(edge)) => i == edge,
                Some(ConnectionFocus::Step(n, a)) => ports.get(&i).is_some_and(|(source,_)| *source == (n,a)),
                None => false,
            };
            for (_, route) in lines.iter().enumerate().filter(|(i,_)| !active(*i)) {
                route.draw(w, ctx, z, focus.map(|_| false));
            }
            for (_, route) in lines.iter().enumerate().filter(|(i,_)| active(*i)) {
                route.draw(w, ctx, z, Some(true));
            }
            glib::Propagation::Proceed
        }));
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
            watch_connection(&b, ConnectionFocus::Edge(index), &highlight, &area);
            theme::style(&b, "behavior-edge-label");
            if let Some(child) = b.child() {
                style(&child, &css);
            }
            if let Some(l) = b.child().and_then(|w| w.downcast::<gtk::Label>().ok()) {
                if let Some(a) = graph.edges[index].from_anchor {
                    branch_color(&l, a);
                }
                let width = l.create_pango_layout(Some(&caption.text)).pixel_size().0 + 8;
                let limit = (f64::from(caption.max_chars) * 7.8 * z) as i32;
                b.set_size_request(width.min(limit).max(15), -1);
                l.set_ellipsize(pango::EllipsizeMode::End);
                l.set_max_width_chars(caption.max_chars);
            }
            let target = caption.to;
            b.connect_clicked(glib::clone!(@weak c => move |_| if let Some(g)=c.behavior() {g.select_box(&c,target);}));
            board.put(&b, caption.x.round() as i32, caption.y.round() as i32);
        }
        for card in &cards {
            board.move_(
                &card.widget,
                card.rect.x.round() as i32,
                card.rect.y.round() as i32,
            );
        }
        let (width, height) = self.draw_evidence(c, f, &board, scene.width, scene.height, &css);
        board.set_size(width as u32, height as u32);
        board.show_all();
        self.cards.replace(cards);
        self.sync_progress(c);
        self.sync_navigation(c);
    }
}
