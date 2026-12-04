//! Draw the assigned changes that have no statement row of their own.
use super::*;
use crate::widgets::display_text;

use super::evidence_review::{BlockSelection, EvidenceApproval, EvidenceShortcut};

impl BehaviorGraph {
    pub(in crate::canvas) fn open_review_file(&self, c: &Rc<Canvas>, file: usize) {
        let group = c.graph_group.get();
        c.focus_evidence_file(file);
        let flow = c.flow.borrow();
        let hunk = flow.as_ref().and_then(|flow| {
            flow.changes.groups[group]
                .files
                .iter()
                .find(|entry| entry.file == file)?
                .evidence
                .first()
        });
        if let Some(hunk) = hunk {
            c.evidence_excerpt.set(Some((file, hunk.start)));
            c.changes.reveal_patch(file, hunk.start, &hunk.rows);
        } else {
            c.changes.reveal(file);
        }
        c.after_layout(move |c| {
            if c.evidence_focus.get() != Some((group, file)) {
                return;
            }
            let card = c
                .evidence_approvals
                .borrow()
                .iter()
                .find(|card| card.file == file)
                .and_then(|card| card.card.upgrade());
            if let Some(card) = card {
                if let Some((x, y)) = card.translate_coordinates(&*c.board.borrow(), 0, 0) {
                    // GtkLayout translates child coordinates through its scrolled bin window.
                    let (left, top) = c.viewport();
                    c.center_rect(Rect {
                        x: left + f64::from(x),
                        y: top + f64::from(y),
                        w: card.allocated_width().into(),
                        h: card.allocated_height().into(),
                    });
                }
            }
        });
    }

    pub(super) fn draw_evidence(
        &self,
        c: &Rc<Canvas>,
        flow: &ReviewFlow,
        board: &gtk::Layout,
        graph_width: i32,
        graph_height: i32,
        css: &gtk::CssProvider,
    ) -> (i32, i32) {
        let z = c.zoom.get();
        let x = graph_width + (16. * z).round() as i32;
        let section = place_evidence(c, flow, board, x, z, css);
        let Some((section, right, bottom)) = section else {
            return (graph_width, graph_height);
        };
        self.evidence_section.replace(Some(section));
        (right, graph_height.max(bottom))
    }
}

impl Canvas {
    pub(in crate::canvas) fn place_graphless_changes(
        self: &Rc<Self>,
        flow: &ReviewFlow,
        board: &gtk::Layout,
        z: f64,
    ) -> (f64, f64) {
        place_evidence(
            self,
            flow,
            board,
            (16. * z).round() as i32,
            z,
            &scale_styles(z),
        )
        .map(|(_, right, bottom)| (f64::from(right), f64::from(bottom)))
        .unwrap_or_default()
    }
}

