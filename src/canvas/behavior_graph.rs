use super::behavior_inspector::BehaviorInspector;
use super::review_flow::{Graph, ReviewFlow};
use super::review_widgets::ReviewProgress;
use super::*;
use crate::theme;

mod evidence;
mod evidence_review;
mod graph_view;
mod navigation;
mod routes;
pub(super) use evidence_review::{EvidenceApproval, EvidenceShortcut};
use navigation::{next_changed_box, BoxNavigation};

pub(super) struct BehaviorGraph {
    header: gtk::Box,
    map_tools: gtk::Box,
    legacy: [gtk::Box; 3],
    picker: gtk::ComboBoxText,
    flow_position: gtk::Label,
    next_flow: gtk::Button,
    legacy_picker: gtk::ComboBoxText,
    description: gtk::Label,
    files: gtk::MenuButton,
    file_items: RefCell<Vec<(usize, gtk::MenuItem)>>,
    count: gtk::Label,
    progress: ReviewProgress,
    pr_count: gtk::Label,
    changed_boxes: gtk::Button,
    evidence_section: RefCell<Option<gtk::Box>>,
    box_keys: Vec<(bool, gtk::Button)>,
    step_keys: Vec<(bool, gtk::Button)>,
    step_position: gtk::Label,
    navigation: RefCell<BoxNavigation>,
    scale: gtk::Button,
    syncing: Cell<bool>,
    selected: Cell<Option<(usize, usize)>>,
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
enum ReviewStop {
    Box(usize),
    File(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StepEdge {
    First,
    Last,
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
        detail: &gtk::Stack,
        map_tools: &gtk::Box,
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
                text.set_max_width_chars(44);
                text.set_ellipsize(pango::EllipsizeMode::End);
            }
        }
        let flow_position = label("", "flow-position");
        flow_position.set_no_show_all(true);
        toolbar.pack_start(&flow_position, false, false, 0);
        toolbar.pack_start(&picker, false, false, 0);
        let next_flow = gtk::Button::with_label("Next flow →");
        next_flow.set_no_show_all(true);
        next_flow
            .connect_clicked(glib::clone!(@weak c => move |_| { c.open_next_unreviewed_flow(); }));
        toolbar.pack_start(&next_flow, false, false, 0);
        let files = gtk::MenuButton::new();
        files.set_label("Changed files");
        files.set_tooltip_text(Some("Browse changed files in this flow"));
        toolbar.pack_start(&files, false, false, 0);
        let progress = ReviewProgress::new();
        let count = label("", "behavior-count");
        count.set_tooltip_text(Some("A file counts as viewed when every change is approved. Shared files count once in this flow."));
        let pr_count = label("", "behavior-count");
        pr_count.set_tooltip_text(Some(
            "Approved boxes across every mapped flow in this review",
        ));
        pr_count.set_no_show_all(true);
        let folders = gtk::Button::with_label("Back to folders");
        folders.set_tooltip_text(Some("Back to folders"));
        folders.connect_clicked(glib::clone!(@weak back => move |_| back.clicked()));
        let options = gtk::MenuButton::new();
        options.set_label("Flow details");
        let popover = gtk::Popover::new(Some(&options));
        let details = gtk::Box::new(V, 8);
        details.set_margin(12);
        details.set_size_request(300, -1);
        popover.add(&details);
        options.set_popover(Some(&popover));
        toolbar.pack_end(&options, false, false, 0);
        toolbar.pack_end(&folders, false, false, 0);
        toolbar.pack_end(&progress.widget, false, false, 4);
        let controls = gtk::Box::new(H, 2);
        map_tools.pack_start(&label("Flow map", "map-code-map-label"), false, false, 0);
        map_tools.pack_end(&controls, false, false, 0);
        let scale = gtk::Button::new();
        for (name, factor) in [("−", 1. / 1.18), ("100%", 0.), ("+", 1.18), ("Fit", -1.)] {
            let b = if factor == 0. {
                scale.clone()
            } else {
                gtk::Button::new()
            };
            b.set_label(name);
            theme::style(&b, "behavior-nav-key");
            b.connect_clicked(glib::clone!(@weak c => move |_| {
                if factor < 0. { c.fit_all(); } else { c.set_zoom(if factor == 0. { 1. } else { c.zoom.get()*factor }); }
            }));
            controls.pack_start(&b, false, false, 0);
        }
        let description = label("", "behavior-flow-description");
        description.set_line_wrap(true);
        description.set_line_wrap_mode(pango::WrapMode::WordChar);
        description.set_max_width_chars(48);
        description.set_selectable(true);
        description.set_margin_start(6);
        description.set_margin_top(6);
        description.set_margin_bottom(6);
        details.pack_start(&description, false, false, 0);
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
        details.pack_start(&secondary, false, false, 0);
        details.pack_start(&changed_boxes, false, false, 0);
        details.show_all();
        let box_nav = gtk::Box::new(H, 2);
        map_tools.pack_end(&box_nav, false, false, 4);
        let mut box_keys = Vec::new();
        for (key, forward, name) in [
            ("← Back", false, "Previous box"),
            ("Next →", true, "Next box"),
        ] {
            let button = nav_key(key, name);
            button.connect_clicked(glib::clone!(@weak c => move |_| {
                if let Some(g) = c.behavior() { g.navigate(&c, forward); }
                Self::focus_map_after_pointer_selection(&c);
            }));
            box_nav.pack_start(&button, false, false, 0);
            box_keys.push((forward, button));
        }
        let step_position = label("Steps in box", "behavior-nav-label");
        c.changes
            .focus
            .navigation
            .pack_start(&step_position, false, false, 4);
        let mut step_keys = Vec::new();
        for (key, forward, name) in [("↑", false, "Previous step"), ("↓", true, "Next step")] {
            let button = nav_key(key, name);
            button.connect_clicked(glib::clone!(@weak c => move |_| {
                if let Some(g) = c.behavior() {g.navigate_step(&c,forward);}
                Self::focus_map_after_pointer_selection(&c);
            }));
            c.changes
                .focus
                .navigation
                .pack_start(&button, false, false, 0);
            step_keys.push((forward, button));
        }
        c.widget.pack_start(&header, false, false, 0);
        c.widget.reorder_child(&header, 0);
        for child in header.children() {
            child.show_all();
        }
        for child in map_tools.children() {
            child.show_all();
        }
        c.changes.focus.navigation.show_all();
        c.changes.focus.bind(c);
        let inspector = BehaviorInspector::new(c);
        detail.add_named(&inspector.widget, "file-review");
        inspector.widget.connect_visible_notify(
            glib::clone!(@weak c, @weak detail => move |widget| {
                let has_flow = c.flow.borrow().is_some();
                if !widget.is_visible() {
                    detail.set_visible_child_name("changes");
                }
                detail.set_visible(has_flow || widget.is_visible());
            }),
        );
        picker.connect_changed(glib::clone!(@weak c => move |p| {
            let Some(graph) = c.graph.get() else { return };
            if graph.syncing.get() { return }
            graph.legacy_picker.set_active(p.active());
        }));
        Self {
            header,
            map_tools: map_tools.clone(),
            legacy,
            picker,
            flow_position,
            next_flow,
            legacy_picker: legacy_picker.clone(),
            description,
            files,
            file_items: RefCell::default(),
            count,
            progress,
            pr_count,
            changed_boxes,
            evidence_section: RefCell::default(),
            box_keys,
            step_keys,
            step_position,
            navigation: RefCell::default(),
            scale,
            syncing: false.into(),
            selected: None.into(),
            cards: RefCell::default(),
            connectors: RefCell::default(),
            inspector,
        }
    }

