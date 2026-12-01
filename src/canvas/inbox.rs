use super::{is_spec, Canvas, Selection};
use crate::theme;
use gtk::prelude::*;
use gtk::Orientation::{Horizontal as H, Vertical as V};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

#[derive(Copy, Clone, PartialEq, Eq)]
enum Kind {
    All,
    Code,
    Tests,
    Other,
}

impl Kind {
    const CHOICES: [(Self, &'static str); 4] = [
        (Self::All, "All"),
        (Self::Code, "Code"),
        (Self::Tests, "Tests"),
        (Self::Other, "Other"),
    ];

    fn of(path: &str) -> Self {
        if is_spec(path) || path.split('/').any(|part| matches!(part, "test" | "tests")) {
            return Self::Tests;
        }
        let ext = path
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase());
        match ext.as_deref() {
            Some(
                "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "rb" | "go" | "swift" | "kt" | "kts"
                | "java" | "c" | "h" | "cpp" | "hpp" | "cs" | "php" | "scala" | "vue" | "svelte"
                | "sh" | "sql" | "ml" | "ex" | "exs" | "dart" | "html" | "css" | "scss",
            ) => Self::Code,
            _ => Self::Other,
        }
    }
}

fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    theme::style(&label, class);
    label
}

fn one_line(label: &gtk::Label) {
    label.set_ellipsize(pango::EllipsizeMode::Middle);
    label.set_width_chars(1);
}

fn scroll(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroll.add(child);
    scroll
}

pub(super) struct Inbox {
    canvas: Weak<Canvas>,
    flow_picker: gtk::ComboBoxText,
    kind: Cell<Kind>,
    filters: Vec<gtk::Button>,
    search: gtk::SearchEntry,
    unreviewed: gtk::CheckButton,
    list: gtk::ListBox,
    rows: RefCell<Vec<usize>>,
    selected: Cell<Option<usize>>,
    updating: Cell<bool>,
    counter: gtk::Label,
    progress: gtk::ProgressBar,
    listing: gtk::Label,
    filename: gtk::Label,
    directory: gtk::Label,
    context_box: gtk::Box,
    context_label: gtk::Label,
    purpose: gtk::Label,
    viewed: gtk::CheckButton,
    stats: gtk::Label,
    patch: gtk::TextView,
    diff_scroll: gtk::ScrolledWindow,
}

impl Inbox {
    pub(super) fn mount(canvas: &Rc<Canvas>) -> Rc<Self> {
        for child in canvas.widget.children() {
            child.set_no_show_all(true);
            child.hide();
        }
        let page = gtk::Box::new(V, 0);
        theme::style(&page, "inbox-page");
        let header = gtk::Box::new(H, 16);
        theme::style(&header, "inbox-header");
        header.pack_start(&label("File inbox", "inbox-page-title"), false, false, 0);
        let flow_picker = gtk::ComboBoxText::new();
        for cell in flow_picker.cells() {
            if let Ok(cell) = cell.downcast::<gtk::CellRendererText>() {
                cell.set_max_width_chars(44);
                cell.set_ellipsize(pango::EllipsizeMode::End);
            }
        }
        for title in &canvas.flow.borrow().as_ref().unwrap().titles {
            flow_picker.append_text(
                title
                    .split_once(" · ")
                    .map_or(title.as_str(), |(short, _)| short),
            );
        }
        flow_picker.set_active(Some(0));
        header.pack_start(&flow_picker, false, true, 0);
        let progress_box = gtk::Box::new(V, 5);
        progress_box.set_valign(gtk::Align::Center);
        let counter = label("", "inbox-progress-label");
        let progress = gtk::ProgressBar::new();
        progress.set_width_request(118);
        progress_box.pack_start(&counter, false, false, 0);
        progress_box.pack_start(&progress, false, false, 0);
        header.pack_end(&progress_box, false, false, 0);
        page.pack_start(&header, false, false, 0);

        let split = gtk::Paned::new(H);
        let rail = gtk::Box::new(V, 0);
        theme::style(&rail, "inbox-rail");
        let filter_head = gtk::Box::new(V, 9);
        theme::style(&filter_head, "inbox-controls");
        filter_head.pack_start(
            &label("Files in this flow", "inbox-section-title"),
            false,
            false,
            0,
        );
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Search paths or diff text"));
        filter_head.pack_start(&search, false, false, 0);
        let chips = gtk::Box::new(H, 4);
        let filters: Vec<_> = Kind::CHOICES
            .iter()
            .map(|(_, name)| {
                let button = gtk::Button::with_label(name);
                theme::style(&button, "inbox-filter");
                chips.pack_start(&button, false, false, 0);
                button
            })
            .collect();
        filter_head.pack_start(&chips, false, false, 0);
        let filter_status = gtk::Box::new(H, 8);
        let listing = label("", "inbox-secondary");
        let unreviewed = gtk::CheckButton::with_label("Unreviewed only");
        filter_status.pack_start(&listing, true, true, 0);
        filter_status.pack_end(&unreviewed, false, false, 0);
        filter_head.pack_start(&filter_status, false, false, 0);
        rail.pack_start(&filter_head, false, false, 0);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::Single);
        let files_scroll = scroll(&list);
        files_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        rail.pack_start(&files_scroll, true, true, 0);
        split.pack1(&rail, false, false);
        split.set_position(350);