fn place_evidence(
    c: &Rc<Canvas>,
    flow: &ReviewFlow,
    board: &gtk::Layout,
    x: i32,
    z: f64,
    css: &gtk::CssProvider,
) -> Option<(gtk::Box, i32, i32)> {
    c.evidence_approvals.borrow_mut().clear();
    let group = c.graph_group.get();
    let changes = &flow.changes.groups[group];
    let files: Vec<_> = changes
        .files
        .iter()
        .filter(|f| !f.evidence.is_empty())
        .collect();
    let file_count = files.len();
    if file_count == 0 {
        return None;
    }
    let px = |n: f64| (n * z).round().max(1.) as i32;
    let y = px(24.);
    let section = gtk::Box::new(V, px(8.));
    let heading = if flow.graphs[group].is_some() {
        "Other changes in this flow"
    } else {
        &flow.titles[group]
    };
    let header = label(heading, "behavior-title");
    style(&header, css);
    let toolbar = gtk::Box::new(H, px(8.));
    toolbar.pack_start(&header, false, false, 0);
    let approve_selected = crate::widgets::button("Approve selected (0)");
    approve_selected.set_sensitive(false);
    approve_selected.set_tooltip_text(Some("Approve the selected blocks (Space or V)"));
    toolbar.pack_start(&approve_selected, false, false, 0);
    section.pack_start(&toolbar, false, false, 0);
    let direct: usize = changes.files.iter().map(|f| f.direct_lines).sum();
    let total = changes.additions + changes.deletions;
    let count = label(
        &format!(
            "{} changed lines shown here · {direct} covered by flow cards",
            total - direct
        ),
        "behavior-path",
    );
    style(&count, css);
    section.pack_start(&count, false, false, 0);
    let grid = gtk::Grid::new();
    grid.set_column_spacing(px(10.) as u32);
    grid.set_row_spacing(px(10.) as u32);
    section.pack_start(&grid, false, false, 0);
    let columns = files.len().min(2);
    let card_width = px(384.);
    let review_rows: Vec<(usize, Rc<[usize]>)> = files
        .iter()
        .map(|entry| {
            (
                entry.file,
                entry.evidence_review_rows(&c.patches[entry.file]).into(),
            )
        })
        .collect();
    let selection = Rc::new(RefCell::new(BlockSelection::default()));
    let selections = Rc::new(RefCell::new(Vec::<glib::WeakRef<gtk::ToggleButton>>::new()));
    let updating_selection = Rc::new(Cell::new(false));
    c.evidence_shortcut.replace(Some(EvidenceShortcut {
        action: approve_selected.downgrade(),
        selection: selection.clone(),
        controls: selections.clone(),
        updating: updating_selection.clone(),
    }));
    approve_selected.connect_clicked(
        glib::clone!(@weak c, @strong selection, @strong review_rows => move |_| {
            let selected = selection.borrow();
            for (index, (file, rows)) in review_rows.iter().enumerate() {
                if selected.selected.contains(&index) {
                    c.set_review_rows(*file, rows, true);
                }
            }
        }),
    );
    let mut cards = Vec::with_capacity(file_count);
    for (i, entry) in files.into_iter().enumerate() {
        let file = &c.files[entry.file];
        let card = gtk::Box::new(V, px(4.));
        theme::style(&card, "behavior-node");
        card.set_valign(gtk::Align::Start);
        card.set_size_request(card_width, -1);
        let name = label(&display_text(&file.path), "behavior-path");
        style(&name, css);
        name.set_ellipsize(pango::EllipsizeMode::Middle);
        name.set_max_width_chars(1);
        name.set_tooltip_text(Some(&display_text(&file.path)));
        let file_header = gtk::Box::new(H, px(4.));
        let select = super::super::review_widgets::selection_dot(&format!(
            "Select changes in {}",
            file.path
        ));
        let (file_index, rows) = &review_rows[i];
        select.set_sensitive(!rows.is_empty());
        selections.borrow_mut().push(select.downgrade());
        select.connect_clicked(glib::clone!(@weak c, @strong selection, @strong selections, @strong updating_selection, @weak approve_selected => move |_| {
            if updating_selection.get() {
                return;
            }
            let modifiers = gtk::current_event_state().unwrap_or_else(gdk::ModifierType::empty);
            let mut selected = selection.borrow_mut();
            selected.select(i, modifiers.contains(gdk::ModifierType::SHIFT_MASK),
                modifiers.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::META_MASK | gdk::ModifierType::SUPER_MASK));
            updating_selection.set(true);
            for (index, control) in selections.borrow().iter().enumerate() {
                if let Some(control) = control.upgrade() {
                    let active = control.is_sensitive() && selected.selected.contains(&index);
                    if !control.is_sensitive() {
                        selected.selected.remove(&index);
                    }
                    control.set_active(active);
                }
            }
            updating_selection.set(false);
            let count = selected.selected.len();
            approve_selected.set_label(&format!("Approve selected ({count})"));
            approve_selected.set_sensitive(count > 0);
            if count > 0 {
                c.clear_evidence_focus();
                if let Some(graph) = c.behavior() {
                    graph.focus_evidence(&c);
                }
            }
            BehaviorGraph::focus_map_after_pointer_selection(&c);
        }));
        file_header.pack_start(&select, false, false, 0);
        file_header.pack_start(&name, true, true, 0);
        let approval = if !rows.is_empty() {
            let approve = super::super::review_widgets::approval(
                &format!("Approve changes in {}", file.path),
                "Approve the changes shown in this block",
            );
            if let Some(child) = approve.child() {
                style(&child, css);
            }
            let file = *file_index;
            let rows = rows.clone();
            approve.connect_toggled(glib::clone!(@weak c => move |button| {
                let approved = rows.iter().all(|row| c.review.approved.borrow()[file].contains(row));
                if button.is_active() && !approved {
                    c.focus_evidence_file(file);
                    c.set_review_rows(file, &rows, true);
                } else if approved && !button.is_active() {
                    button.set_active(true);
                }
            }));
            file_header.pack_end(&approve, false, false, 0);
            Some(approve.downgrade())
        } else {
            None
        };
        cards.push((
            i % columns,
            EvidenceApproval {
                file: *file_index,
                rows: rows.clone(),
                button: approval,
                card: card.downgrade(),
            },
        ));
        card.pack_start(&file_header, false, false, 0);
        if let Some(role) = flow
            .file_roles
            .get(&file.path)
            .filter(|_| flow.positions[entry.file].0 == group)
        {
            let purpose = label(&display_text(role), "behavior-summary");
            purpose.set_line_wrap(true);
            purpose.set_line_wrap_mode(pango::WrapMode::WordChar);
            purpose.set_max_width_chars(1);
            style(&purpose, css);
            card.pack_start(&purpose, false, false, 0);
        }
        let patches = gtk::Box::new(V, px(3.));
        for hunk in &entry.evidence {
            let mut preview = hunk.caption.clone();
            for range in &hunk.rows {
                preview.push('\n');
                preview.push_str(file.patch[range.clone()].trim_end_matches('\n'));
            }
            let button = gtk::Button::new();
            theme::style(&button, "behavior-row");
            let excerpt = label(&display_text(&preview), "behavior-path");
            style(&excerpt, css);
            button.add(&excerpt);
            button.set_tooltip_text(Some("Show this change with context in the diff"));
            if let Some(accessible) = button.accessible() {
                accessible.set_name(&display_text(&format!(
                    "Show patch in {} at {}",
                    file.path, hunk.caption
                )));
            }
            let offset = hunk.start;
            let rows = hunk.rows.clone();
            let id = entry.file;
            button.connect_clicked(glib::clone!(@weak c => move |_| {
                c.focus_evidence_file(id);
                c.evidence_excerpt.set(Some((id, offset)));
                c.changes.reveal_patch(id, offset, &rows);
                BehaviorGraph::focus_map_after_pointer_selection(&c);
            }));
            patches.pack_start(&button, false, false, 0);
        }
        let scroll = crate::widgets::scroll(&patches);
        scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
        scroll.set_overlay_scrolling(false);
        scroll.set_max_content_height(px(136.));
        scroll.set_propagate_natural_height(true);
        card.pack_start(&scroll, true, true, 0);
        grid.attach(&card, (i % columns) as i32, (i / columns) as i32, 1, 1);
    }
    board.put(&section, x, y);
    // The file cards are read from top to bottom in each visible column.
    cards.sort_by_key(|(column, _)| *column);
    c.evidence_approvals
        .replace(cards.into_iter().map(|(_, card)| card).collect());
    c.sync_evidence_approvals();
    section.show_all();
    let width = card_width * columns as i32 + px(10.) * (columns as i32 - 1);
    let height = section.preferred_height_for_width(width).1;
    section.set_size_request(width, height);
    Some((section, x + width + px(12.), y + height + px(12.)))
}
