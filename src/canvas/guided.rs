use super::Canvas;
use crate::theme;
use gtk::prelude::*;
use gtk::Orientation::{Horizontal as H, Vertical as V};
use std::rc::Rc;

fn label(value: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(value));
    label.set_xalign(0.0);
    if !class.is_empty() {
        theme::style(&label, class);
    }
    label
}

fn step_files(positions: &[(usize, usize, usize)], group: usize, step: usize) -> Vec<usize> {
    let mut files: Vec<_> = positions
        .iter()
        .enumerate()
        .filter(|(_, (g, s, _))| *g == group && *s == step)
        .map(|(index, (_, _, order))| (*order, index))
        .collect();
    files.sort_unstable();
    files.into_iter().map(|(_, index)| index).collect()
}

fn scroll() -> gtk::ScrolledWindow {
    let pane = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    pane.set_overlay_scrolling(false);
    theme::style(&pane, "review-scroll");
    pane
}

impl Canvas {
    pub(super) fn install_guide(self: &Rc<Self>) {
        for child in self.widget.children() {
            child.hide();
            child.set_no_show_all(true);
        }
        let root = gtk::Box::new(V, 12);
        root.set_margin_start(18);
        root.set_margin_end(18);
        root.set_margin_top(8);
        root.set_margin_bottom(12);
        self.widget.pack_start(&root, true, true, 0);
        self.guided.replace(Some(root));
        self.show_guide(0, 0, 0);
    }

