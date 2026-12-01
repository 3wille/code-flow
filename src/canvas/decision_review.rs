use super::{is_spec, review_flow::ReviewFlow, Canvas};
use gtk::{
    prelude::*,
    Orientation::{Horizontal as H, Vertical as V},
};
use std::{
    cell::Cell,
    rc::{Rc, Weak},
};

fn method(purpose: &str) -> &str {
    purpose.split_once(" · ").map_or(purpose, |(name, _)| name)
}

fn caller_choices(parents: &[Option<usize>]) -> Vec<(usize, usize)> {
    let mut counts = vec![0; parents.len()];
    for &caller in parents.iter().flatten() {
        counts[caller] += 1;
    }
    let mut choices: Vec<_> = counts
        .into_iter()
        .enumerate()
        .filter(|(_, count)| *count > 0)
        .collect();
    choices.sort_by_key(|(index, count)| (std::cmp::Reverse(*count), *index));
    choices
}

fn rows(parents: &[Option<usize>], caller: Option<usize>) -> Vec<usize> {
    (0..parents.len())
        .filter(|&i| caller.is_none() || parents[i] == caller)
        .collect()
}

fn label(value: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(value));
    l.set_xalign(0.);
    l.set_ellipsize(pango::EllipsizeMode::End);
    l.set_width_chars(1);
    l.set_tooltip_text(Some(value));
    crate::theme::style(&l, class);
    l
}

fn combo() -> gtk::ComboBoxText {
    let c = gtk::ComboBoxText::new();
    for r in c.cells() {
        if let Ok(text) = r.downcast::<gtk::CellRendererText>() {
            text.set_max_width_chars(46);
            text.set_ellipsize(pango::EllipsizeMode::End);
        }
    }
    c
}

fn pane() -> gtk::ScrolledWindow {
    let s = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    s.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    s.set_overlay_scrolling(false);
    s
}

fn columns(values: [&str; 3], class: &str) -> gtk::Box {
    let grid = gtk::Box::new(H, 14);
    grid.set_homogeneous(true);
    for value in values {
        grid.pack_start(&label(value, class), true, true, 0);
    }
    grid
}

pub(super) struct BranchReview {
    canvas: Weak<Canvas>,
    root: gtk::Box,
    group: Cell<usize>,
    caller: Cell<Option<usize>>,
    step: Cell<Option<usize>>,
    file: Cell<Option<usize>>,
}

impl BranchReview {
    pub fn attach(c: &Rc<Canvas>) -> Rc<Self> {
        for child in c.widget.children() {
            child.set_no_show_all(true);
            child.hide();
        }
        let root = gtk::Box::new(V, 10);
        root.set_margin_start(16);
        root.set_margin_end(16);
        root.set_margin_bottom(12);
        c.widget.pack_start(&root, true, true, 0);
        let r = Rc::new(Self {
            canvas: Rc::downgrade(c),
            root,
            group: Cell::new(0),
            caller: Cell::new(None),
            step: Cell::new(None),
            file: Cell::new(None),
        });
        r.change_group(0);
        r
    }

    fn change_group(self: &Rc<Self>, g: usize) {
        let Some(c) = self.canvas.upgrade() else {
            return;
        };
        let flow = c.flow.borrow();
        let Some(f) = flow.as_ref() else { return };
        self.group.set(g);
        self.change_caller(caller_choices(&f.parents[g]).first().map(|p| p.0));
    }

    fn change_caller(self: &Rc<Self>, caller: Option<usize>) {
        self.caller.set(caller);
        self.step.set(None);
        self.file.set(None);
        self.draw();
    }

    pub fn open(self: &Rc<Self>, file: usize) {
        let Some(c) = self.canvas.upgrade() else {
            return;
        };
        let flow = c.flow.borrow();
        let Some(f) = flow.as_ref() else { return };
        let (g, step, _) = f.positions[file];
        if self.group.get() != g || self.step.get() != Some(step) {
            self.caller.set(f.parents[g][step]);
        }
        self.group.set(g);
        self.step.set(Some(step));
        self.file.set(Some(file));
        self.draw();
    }