    fn show_mode(&self, rich: bool) {
        self.header.set_visible(rich);
        self.map_tools.set_visible(rich);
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
        self.inspector.close();
    }

    pub(super) fn update_count(&self, c: &Canvas) {
        let flow = c.flow.borrow();
        let Some(f) = flow.as_ref() else { return };
        let current = c.graph_group.get();
        let next = c.next_unreviewed_flow();
        self.flow_position.set_visible(f.titles.len() > 1);
        self.flow_position
            .set_text(&format!("Flow {} of {}", current + 1, f.titles.len()));
        self.next_flow.set_visible(next.is_some());
        self.next_flow
            .set_tooltip_text(next.as_ref().map(|(_, title)| title.as_str()));
        let ids = self.file_indices(c, f);
        self.files.set_label(&format!("{} files", ids.len()));
        let seen = c.review.viewed.borrow();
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
            .review
            .box_changes
            .borrow()
            .reasons
            .keys()
            .filter(|key| !c.review.approved_boxes.borrow().contains(*key))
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
            self.progress.update(approved, total);
            let style = self.next_flow.style_context();
            if approved == total && next.is_some() && c.next_unapproved_evidence().is_none() {
                style.add_class("flow-next-ready");
            } else {
                style.remove_class("flow-next-ready");
            }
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
        let changes = c.review.box_changes.borrow();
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
            let ctx = card.widget.style_context();
            if approved {
                ctx.add_class("behavior-approved")
            } else {
                ctx.remove_class("behavior-approved")
            }
        }
        self.syncing.set(previous);
        drop(changes);
        drop(flow);
        c.sync_review_focus();
    }

    fn pending_callee(&self, c: &Canvas, caller: usize) -> Option<usize> {
        let flow = c.flow.borrow();
        let boxes = flow.as_ref()?.box_reviews.get(c.graph_group.get())?;
        let approved = c.review.approved_boxes.borrow();
        self.navigation.borrow().pending_callee(
            caller,
            approved.contains(&boxes.get(caller)?.key),
            |i| {
                let key = &boxes[i].key;
                c.review.box_changes.borrow().reasons.contains_key(key) && !approved.contains(key)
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

    pub(super) fn sync_navigation(&self, c: &Canvas) {
        if let Some(area) = self.connectors.borrow().as_ref() {
            area.queue_draw();
        }
        let target = self.selected.get();
        let inspecting_step = self.inspecting_step();
        let cards = self.cards.borrow();
        let picked = target.and_then(|(n, a)| cards.get(n).map(|card| (a, card.rows.len())));
        let single_step = inspecting_step && picked.is_some_and(|(_, len)| len == 1);
        let show_steps = !single_step && !c.has_evidence_focus();
        c.changes.focus.navigation.set_no_show_all(!show_steps);
        c.changes.focus.navigation.set_visible(show_steps);
        let position = match picked {
            Some((a, len)) if inspecting_step => format!("{} / {len}", a + 1),
            _ => String::new(),
        };
        self.step_position.set_text(&position);
        for (forward, b) in &self.box_keys {
            let within_flow = self.neighbor(c, *forward).is_some();
            let across_flows = !within_flow && c.adjacent_flow(*forward, true).is_some();
            b.set_sensitive(within_flow || across_flows);
            b.set_tooltip_text(Some(match (*forward, across_flows) {
                (true, true) => "Next flow (→)",
                (true, false) => "Next box (→)",
                (false, true) => "Previous flow (←)",
                (false, false) => "Previous box (←)",
            }));
        }
        for (forward, b) in &self.step_keys {
            let within_box = self.neighbor_step(*forward).is_some();
            b.set_sensitive(
                within_box
                    || self.neighbor(c, *forward).is_some()
                    || c.adjacent_flow(*forward, true).is_some(),
            );
            b.set_tooltip_text(Some(match (*forward, within_box) {
                (true, true) => "Next step (↓)",
                (false, true) => "Previous step (↑)",
                (true, false) => "Next review item (↓)",
                (false, false) => "Previous review item (↑)",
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
                if inspecting_step && card.rows.len() > 1 && target == Some((n, a)) {
                    ctx.add_class("behavior-selected")
                } else {
                    ctx.remove_class("behavior-selected")
                }
            }
        }
        c.sync_review_focus();
    }

    fn select_box(&self, c: &Rc<Canvas>, n: usize) {
        self.select(c, n, 0, false);
        self.reveal(c, n);
    }

    fn review_changed_box(&self, c: &Rc<Canvas>) {
        let target = {
            let flow = c.flow.borrow();
            let Some(f) = flow.as_ref() else { return };
            let approved = c.review.approved_boxes.borrow();
            let mut locations = Vec::new();
            for (group, boxes) in f.box_reviews.iter().enumerate() {
                let Some(graph) = &f.graphs[group] else {
                    continue;
                };
                for (index, b) in boxes.iter().enumerate() {
                    if c.review.box_changes.borrow().reasons.contains_key(&b.key)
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
        c.clear_evidence_selection();
        c.clear_evidence_focus();
        let flow = c.flow.borrow();
        let group = c.graph_group.get();
        let Some(flow) = flow.as_ref() else { return };
        if let Some(node) = flow.graphs[group].as_ref().and_then(|g| g.nodes.get(n)) {
            if a >= node.anchors.len() {
                return;
            }
            self.selected.set(Some((n, a)));
            c.save_review_position(&flow.titles[group], &node.id, a);
            self.inspector.open(n, node, a);
            c.changes.focus_step(c, node, a);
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
        c.focus_evidence_file(file);
        c.changes.reveal(file);
    }

    fn focus_evidence(&self, c: &Canvas) {
        self.selected.set(None);
        self.sync_navigation(c);
    }

    pub(super) fn active_review_box(&self) -> Option<usize> {
        if self.inspector.widget.is_visible() && self.inspector.in_file_review() {
            return None;
        }
        self.selected.get().map(|(node, _)| node)
    }

    pub(super) fn next_unapproved_box(&self, c: &Canvas) -> Option<usize> {
        self.navigation
            .borrow()
            .next_pending(self.active_review_box(), |node| !c.box_approved(node))
    }

    pub(super) fn open_next_unapproved_box(&self, c: &Rc<Canvas>) {
        if let Some(node) = self.next_unapproved_box(c) {
            self.select(c, node, 0, true);
            Self::focus_map_after_pointer_selection(c);
        }
    }

    pub(super) fn chat_source_line(&self, c: &Canvas) -> Option<usize> {
        let (node, step) = self.selected.get()?;
        let flow = c.flow.borrow();
        let graph = flow.as_ref()?.graphs[c.graph_group.get()].as_ref()?;
        graph
            .nodes
            .get(node)?
            .anchors
            .get(step)
            .map(|anchor| anchor.line)
    }

    fn review_route(&self, c: &Canvas) -> Vec<ReviewStop> {
        self.navigation
            .borrow()
            .review_order
            .iter()
            .copied()
            .map(ReviewStop::Box)
            .chain(
                c.evidence_approvals
                    .borrow()
                    .iter()
                    .map(|card| ReviewStop::File(card.file)),
            )
            .collect()
    }

    fn neighbor(&self, c: &Canvas, forward: bool) -> Option<ReviewStop> {
        let current = self
            .selected
            .get()
            .map(|(node, _)| ReviewStop::Box(node))
            .or_else(|| {
                c.evidence_focus
                    .get()
                    .filter(|(group, _)| *group == c.graph_group.get())
                    .map(|(_, file)| ReviewStop::File(file))
            });
        self.neighbor_from(c, current, forward)
    }

    fn neighbor_from(
        &self,
        c: &Canvas,
        current: Option<ReviewStop>,
        forward: bool,
    ) -> Option<ReviewStop> {
        let route = self.review_route(c);
        let Some(current) = current.filter(|stop| route.contains(stop)) else {
            return route.first().copied();
        };
        let (from, to) = if forward { (0, 1) } else { (1, 0) };
        route
            .windows(2)
            .find(|pair| pair[from] == current)
            .map(|pair| pair[to])
    }

    fn open_review_stop(&self, c: &Rc<Canvas>, stop: ReviewStop, edge: StepEdge) {
        match stop {
            ReviewStop::Box(node) => match edge {
                StepEdge::First => self.select_box(c, node),
                StepEdge::Last => {
                    let Some(last) = self
                        .cards
                        .borrow()
                        .get(node)
                        .and_then(|card| card.rows.len().checked_sub(1))
                    else {
                        return;
                    };
                    self.select(c, node, last, true);
                }
            },
            ReviewStop::File(file) => self.open_review_file(c, file),
        }
    }

    pub(super) fn navigate(&self, c: &Rc<Canvas>, forward: bool) {
        self.navigate_review(c, forward, StepEdge::First);
    }

    pub(super) fn advance_after_box_approval(&self, c: &Rc<Canvas>, node: usize) {
        if let Some(stop) = self.neighbor_from(c, Some(ReviewStop::Box(node)), true) {
            self.open_review_stop(c, stop, StepEdge::First);
        } else {
            self.cross_flow_boundary(c, true, StepEdge::First);
        }
        c.focus_map();
    }

    fn navigate_review(&self, c: &Rc<Canvas>, forward: bool, edge: StepEdge) {
        if let Some(stop) = self.neighbor(c, forward) {
            self.open_review_stop(c, stop, edge);
        } else {
            self.cross_flow_boundary(c, forward, edge);
        }
    }

    fn cross_flow_boundary(&self, c: &Rc<Canvas>, forward: bool, edge: StepEdge) {
        let Some(group) = c.adjacent_flow(forward, true) else {
            return;
        };
        self.legacy_picker.set_active(Some(group as u32));
        c.focus_map();
        if forward {
            return;
        }
        let Some(graph) = c.behavior() else { return };
        if let Some(&last) = graph.review_route(c).last() {
            graph.open_review_stop(c, last, edge);
            if let ReviewStop::Box(node) = last {
                c.after_layout(move |c| {
                    if let Some(graph) = c.behavior().filter(|g| {
                        c.graph_group.get() == group && g.active_review_box() == Some(node)
                    }) {
                        match edge {
                            StepEdge::First => graph.reveal(c, node),
                            StepEdge::Last => graph.reveal_selected_row(c),
                        }
                    }
                });
            }
        }
    }

    fn inspecting_step(&self) -> bool {
        self.inspector.widget.is_visible()
            && !self.inspector.in_file_review()
            && !self.inspector.showing_revision()
    }

    fn neighbor_step(&self, forward: bool) -> Option<(usize, usize)> {
        let (n, a) = self.selected.get()?;
        let cards = self.cards.borrow();
        let len = cards.get(n)?.rows.len();
        let step = if !self.inspecting_step() {
            Some(a)
        } else if forward {
            (a + 1 < len).then_some(a + 1)
        } else {
            a.checked_sub(1)
        };
        step.map(|step| (n, step))
    }

    pub(super) fn navigate_step(&self, c: &Rc<Canvas>, forward: bool) {
        if let Some((n, step)) = self.neighbor_step(forward) {
            self.select(c, n, step, true);
        } else {
            let edge = if forward {
                StepEdge::First
            } else {
                StepEdge::Last
            };
            self.navigate_review(c, forward, edge);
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

    fn zoom_to_box(&self, c: &Rc<Canvas>, node: usize, step: usize) {
        let group = c.graph_group.get();
        c.invalidate_camera_restore();
        self.select(c, node, step, false);
        let zoom = c.zoom.get().max(super::input::ITEM_FOCUS_ZOOM);
        if zoom > c.zoom.get() {
            c.zoom.set(zoom);
            c.render();
        }
        c.focus_map();
        c.after_layout(move |c| {
            if c.graph_group.get() == group {
                if let Some(card) = c
                    .behavior()
                    .and_then(|g| g.cards.borrow().get(node).map(|card| card.rect))
                {
                    c.center_rect(card);
                }
            }
        });
    }
}

impl Canvas {
    pub fn chat_flow_context(&self) -> Option<serde_json::Value> {
        use serde_json::json;

        let flow = self.flow.borrow();
        let flow = flow.as_ref()?;
        let group = self.graph_group.get();
        let title = flow.titles.get(group)?;
        let graph = flow.graphs.get(group)?.as_ref();
        let selected = self.graph.get().and_then(|view| view.selected.get());
        let focused = selected.and_then(|(node, step)| {
            let node = graph?.nodes.get(node)?;
            let statement = node.anchors.get(step)?;
            Some((
                node.id.as_str(),
                json!({
                    "id": node.id, "title": node.title, "summary": node.summary,
                    "file": node.file, "step_number": step + 1,
                    "step": {
                        "line": statement.line, "side": statement.side,
                        "explanation": statement.show,
                    },
                }),
            ))
        });
        let (diagram, diagram_truncated) = graph.map_or((None, false), |graph| {
            graph.chat_diagram(focused.as_ref().map(|(id, _)| *id))
        });
        Some(json!({
            "title": title,
            "description": flow.descriptions.get(group).and_then(Option::as_ref),
            "focused_box": focused.map(|(_, box_context)| box_context),
            "diagram": diagram,
            "diagram_truncated": diagram_truncated,
        }))
    }

    pub(super) fn next_unreviewed_flow(&self) -> Option<(usize, String)> {
        let flow = self.flow.borrow();
        let flow = flow.as_ref()?;
        let current = self.graph_group.get();
        let approved = self.review.approved_boxes.borrow();
        let (group, _) = flow
            .box_reviews
            .iter()
            .enumerate()
            .filter(|(index, boxes)| {
                *index != current && boxes.iter().any(|b| !approved.contains(&b.key))
            })
            .min_by_key(|(index, _)| (*index <= current, *index))?;
        let title = &flow.titles[group];
        Some((
            group,
            title
                .split_once(" · ")
                .map_or(title.as_str(), |(text, _)| text)
                .into(),
        ))
    }

    pub(super) fn open_next_unreviewed_flow(self: &Rc<Self>) {
        if let (Some((group, _)), Some(graph)) = (self.next_unreviewed_flow(), self.graph.get()) {
            graph.legacy_picker.set_active(Some(group as u32));
            if let Some(graph) = self.behavior() {
                if graph
                    .active_review_box()
                    .is_none_or(|node| self.box_approved(node))
                {
                    graph.open_next_unapproved_box(self);
                }
            }
            self.focus_map();
        }
    }

    fn save_review_position(&self, flow: &str, node: &str, step: usize) {
        if let Err(error) =
            super::review_position::ReviewPosition::save(&self.position_path, flow, node, step)
        {
            eprintln!("Could not save review position: {error}");
        }
    }

    pub(super) fn focused_review_file(&self) -> Option<usize> {
        if let Some((group, file)) = self.evidence_focus.get() {
            if group == self.graph_group.get() {
                return Some(file);
            }
        }
        let (node, _) = self.behavior()?.selected.get()?;
        let flow = self.flow.borrow();
        let node = flow.as_ref()?.graphs[self.graph_group.get()]
            .as_ref()?
            .nodes
            .get(node)?;
        self.paths.get(&node.file).copied().or_else(|| {
            self.files
                .iter()
                .position(|file| file.old_path == node.file)
        })
    }

    pub(super) fn sync_review_focus(&self) {
        let Some(graph) = self.behavior() else { return };
        let (node, step) = graph
            .selected
            .get()
            .map_or((None, 0), |(node, step)| (Some(node), step));
        let flow = self.flow.borrow();
        let node = node.and_then(|node| {
            flow.as_ref()?.graphs[self.graph_group.get()]
                .as_ref()?
                .nodes
                .get(node)
        });
        self.changes.focus.update(self, node, step);
    }
    fn adjacent_flow(&self, forward: bool, with_boxes: bool) -> Option<usize> {
        let flow = self.flow.borrow();
        let flow = flow.as_ref()?;
        let current = self.graph_group.get();
        let mut candidates = flow.graphs.iter().enumerate().filter_map(|(index, graph)| {
            let in_direction = if forward {
                index > current
            } else {
                index < current
            };
            (in_direction && (!with_boxes || graph.is_some())).then_some(index)
        });
        if forward {
            candidates.next()
        } else {
            candidates.next_back()
        }
    }

    pub fn navigate_flow(&self, forward: bool) -> bool {
        if !self.shows_flow() {
            return false;
        }
        if let Some(next) = self.adjacent_flow(forward, false) {
            self.graph
                .get()
                .expect("canvas initialized")
                .legacy_picker
                .set_active(Some(next as u32));
        }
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
        self.review
            .reconcile(&flow, &self.files)
            .map_err(|e| e.to_string())?;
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
        self.feedback.clear();
        self.evidence_shortcut.take();
        self.clear_evidence_focus();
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
        self.changes.focus.set_visible(graph.is_some());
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