    pub(super) fn show_guide(self: &Rc<Self>, group: usize, step: usize, order: usize) {
        let guide = self.guided.borrow();
        let Some(root) = guide.as_ref() else { return };
        let state = self.flow.borrow();
        let Some(flow) = state.as_ref() else { return };
        let files = step_files(&flow.positions, group, step);
        let index = files[order];
        self.active.set(Some(index));
        self.selection.take();
        for child in root.children() {
            root.remove(&child);
        }
        let group_total = flow.positions.iter().filter(|p| p.0 == group).count();
        let viewed = self.viewed.borrow();
        let group_seen = viewed
            .iter()
            .filter(|&&i| flow.positions[i].0 == group)
            .count();
        let step_count = flow.steps[group].len();
        let toolbar = gtk::Box::new(H, 12);
        toolbar.pack_start(&label("Guided review", "guide-title"), false, false, 0);
        let picker = gtk::ComboBoxText::new();
        for title in &flow.titles {
            let short = title.split(" · ").next().unwrap_or(title);
            picker.append_text(short);
        }
        // Constrain the renderer so very long authored flow names still fit small windows.
        for cell in gtk::prelude::CellLayoutExt::cells(&picker) {
            if let Ok(text) = cell.downcast::<gtk::CellRendererText>() {
                text.set_ellipsize(pango::EllipsizeMode::End);
                text.set_max_width_chars(42);
            }
        }
        picker.set_active(Some(group as u32));
        picker.set_tooltip_text(Some(&flow.titles[group]));
        picker.connect_changed(glib::clone!(@weak self as canvas => move |pick| {
            if let Some(g) = pick.active() { canvas.show_guide(g as usize, 0, 0); }
        }));
        toolbar.pack_start(&picker, false, false, 0);
        let flow_progress = label(
            &format!("{group_seen} of {group_total} files viewed"),
            "muted",
        );
        toolbar.pack_end(&flow_progress, false, false, 0);
        root.pack_start(&toolbar, false, false, 0);

        let intro = gtk::Box::new(V, 6);
        theme::style(&intro, "guide-intro");
        let navigation = gtk::Box::new(H, 6);
        navigation.pack_start(
            &label(&format!("STEP {} OF {}", step + 1, step_count), "eyebrow"),
            false,
            false,
            0,
        );
        let back = gtk::Button::with_label("Previous step");
        let next = gtk::Button::with_label("Next step");
        theme::style(&next, "primary");
        back.set_sensitive(step > 0);
        next.set_sensitive(step + 1 < step_count);
        back.connect_clicked(glib::clone!(@weak self as canvas => move |_| {
            if step > 0 { canvas.show_guide(group, step - 1, 0); }
        }));
        next.connect_clicked(glib::clone!(@weak self as canvas => move |_| {
            if step + 1 < step_count { canvas.show_guide(group, step + 1, 0); }
        }));
        navigation.pack_end(&next, false, false, 0);
        navigation.pack_end(&back, false, false, 0);
        intro.pack_start(&navigation, false, false, 0);
        let purpose = &flow.steps[group][step];
        let (method, action) = purpose.split_once(" · ").unwrap_or((purpose, ""));
        let heading = label(method, "guide-method");
        heading.set_line_wrap(true);
        intro.pack_start(&heading, false, false, 0);
        if !action.is_empty() {
            let summary = label(action, "guide-summary");
            summary.set_line_wrap(true);
            intro.pack_start(&summary, false, false, 0);
        }
        if let Some(parent) = flow.parents[group][step] {
            let caller = flow.steps[group][parent].split(" · ").next().unwrap_or("");
            let context = label(&format!("Called by {caller}"), "muted");
            intro.pack_start(&context, false, false, 0);
        }
        let bar = gtk::ProgressBar::new();
        bar.set_fraction((step + 1) as f64 / step_count as f64);
        intro.pack_start(&bar, false, false, 2);
        root.pack_start(&intro, false, false, 0);

        let body = gtk::Paned::new(H);
        let rail = gtk::Box::new(V, 8);
        rail.pack_start(
            &label(
                &format!("Files in this step ({})", files.len()),
                "guide-title",
            ),
            false,
            false,
            0,
        );
        let file_scroll = scroll();
        file_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        let list = gtk::ListBox::new();
        let mut selected = None;
        for (n, &i) in files.iter().enumerate() {
            let source = &self.files[i];
            let (dir, name) = source.path.rsplit_once('/').unwrap_or(("", &source.path));
            let item = gtk::ListBoxRow::new();
            item.set_tooltip_text(Some(&source.path));
            let item_box = gtk::Box::new(V, 3);
            theme::style(&item_box, "file-row");
            let name = label(
                &format!("{}{}", if viewed.contains(&i) { "✓ " } else { "" }, name),
                "",
            );
            name.set_ellipsize(pango::EllipsizeMode::Middle);
            name.set_max_width_chars(30);
            item_box.pack_start(&name, false, false, 0);
            let dir = label(dir, "muted");
            dir.set_ellipsize(pango::EllipsizeMode::Start);
            dir.set_max_width_chars(30);
            item_box.pack_start(&dir, false, false, 0);
            item.add(&item_box);
            list.add(&item);
            if n == order {
                selected = Some(item);
            }
        }
        list.select_row(selected.as_ref());
        list.connect_row_selected(glib::clone!(@weak self as canvas => move |_, row| {
            if let Some(row) = row {
                let n = row.index() as usize;
                if n != order { canvas.show_guide(group, step, n); }
            }
        }));
        file_scroll.add(&list);
        rail.pack_start(&file_scroll, true, true, 0);
        rail.set_margin_end(12);
        body.pack1(&rail, false, false);
        body.set_position(290);

        let reader = gtk::Box::new(V, 6);
        reader.set_margin_start(12);
        let source = &self.files[index];
        let (dir, name) = source.path.rsplit_once('/').unwrap_or(("", &source.path));
        let header = gtk::Box::new(H, 8);
        let filename = label(name, "guide-title");
        filename.set_ellipsize(pango::EllipsizeMode::Middle);
        header.pack_start(&filename, true, true, 0);
        let checked = gtk::CheckButton::with_label("Viewed");
        checked.set_active(viewed.contains(&index));
        checked.connect_toggled(glib::clone!(@weak self as canvas => move |check| {
            canvas.set_viewed(index, check.is_active());
        }));
        header.pack_end(&checked, false, false, 0);
        reader.pack_start(&header, false, false, 0);
        let path = label(dir, "muted");
        path.set_ellipsize(pango::EllipsizeMode::Start);
        path.set_tooltip_text(Some(&source.path));
        reader.pack_start(&path, false, false, 0);
        let patch = &self.patches[index];
        let view = gtk::TextView::new();
        view.set_editable(false);
        view.set_monospace(true);
        view.set_left_margin(8);
        view.set_right_margin(8);
        view.set_top_margin(8);
        view.set_pixels_above_lines(2);
        view.set_pixels_below_lines(2);
        Self::style_patch_tags(&view);
        view.connect_style_updated(Self::style_patch_tags);
        let buffer = view.buffer().unwrap();
        buffer.set_text(&patch.content);
        for (tag, start, end) in &patch.ranges {
            buffer.apply_tag_by_name(
                tag,
                &buffer.iter_at_offset(*start),
                &buffer.iter_at_offset(*end),
            );
        }
        let patch_scroll = scroll();
        patch_scroll.add(&view);
        reader.pack_start(&patch_scroll, true, true, 0);
        body.pack2(&reader, true, false);
        root.pack_start(&body, true, true, 0);
        root.show_all();
    }
}

#[cfg(test)]
mod tests {
    use super::step_files;

    #[test]
    fn shows_only_files_owned_by_step_in_flowgen_order() {
        let positions = [(0, 1, 0), (0, 0, 2), (1, 0, 0), (0, 0, 0), (0, 0, 1)];
        assert_eq!(step_files(&positions, 0, 0), [3, 4, 1]);
        assert_eq!(step_files(&positions, 1, 0), [2]);
    }
}