        let detail = gtk::Box::new(V, 0);
        let meta = gtk::Box::new(V, 6);
        theme::style(&meta, "inbox-meta");
        let top = gtk::Box::new(H, 12);
        let filename = label("", "inbox-file-title");
        one_line(&filename);
        top.pack_start(&filename, true, true, 0);
        let viewed = gtk::CheckButton::with_label("Viewed (V)");
        top.pack_end(&viewed, false, false, 0);
        meta.pack_start(&top, false, false, 0);
        let directory = label("", "inbox-secondary");
        one_line(&directory);
        directory.set_selectable(true);
        meta.pack_start(&directory, false, false, 0);
        let context_box = gtk::Box::new(V, 4);
        theme::style(&context_box, "inbox-context");
        let context_label = label("", "inbox-context-title");
        one_line(&context_label);
        let purpose = label("", "inbox-body");
        purpose.set_line_wrap(true);
        purpose.set_line_wrap_mode(pango::WrapMode::WordChar);
        purpose.set_max_width_chars(1);
        context_box.pack_start(&context_label, false, false, 0);
        context_box.pack_start(&purpose, false, false, 0);
        meta.pack_start(&context_box, false, false, 4);
        detail.pack_start(&meta, false, false, 0);
        let subhead = gtk::Box::new(H, 12);
        theme::style(&subhead, "inbox-diff-heading");
        subhead.pack_start(
            &label("Unified diff", "inbox-section-title"),
            false,
            false,
            0,
        );
        let stats = label("", "inbox-secondary");
        subhead.pack_start(&stats, false, false, 0);
        detail.pack_start(&subhead, false, false, 0);
        let patch = gtk::TextView::new();
        patch.set_editable(false);
        patch.set_cursor_visible(false);
        patch.set_monospace(true);
        patch.set_left_margin(8);
        theme::style(&patch, "inbox-diff");
        Canvas::style_patch_tags(&patch);
        patch.connect_style_updated(Canvas::style_patch_tags);
        let diff_scroll = scroll(&patch);
        detail.pack_start(&diff_scroll, true, true, 0);
        split.pack2(&detail, true, true);
        page.pack_start(&split, true, true, 0);
        canvas.widget.pack_start(&page, true, true, 0);
        page.show_all();