    pub fn draw(self: &Rc<Self>) {
        let Some(c) = self.canvas.upgrade() else {
            return;
        };
        let flow = c.flow.borrow();
        let Some(f) = flow.as_ref() else { return };
        let g = self.group.get();
        let caller = self.caller.get();
        let visible = rows(&f.parents[g], caller);
        let Some(step) = self.step.get().or_else(|| visible.first().copied()) else {
            return;
        };
        self.step.set(Some(step));
        for child in self.root.children() {
            self.root.remove(&child);
        }

        let nav = gtk::Box::new(H, 12);
        nav.pack_start(&gtk::Label::new(Some("Flow")), false, false, 0);
        let groups = combo();
        for title in &f.titles {
            groups.append_text(title);
        }
        groups.set_active(Some(g as u32));
        groups.connect_changed(glib::clone!(@weak self as r => move |w| {
            if let Some(i) = w.active() { r.change_group(i as usize); }
        }));
        nav.pack_start(&groups, true, true, 0);
        nav.pack_start(&gtk::Label::new(Some("Call site")), false, false, 0);
        let callers = combo();
        callers.append(Some("all"), "All steps");
        for (idx, count) in caller_choices(&f.parents[g]) {
            callers.append(
                Some(&idx.to_string()),
                &format!("{}  ({count})", method(&f.steps[g][idx])),
            );
        }
        callers.set_active_id(Some(
            &caller.map_or_else(|| "all".into(), |i| i.to_string()),
        ));
        callers.connect_changed(glib::clone!(@weak self as r => move |w| {
            r.change_caller(w.active_id().and_then(|id| id.parse().ok()));
        }));
        nav.pack_start(&callers, false, false, 0);
        self.root.pack_start(&nav, false, false, 0);
        let heading = gtk::Box::new(H, 12);
        let title = caller.map_or_else(
            || "All flow steps".into(),
            |i| format!("Calls from {}", method(&f.steps[g][i])),
        );
        heading.pack_start(&label(&title, "branch-title"), true, true, 0);
        let n = f.positions.iter().filter(|p| p.0 == g).count();
        heading.pack_end(
            &gtk::Label::new(Some(&format!("{n} files in flow"))),
            false,
            false,
            0,
        );
        self.root.pack_start(&heading, false, false, 0);
        if let Some((_, summary)) = caller.and_then(|i| f.steps[g][i].split_once(" · ")) {
            self.root
                .pack_start(&label(summary, "branch-summary"), false, false, 0);
        }

        let split = gtk::Paned::new(V);
        let table = gtk::Box::new(V, 3);
        let headers = columns(
            ["INPUT OR CONDITION", "CALLED METHOD", "RETURNED TO CALLER"],
            "branch-key",
        );
        crate::theme::style(&headers, "branch-table-head");
        table.pack_start(&headers, false, false, 0);
        let body = gtk::Box::new(V, 2);
        let scroll = pane();
        scroll.add(&body);
        table.pack_start(&scroll, true, true, 0);
        let mut active_row = None;
        for idx in visible {
            let call = f.call_labels[g][idx].as_deref().unwrap_or_else(|| {
                if f.parents[g][idx].is_none() {
                    "Flow entry"
                } else {
                    "—"
                }
            });
            let name = method(&f.steps[g][idx]);
            let row = gtk::Button::new();
            if let Some(a) = row.accessible() {
                a.set_name(name);
            }
            let grid = columns(
                [
                    call,
                    name,
                    f.return_labels[g][idx].as_deref().unwrap_or("—"),
                ],
                "branch-cell",
            );
            row.add(&grid);
            crate::theme::style(
                &row,
                if idx == step {
                    "branch-selected"
                } else {
                    "branch-row"
                },
            );
            row.connect_clicked(glib::clone!(@weak self as r => move |_| {
                r.step.set(Some(idx)); r.file.set(None); r.draw();
            }));
            body.pack_start(&row, false, false, 0);
            if idx == step {
                active_row = Some(row);
            }
        }
        let nrows = rows(&f.parents[g], caller).len();
        split.pack1(&table, false, true);
        split.set_position((40 + nrows.min(6) * 48) as i32);
        split.pack2(&self.detail(&c, f, g, step), true, true);
        self.root.pack_start(&split, true, true, 0);
        self.root.show_all();
        // Keep a selected row reachable when this caller has many children.
        if let Some(row) = active_row {
            let adjustment = scroll.vadjustment();
            glib::idle_add_local_once(move || {
                let rect = row.allocation();
                adjustment.clamp_page(rect.y().into(), (rect.y() + rect.height()).into());
            });
        }
    }

