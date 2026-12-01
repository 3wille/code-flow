//! Draw the assigned changes that have no statement row of their own.
use super::*;
use crate::widgets::display_text;

impl BehaviorGraph {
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
        self.evidence_jump.set_visible(section.is_some());
        let Some((section, count, right, bottom)) = section else {
            return (graph_width, graph_height);
        };
        self.evidence_start.set((f64::from(graph_width), 0.));
        self.evidence_jump
            .set_label(&format!("Other changes · {count} files"));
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
        .map(|(_, _, right, bottom)| (f64::from(right), f64::from(bottom)))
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
) -> Option<(gtk::Box, usize, i32, i32)> {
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
    section.pack_start(&header, false, false, 0);
    let direct: usize = changes.files.iter().map(|f| f.direct_lines).sum();
    let total = changes.additions + changes.deletions;
    let count = label(
        &format!(
            "{} changed lines shown here · {direct} at diagram steps",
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
        card.pack_start(&name, false, false, 0);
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
            let offset = hunk.start;
            let id = entry.file;
            button.connect_clicked(
                glib::clone!(@weak c => move |_| c.changes.reveal_patch(id, offset)),
            );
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
    section.show_all();
    let width = card_width * columns as i32 + px(10.) * (columns as i32 - 1);
    let height = section.preferred_height_for_width(width).1;
    section.set_size_request(width, height);
    Some((
        section,
        file_count,
        x + width + px(12.),
        y + height + px(12.),
    ))
}