        let inbox = Rc::new(Self {
            canvas: Rc::downgrade(canvas),
            flow_picker,
            kind: Cell::new(Kind::All),
            filters,
            search,
            unreviewed,
            list,
            rows: RefCell::default(),
            selected: Cell::new(None),
            updating: Cell::new(false),
            counter,
            progress,
            listing,
            filename,
            directory,
            context_box,
            context_label,
            purpose,
            viewed,
            stats,
            patch,
            diff_scroll,
        });
        inbox
            .flow_picker
            .connect_changed(glib::clone!(@weak inbox => move |_| {
                if !inbox.updating.get() {
                    inbox.rebuild(None);
                }
            }));
        for ((kind, _), button) in Kind::CHOICES.into_iter().zip(&inbox.filters) {
            button.connect_clicked(glib::clone!(@weak inbox => move |_| {
                inbox.kind.set(kind);
                inbox.rebuild(inbox.selected.get());
            }));
        }
        inbox
            .unreviewed
            .connect_toggled(glib::clone!(@weak inbox => move |_| {
                if !inbox.updating.get() { inbox.rebuild(inbox.selected.get()); }
            }));
        inbox
            .search
            .connect_search_changed(glib::clone!(@weak inbox => move |_| {
                if !inbox.updating.get() { inbox.rebuild(inbox.selected.get()); }
            }));
        inbox.list.connect_row_selected(glib::clone!(@weak inbox => move |_, row| {
            if !inbox.updating.get() {
                let file = row.and_then(|r| inbox.rows.borrow().get(r.index() as usize).copied());
                inbox.show_file(file);
            }
        }));
        inbox
            .viewed
            .connect_toggled(glib::clone!(@weak inbox => move |button| {
                if !inbox.updating.get() {
                    if let (Some(c), Some(i)) = (inbox.canvas.upgrade(), inbox.selected.get()) {
                        c.apply_viewed(i, button.is_active());
                    }
                }
            }));
        inbox.patch.buffer().unwrap().connect_mark_set(
            glib::clone!(@weak inbox => move |buf, _, _| {
                if inbox.updating.get() { return; }
                if let (Some(c), Some(i)) = (inbox.canvas.upgrade(), inbox.selected.get()) {
                    c.selection.replace(buf.selection_bounds().map(|(start,end)| Selection {
                        path:c.files[i].path.clone(),
                        text:buf.text(&start,&end,true).unwrap_or_default().into(),
                        first:start.line()+1, last:end.line()+i32::from(end.line_offset()!=0),
                    }));
                }
            }),
        );
        inbox.rebuild(None);
        inbox
    }

    pub(super) fn focus_search(&self) {
        self.search.grab_focus();
    }

    pub(super) fn navigate(&self, direction: &str) {
        let Some(i) = self.list.selected_row().map(|row| row.index()) else {
            return;
        };
        let next = match direction {
            "up" | "left" => i - 1,
            "down" | "right" => i + 1,
            _ => return,
        };
        if let Some(row) = self.list.row_at_index(next) {
            self.list.select_row(Some(&row));
            row.grab_focus();
        }
    }

    pub(super) fn jump(&self, index: usize) {
        let Some(c) = self.canvas.upgrade() else {
            return;
        };
        let group = c.flow.borrow().as_ref().unwrap().positions[index].0;
        self.updating.set(true);
        self.flow_picker.set_active(Some(group as u32));
        self.kind.set(Kind::All);
        self.unreviewed.set_active(false);
        self.search.set_text("");
        self.rebuild(Some(index));
    }

    pub(super) fn rebuild(&self, preferred: Option<usize>) {
        let Some(c) = self.canvas.upgrade() else {
            return;
        };
        self.updating.set(true);
        for row in self.list.children() {
            self.list.remove(&row);
        }
        let flow = c.flow.borrow();
        let flow = flow.as_ref().unwrap();
        let group = self.flow_picker.active().unwrap_or(0) as usize;
        let mut files: Vec<_> = flow
            .positions
            .iter()
            .enumerate()
            .filter_map(|(i, pos)| (pos.0 == group).then_some(i))
            .collect();
        files.sort_by_key(|&i| (flow.positions[i].1, flow.positions[i].2));
        let viewed = c.viewed.borrow();
        let total = files.len();
        let reviewed = files.iter().filter(|i| viewed.contains(i)).count();
        self.counter
            .set_text(&format!("{reviewed} of {total} viewed"));
        self.progress
            .set_fraction(reviewed as f64 / total.max(1) as f64);
        for ((kind, _), button) in Kind::CHOICES.into_iter().zip(&self.filters) {
            if kind == self.kind.get() {
                button.style_context().add_class("inbox-filter-active");
            } else {
                button.style_context().remove_class("inbox-filter-active");
            }
        }
        let search = self.search.text().trim().to_lowercase();
        files.retain(|&i| {
            (self.kind.get() == Kind::All || self.kind.get() == Kind::of(&c.files[i].path))
                && (!self.unreviewed.is_active() || !viewed.contains(&i))
                && (search.is_empty()
                    || c.files[i].path.to_lowercase().contains(&search)
                    || c.patches[i].content.to_lowercase().contains(&search))
        });
        self.listing.set_text(&format!(
            "{} {}",
            files.len(),
            if files.len() == 1 { "file" } else { "files" }
        ));
        for &i in &files {
            let f = &c.files[i];
            let (parent, name) = f.path.rsplit_once('/').unwrap_or(("", &f.path));
            let row = gtk::ListBoxRow::new();
            row.set_tooltip_text(Some(&f.path));
            let body = gtk::Box::new(H, 10);
            theme::style(&body, "inbox-row");
            let marker = if viewed.contains(&i) {
                "✓"
            } else {
                match f.status.chars().next() {
                    Some('A') => "+",
                    Some('D') => "−",
                    Some('R') => "R",
                    _ => "M",
                }
            };
            let badge = label(marker, "inbox-marker");
            badge.set_valign(gtk::Align::Center);
            body.pack_start(&badge, false, false, 0);
            let lines = gtk::Box::new(V, 2);
            let name = label(name, "inbox-row-name");
            one_line(&name);
            let folder = label(parent, "inbox-folder");
            folder.set_ellipsize(pango::EllipsizeMode::Start);
            folder.set_width_chars(1);
            lines.pack_start(&name, false, false, 0);
            lines.pack_start(&folder, false, false, 0);
            body.pack_start(&lines, true, true, 0);
            row.add(&body);
            self.list.add(&row);
        }
        let current = preferred
            .and_then(|i| files.iter().position(|&f| f == i))
            .unwrap_or(0);
        let selected = files.get(current).copied();
        self.rows.replace(files);
        self.list.show_all();
        if let Some(row) = self.list.row_at_index(current as i32) {
            self.list.select_row(Some(&row));
        }
        self.show_file(selected);
    }

    fn show_file(&self, selected: Option<usize>) {
        let Some(c) = self.canvas.upgrade() else {
            return;
        };
        self.updating.set(true);
        self.selected.set(selected);
        c.active.set(selected);
        c.selection.take();
        self.viewed.set_sensitive(selected.is_some());
        self.viewed
            .set_active(selected.is_some_and(|i| c.viewed.borrow().contains(&i)));
        self.context_box.set_visible(selected.is_some());
        let buffer = self.patch.buffer().unwrap();
        if let Some(i) = selected {
            let f = &c.files[i];
            self.filename
                .set_text(f.path.rsplit('/').next().unwrap_or(&f.path));
            self.directory.set_text(&f.path);
            self.directory.set_tooltip_text(Some(&f.path));
            let flow = c.flow.borrow();
            let flow = flow.as_ref().unwrap();
            let (group, step, _) = flow.positions[i];
            let full = flow.steps[group][step].as_str();
            let split = full.split_once(" · ").or_else(|| full.split_once(" — "));
            let title = split.map_or_else(
                || format!("Flow step {}", step + 1),
                |(method, _)| format!("Flow step {}   /   {method}", step + 1),
            );
            self.context_label.set_text(&title);
            self.purpose.set_text(split.map_or(full, |(_, desc)| desc));
            let patch = &c.patches[i];
            let mut adds = 0;
            let mut dels = 0;
            buffer.set_text(&patch.content);
            for &(tag, first, last) in &patch.ranges {
                let a = buffer.iter_at_offset(first);
                let b = buffer.iter_at_offset(last);
                let count = b.line() - a.line() + i32::from(b.line_offset() != 0);
                match tag {
                    "add" => adds += count,
                    "del" => dels += count,
                    _ => (),
                }
                buffer.apply_tag_by_name(tag, &a, &b);
            }
            self.stats.set_text(&format!("+{adds}   −{dels}"));
        } else {
            self.filename.set_text("No matching files");
            self.directory
                .set_text("Choose another filter to continue reviewing.");
            self.stats.set_text("");
            buffer.set_text("");
        }
        self.diff_scroll.hadjustment().set_value(0.0);
        self.diff_scroll.vadjustment().set_value(0.0);
        self.updating.set(false);
    }
}

#[cfg(test)]
mod tests {
    use super::Kind;

    #[test]
    fn tests_are_classified_before_source_and_translations_remain_separate() {
        assert!(Kind::of("src/connect.ts") == Kind::Code);
        assert!(Kind::of("src/connect.spec.ts") == Kind::Tests);
        assert!(Kind::of("tests/connect.rs") == Kind::Tests);
        assert!(Kind::of("locales/de/einvoiceFrontendWeb.json") == Kind::Other);
    }
}