    fn detail(self: &Rc<Self>, c: &Rc<Canvas>, f: &ReviewFlow, g: usize, step: usize) -> gtk::Box {
        let detail = gtk::Box::new(V, 7);
        detail.set_margin_top(12);
        let purpose = &f.steps[g][step];
        let (name, summary) = purpose.split_once(" · ").unwrap_or((purpose, ""));
        detail.pack_start(&label(name, "branch-detail-title"), false, false, 0);
        if !summary.is_empty() {
            detail.pack_start(&label(summary, "branch-summary"), false, false, 0);
        }
        let mut files: Vec<_> = f
            .positions
            .iter()
            .enumerate()
            .filter(|(_, p)| (p.0, p.1) == (g, step))
            .collect();
        files.sort_by_key(|(_, p)| p.2);
        let i = self.file.get().unwrap_or(files[0].0);
        self.file.set(Some(i));
        c.select_file(i);
        let file = &c.files[i];
        let bar = gtk::Box::new(H, 10);
        let picker = combo();
        for &(idx, _) in &files {
            let path = &c.files[idx].path;
            let kind = if is_spec(path) { "Test" } else { "File" };
            picker.append(
                Some(&idx.to_string()),
                &format!("{kind}   {}", path.rsplit('/').next().unwrap_or(path)),
            );
        }
        picker.set_active_id(Some(&i.to_string()));
        picker.connect_changed(glib::clone!(@weak self as r => move |w| {
            if let Some(id) = w.active_id().and_then(|id|id.parse().ok()) { r.file.set(Some(id)); r.draw(); }
        }));
        bar.pack_start(
            &gtk::Label::new(Some(&format!(
                "{} {}",
                files.len(),
                if files.len() == 1 { "file" } else { "files" }
            ))),
            false,
            false,
            0,
        );
        bar.pack_start(&picker, false, false, 0);
        let path = label(&file.path, "muted");
        path.set_ellipsize(pango::EllipsizeMode::Middle);
        bar.pack_start(&path, true, true, 0);
        let viewed = gtk::CheckButton::with_label("Viewed");
        viewed.set_active(c.is_viewed(&file.path));
        viewed.connect_toggled(glib::clone!(@weak c => move |v| c.set_viewed(i, v.is_active())));
        bar.pack_end(&viewed, false, false, 0);
        detail.pack_start(&bar, false, false, 0);
        let code = gtk::TextView::new();
        code.set_editable(false);
        code.set_monospace(true);
        code.set_left_margin(8);
        code.set_top_margin(8);
        let patch = &c.patches[i];
        let buf = code.buffer().unwrap();
        buf.set_text(&patch.content);
        Canvas::style_patch_tags(&code);
        code.connect_style_updated(Canvas::style_patch_tags);
        for &(kind, a, b) in &patch.ranges {
            buf.apply_tag_by_name(kind, &buf.iter_at_offset(a), &buf.iter_at_offset(b));
        }
        let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_overlay_scrolling(false);
        scroll.add(&code);
        detail.pack_start(&scroll, true, true, 0);
        detail
    }
}

#[cfg(test)]
mod tests {
    use super::{caller_choices, rows};

    #[test]
    fn largest_call_site_exposes_direct_calls_and_all_steps_includes_every_file_owner() {
        let parents = [None, Some(0), Some(0), Some(2), None];
        assert_eq!(caller_choices(&parents), [(0, 2), (2, 1)]);
        assert_eq!(rows(&parents, Some(0)), [1, 2]);
        assert_eq!(rows(&parents, None), [0, 1, 2, 3, 4]);
        assert!(caller_choices(&[None, None]).is_empty());
    }
}
