use super::behavior_inspector::BehaviorInspector;
use super::review_flow::{Graph, ReviewFlow};
use super::*;
use crate::theme;

mod evidence;
mod navigation;
mod routes;
use navigation::{next_changed_box, BoxNavigation};

pub(super) struct BehaviorGraph {
    header: gtk::Box,
    legacy: [gtk::Box; 3],
    picker: gtk::ComboBoxText,
    legacy_picker: gtk::ComboBoxText,
    description: gtk::Label,
    files: gtk::MenuButton,
    file_items: RefCell<Vec<(usize, gtk::MenuItem)>>,
    count: gtk::Label,
    box_count: gtk::Label,
    pr_count: gtk::Label,
    changed_boxes: gtk::Button,
    evidence_jump: gtk::Button,
    evidence_start: Cell<(f64, f64)>,
    evidence_section: RefCell<Option<gtk::Box>>,
    progress_bar: gtk::ProgressBar,
    box_keys: Vec<(&'static str, gtk::Button)>,
    step_keys: Vec<(bool, gtk::Button)>,
    step_position: gtk::Label,
    navigation: RefCell<BoxNavigation>,
    scale: gtk::Button,
    syncing: Cell<bool>,
    selected: Cell<Option<(usize, usize)>>,
    before_detail_height: Cell<Option<f64>>,
    cards: RefCell<Vec<NodeCard>>,
    connectors: RefCell<Option<gtk::DrawingArea>>,
    pub(super) inspector: Rc<BehaviorInspector>,
}

struct NodeCard {
    widget: gtk::Box,
    approved: gtk::CheckButton,
    revision: gtk::Label,
    called_change: gtk::Button,
    rows: Vec<gtk::Button>,
    outlets: Vec<(usize, usize, gtk::Button)>,
    outlet_centers: HashMap<usize, f64>,
    rect: Rect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnectionFocus {
    Edge(usize),
    Step(usize, usize),
}

#[derive(Default)]
struct ConnectionHighlight {
    hover: Cell<Option<ConnectionFocus>>,
    keyboard: Cell<Option<ConnectionFocus>>,
}

fn watch_connection(
    button: &gtk::Button,
    focus: ConnectionFocus,
    active: &Rc<ConnectionHighlight>,
    area: &gtk::DrawingArea,
) {
    button.connect_state_flags_changed(glib::clone!(@weak area, @strong active => move |b, _| {
        for (state, applies) in [
            (&active.hover, b.state_flags().contains(gtk::StateFlags::PRELIGHT)),
            (&active.keyboard, matches!(focus, ConnectionFocus::Edge(_)) && b.has_visible_focus()),
        ] {
            if applies { state.set(Some(focus)); }
            else if state.get() == Some(focus) { state.set(None); }
        }
        area.queue_draw();
    }));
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

fn branch_color(label: &gtk::Label, anchor: usize) {
    label
        .style_context()
        .add_class(&format!("branch-{}", routes::branch_ink(anchor)));
}

fn nav_key(key: &str, name: &str) -> gtk::Button {
    let b = gtk::Button::with_label(key);
    theme::style(&b, "behavior-nav-key");
    b.set_tooltip_text(Some(&format!("{name} ({key})")));
    if let Some(a) = b.accessible() {
        a.set_name(name);
    }
    b
}

fn scale_styles(z: f64) -> gtk::CssProvider {
    let px = |n: f64| (z * n).round().max(1.);
    theme::provider(&format!(
        ".behavior-title {{ font-size: {}px; }}
         .behavior-path, .behavior-layer, .behavior-coordinate, .behavior-kind, .behavior-evidence, .behavior-approve label {{ font-size: {}px; }}
         .behavior-statement {{ font-size: {}px; }}
         .behavior-summary {{ font-size: {}px; padding: {}px {}px; }}
         .behavior-row {{ padding: {}px {}px; }}
         .behavior-node-head {{ padding: {}px {}px; }}
         .behavior-edge-label label, .behavior-outlet label {{ font-size: {}px; }}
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
        let header = gtk::Box::new(V, 4);
        header.set_no_show_all(true);
        theme::style(&header, "behavior-header");
        let toolbar = gtk::Box::new(H, 8);
        header.pack_start(&toolbar, false, false, 0);
        let picker = gtk::ComboBoxText::new();
        picker.set_tooltip_text(Some("Choose a flow"));
        for cell in picker.cells() {
            if let Ok(text) = cell.downcast::<gtk::CellRendererText>() {
                text.set_max_width_chars(58);
                text.set_ellipsize(pango::EllipsizeMode::End);
            }
        }
        toolbar.pack_start(&picker, false, false, 0);
        let files = gtk::MenuButton::new();
        files.set_label("Changed files");
        toolbar.pack_start(&files, false, false, 0);
        let totals = gtk::Box::new(V, 2);
        let box_count = label("", "behavior-box-count");
        box_count.set_tooltip_text(Some("Approved behavior boxes in the selected flow. Each box can contain several source statements."));
        let progress_bar = gtk::ProgressBar::new();
        theme::style(&progress_bar, "behavior-progress");
        totals.pack_start(&box_count, false, false, 0);
        totals.pack_start(&progress_bar, false, false, 0);
        totals.set_valign(gtk::Align::Center);
        let count = label("", "behavior-count");
        count.set_tooltip_text(Some("A file counts as viewed when every change is approved. Shared files count once in this flow."));
        let pr_count = label("", "behavior-count");
        pr_count.set_tooltip_text(Some(
            "Approved boxes across every mapped flow in this review",
        ));
        pr_count.set_no_show_all(true);
        let folders = gtk::Button::with_label("Back to folders");
        folders.connect_clicked(glib::clone!(@weak back => move |_| back.clicked()));
        toolbar.pack_end(&folders, false, false, 0);
        let controls = gtk::Box::new(H, 2);
        toolbar.pack_end(&controls, false, false, 6);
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
        let nav = gtk::Box::new(H, 4);
        let description = label("", "behavior-flow-description");
        description.set_line_wrap(true);
        description.set_line_wrap_mode(pango::WrapMode::WordChar);
        description.set_max_width_chars(100);
        description.set_selectable(true);
        description.set_margin_start(6);
        description.set_margin_top(6);
        description.set_margin_bottom(6);
        header.pack_start(&description, false, false, 0);
        header.pack_start(&nav, false, false, 0);
        let changed_boxes = gtk::Button::new();
        changed_boxes.set_no_show_all(true);
        changed_boxes.set_tooltip_text(Some(
            "Review changes since your previous review across all flows",
        ));
        changed_boxes.connect_clicked(glib::clone!(@weak c => move |_| {
            if let Some(graph) = c.behavior() { graph.review_changed_box(&c); }
        }));
        let secondary = gtk::Box::new(V, 0);
        secondary.pack_start(&pr_count, false, false, 0);
        secondary.pack_start(&count, false, false, 0);
        nav.pack_end(&secondary, false, false, 4);
        nav.pack_end(&totals, false, false, 6);
        nav.pack_end(&changed_boxes, false, false, 4);
        nav.pack_start(&label("Boxes", "behavior-nav-label"), false, false, 4);
        let mut box_keys = Vec::new();
        for (key, dir, name) in [
            ("←", "left", "Previous box"),
            ("→", "right", "Next box"),
            ("↓", "down", "Called box"),
            ("↑", "up", "Caller box"),
        ] {
            let button = nav_key(key, name);
            button.connect_clicked(glib::clone!(@weak c => move |_| {
                if let Some(g) = c.behavior() { g.navigate(&c, dir); }
            }));
            nav.pack_start(&button, false, false, 0);
            box_keys.push((dir, button));
        }
        let step_position = label("Steps in box", "behavior-nav-label");
        step_position.set_margin_start(14);
        nav.pack_start(&step_position, false, false, 4);
        let mut step_keys = Vec::new();
        for (key, forward, name) in [("K ↑", false, "Previous step"), ("J ↓", true, "Next step")]
        {
            let button = nav_key(key, name);
            button.connect_clicked(glib::clone!(@weak c => move |_| {
                if let Some(g) = c.behavior() {g.navigate_step(&c,forward);}
            }));
            nav.pack_start(&button, false, false, 0);
            step_keys.push((forward, button));
        }
        let evidence_jump = gtk::Button::new();
        evidence_jump.set_no_show_all(true);
        evidence_jump.set_tooltip_text(Some("Jump to changes without a diagram step"));
        evidence_jump.connect_clicked(glib::clone!(@weak c => move |_| {
            if let Some(g) = c.behavior() { c.pan_to(g.evidence_start.get()); }
        }));
        nav.pack_start(&evidence_jump, false, false, 4);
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
            graph.legacy_picker.set_active(p.active());
        }));
        Self {
            header,
            legacy,
            picker,
            legacy_picker: legacy_picker.clone(),
            description,
            files,
            file_items: RefCell::default(),
            count,
            box_count,
            pr_count,
            changed_boxes,
            evidence_jump,
            evidence_start: Cell::default(),
            evidence_section: RefCell::default(),
            progress_bar,
            box_keys,
            step_keys,
            step_position,
            navigation: RefCell::default(),
            scale,
            syncing: false.into(),
            selected: None.into(),
            before_detail_height: None.into(),
            cards: RefCell::default(),
            connectors: RefCell::default(),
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
            self.connectors.take();
            self.evidence_section.take();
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
            .set_text(&format!("{done} / {} files viewed", ids.len()));
        let overall = c.all_box_progress();
        self.pr_count.set_visible(overall.is_some());
        if let Some((done, total)) = overall {
            self.pr_count
                .set_text(&format!("PR · {done} / {total} boxes"));
        }
        let pending = c
            .box_changes
            .borrow()
            .reasons
            .keys()
            .filter(|key| !c.approved_boxes.borrow().contains(*key))
            .count();
        self.changed_boxes.set_visible(pending > 0);
        if pending > 0 {
            let noun = if pending == 1 { "box" } else { "boxes" };
            self.changed_boxes
                .set_label(&format!("Review {pending} changed {noun}"));
        }
        if let Some(graph) = &f.graphs[c.graph_group.get()] {
            let total = graph.nodes.len();
            let approved = (0..total).filter(|&i| c.box_approved(i)).count();
            self.box_count
                .set_text(&format!("{approved} / {total} boxes approved"));
            self.progress_bar
                .set_fraction(approved as f64 / total.max(1) as f64);
        }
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
        let previous = self.syncing.replace(true);
        let flow = c.flow.borrow();
        let boxes = flow
            .as_ref()
            .and_then(|f| f.box_reviews.get(c.graph_group.get()));
        let changes = c.box_changes.borrow();
        for (i, card) in self.cards.borrow().iter().enumerate() {
            let approved = c.box_approved(i);
            let reason = boxes
                .and_then(|group| group.get(i))
                .and_then(|b| changes.reasons.get(&b.key));
            card.revision.set_visible(!approved && reason.is_some());
            if let Some(reason) = reason {
                use progress::BoxChange;
                let (text, detail) = match reason {
                    BoxChange::Changed => ("Changed", "This box changed since your review"),
                    BoxChange::New => ("New", "New box since the previous review"),
                    BoxChange::Unmatched => (
                        "Needs review",
                        "Couldn’t match this box to the previous review",
                    ),
                };
                card.revision.set_text(text);
                card.revision.set_tooltip_text(Some(detail));
            }
            let callee = self.pending_callee(c, i).and_then(|to| {
                let f = flow.as_ref()?;
                f.graphs[c.graph_group.get()].as_ref()?.nodes.get(to)
            });
            card.called_change.set_visible(callee.is_some());
            if let Some(target) = callee {
                card.called_change
                    .set_tooltip_text(Some(&format!("Review changes in {}", target.title)));
            }
            card.approved.set_active(approved);
            card.approved
                .set_label(if approved { "Approved" } else { "Approve (V)" });
            let ctx = card.widget.style_context();
            if approved {
                ctx.add_class("behavior-approved")
            } else {
                ctx.remove_class("behavior-approved")
            }
        }
        self.syncing.set(previous);
    }

    fn pending_callee(&self, c: &Canvas, caller: usize) -> Option<usize> {
        let flow = c.flow.borrow();
        let boxes = flow.as_ref()?.box_reviews.get(c.graph_group.get())?;
        let approved = c.approved_boxes.borrow();
        self.navigation.borrow().pending_callee(
            caller,
            approved.contains(&boxes.get(caller)?.key),
            |i| {
                let key = &boxes[i].key;
                c.box_changes.borrow().reasons.contains_key(key) && !approved.contains(key)
            },
        )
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
        for entry in &f.changes.groups[group].files {
            add(entry.file);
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
        self.description.set_text(
            f.descriptions[c.graph_group.get()]
                .as_deref()
                .unwrap_or(title),
        );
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
        let approved = gtk::CheckButton::with_label("Approve (V)");
        theme::style(&approved, "behavior-approve");
        if let Some(child) = approved.child() {
            style(&child, css);
        }
        approved.set_valign(gtk::Align::Center);
        approved.set_tooltip_text(Some(
            "Approve this box and the changes covered by its steps (V)",
        ));
        if let Some(a) = approved.accessible() {
            a.set_name(&format!("Approve box: {}", node.title));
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

    fn render(&self, c: &Rc<Canvas>, f: &ReviewFlow, graph: &Graph) {
        self.refresh_header(c, f);
        let navigation = BoxNavigation::new(graph);
        if self.selected.get().is_none() && !self.inspector.widget.is_visible() {
            self.selected.set(navigation.first.map(|n| (n, 0)));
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

    pub(super) fn sync_navigation(&self, _c: &Canvas) {
        if let Some(area) = self.connectors.borrow().as_ref() {
            area.queue_draw();
        }
        let target = self.selected.get();
        let inspecting_step = self.inspector.widget.is_visible()
            && !self.inspector.in_file_review()
            && !self.inspector.showing_revision();
        let cards = self.cards.borrow();
        let picked = target.and_then(|(n, a)| cards.get(n).map(|card| (a, card.rows.len())));
        let position = match picked {
            Some((a, len)) if inspecting_step => format!("Box step {} / {len}", a + 1),
            _ => "Steps in box".to_owned(),
        };
        self.step_position.set_text(&position);
        for (dir, b) in &self.box_keys {
            let nav = self.navigation.borrow();
            let enabled = target
                .map_or(nav.first, |(n, _)| nav.neighbor(n, dir))
                .is_some();
            b.set_sensitive(enabled);
        }
        for (forward, b) in &self.step_keys {
            b.set_sensitive(picked.is_some_and(|(a, len)| {
                len > 0 && (!inspecting_step || if *forward { a + 1 < len } else { a > 0 })
            }));
        }
        for (n, card) in cards.iter().enumerate() {
            let ctx = card.widget.style_context();
            if target.is_some_and(|(active, _)| active == n) {
                ctx.add_class("behavior-current-box");
            } else {
                ctx.remove_class("behavior-current-box");
            }
            for (a, row) in card.rows.iter().enumerate() {
                let ctx = row.style_context();
                if inspecting_step && target == Some((n, a)) {
                    ctx.add_class("behavior-selected")
                } else {
                    ctx.remove_class("behavior-selected")
                }
            }
        }
    }

    fn select_box(&self, c: &Rc<Canvas>, n: usize) {
        if self.inspector.widget.is_visible() {
            self.select(c, n, 0, false);
        } else {
            self.selected.set(Some((n, 0)));
            self.sync_navigation(c);
        }
        self.reveal(c, n);
    }

    fn review_changed_box(&self, c: &Rc<Canvas>) {
        let target = {
            let flow = c.flow.borrow();
            let Some(f) = flow.as_ref() else { return };
            let approved = c.approved_boxes.borrow();
            let mut locations = Vec::new();
            for (group, boxes) in f.box_reviews.iter().enumerate() {
                let Some(graph) = &f.graphs[group] else {
                    continue;
                };
                for (index, b) in boxes.iter().enumerate() {
                    if c.box_changes.borrow().reasons.contains_key(&b.key)
                        && !approved.contains(&b.key)
                    {
                        let node = &graph.nodes[index];
                        locations.push((group, node.sequence, node.depth, index));
                    }
                }
            }
            let current = self
                .selected
                .get()
                .filter(|_| self.inspector.showing_revision())
                .map(|(node, _)| (c.graph_group.get(), node));
            next_changed_box(locations, current)
        };
        if let Some((group, node)) = target {
            self.show_changed_box(c, group, node);
        }
    }

    fn show_changed_box(&self, c: &Rc<Canvas>, group: usize, node: usize) {
        self.legacy_picker.set_active(Some(group as u32));
        self.select(c, node, 0, false);
        self.inspector.show_revision();
        self.reveal(c, node);
        c.after_layout(move |c| {
            if c.graph_group.get() == group {
                if let Some(g) = c.behavior().filter(|g| g.selected.get() == Some((node, 0))) {
                    g.reveal(c, node);
                }
            }
        });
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
            if !self.inspector.widget.is_visible() {
                self.before_detail_height
                    .set(Some(c.scroll.vadjustment().page_size()));
            }
            self.inspector.open(n, node, a);
            self.sync_navigation(c);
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
        let row = &card.rows[a];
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
            self.legacy_picker.set_active(Some(group as u32));
            self.reveal(c, n);
        }
        self.clear_box_selection(c);
        self.inspector.open_file(file);
        c.changes.reveal(file);
    }

    pub(super) fn clear_box_selection(&self, c: &Canvas) {
        self.selected.set(None);
        self.sync_navigation(c);
    }

    pub(super) fn toggle_box(&self, c: &Canvas) {
        if self.inspector.widget.is_visible() && self.inspector.in_file_review() {
            return;
        }
        if let Some((n, _)) = self.selected.get() {
            c.set_box_approved(n, !c.box_approved(n));
        }
    }

    pub(super) fn navigate(&self, c: &Rc<Canvas>, direction: &str) {
        let n = {
            let nav = self.navigation.borrow();
            self.selected
                .get()
                .map_or(nav.first, |(n, _)| nav.neighbor(n, direction))
        };
        if let Some(n) = n {
            self.select_box(c, n);
        }
    }

    pub(super) fn navigate_step(&self, c: &Rc<Canvas>, forward: bool) {
        let Some((n, a)) = self.selected.get() else {
            return;
        };
        let len = self.cards.borrow().get(n).map_or(0, |card| card.rows.len());
        let step = if !self.inspector.widget.is_visible()
            || self.inspector.in_file_review()
            || self.inspector.showing_revision()
        {
            Some(a)
        } else if forward {
            (a + 1 < len).then_some(a + 1)
        } else {
            a.checked_sub(1)
        };
        if let Some(step) = step {
            self.select(c, n, step, true);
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
    pub fn navigate_flow(&self, forward: bool) -> bool {
        let Some(count) = self.flow.borrow().as_ref().map(|f| f.titles.len()) else {
            return false;
        };
        let current = self.graph_group.get();
        let next = if forward {
            (current + 1).min(count - 1)
        } else {
            current.saturating_sub(1)
        };
        self.graph
            .get()
            .expect("canvas initialized")
            .legacy_picker
            .set_active(Some(next as u32));
        true
    }

    /// Incoming graphs only extend the picker. Don't rebuild the graph under
    /// the reader: that would close the inspector and lose selection and pan.
    pub fn publish_diagrams(self: &Rc<Self>, bundle: &[u8], head: &str) -> Result<(), String> {
        let flow = ReviewFlow::load(
            bundle,
            &self.merge,
            head,
            &self.paths,
            &self.files,
            &self.patches,
        )?;
        let changes = self
            .progress
            .reconcile_boxes(&flow.box_reviews, &self.files)
            .map_err(|e| e.to_string())?;
        self.approved_boxes
            .replace(self.progress.approved_boxes().map_err(|e| e.to_string())?);
        self.box_changes.replace(changes);
        let ui = self.graph.get().expect("canvas initialized");
        let in_folders = !self.shows_flow();
        let keep_graph = self.behavior().is_some();
        let was = self.graph_group.get();
        let selected = if keep_graph {
            was
        } else {
            self.flow
                .borrow()
                .as_ref()
                .and_then(|f| f.titles.get(was))
                .and_then(|name| flow.titles.iter().position(|s| s == name))
                .unwrap_or(0)
        };
        self.updating_flows.set(true);
        ui.legacy_picker.remove_all();
        for (i, title) in flow.titles.iter().enumerate() {
            let count = flow.changes.groups[i].files.len();
            ui.legacy_picker.append_text(&format!("{title} ({count})"));
        }
        if in_folders {
            self.folder_backup.replace(Some(flow));
        } else {
            self.graph_group.set(selected);
            self.flow.replace(Some(flow));
        }
        ui.legacy_picker.set_active(Some(selected as u32));
        self.updating_flows.set(false);
        self.changes.update(self, true);
        if keep_graph {
            let flow = self.flow.borrow();
            let flow = flow.as_ref().unwrap();
            ui.refresh_header(self, flow);
            // New graphs can move shared hunks between flows. Refresh only
            // the evidence section so the open step and pan position survive.
            if let Some(area) = ui.connectors.borrow().as_ref() {
                let board = self.board.borrow();
                if let Some(previous) = ui.evidence_section.take() {
                    board.remove(&previous);
                }
                let (width, height) = ui.draw_evidence(
                    self,
                    flow,
                    &board,
                    area.width_request(),
                    area.height_request(),
                    &scale_styles(self.zoom.get()),
                );
                board.set_size(width as u32, height as u32);
            }
            ui.sync_progress(self);
            ui.inspector.update_file_role(self);
        } else if !in_folders {
            self.change_graph();
        }
        Ok(())
    }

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
        self.changes.update(self, false);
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
