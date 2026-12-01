mod flow_grid;

use super::*;
use crate::theme;
use std::{
    cell::OnceCell,
    collections::BTreeMap,
    time::{Duration, Instant},
};

const CARD_BORDER: f64 = 3.0;
const PRIORITY: u32 = gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1;

fn round(v: f64) -> i32 {
    v.round_ties_even() as i32
}

fn status_colors(status: &str) -> (&'static str, &'static str) {
    match status.as_bytes().first() {
        Some(b'A') => ("good_bg", "good"),
        Some(b'D') => ("bad_bg", "bad"),
        _ => ("warn_bg", "warn"),
    }
}

/// Providers are shared by widgets drawn at the same zoom level.
struct Styles {
    css: BTreeMap<(&'static str, &'static str), gtk::CssProvider>,
    controls: BTreeMap<&'static str, gtk::CssProvider>,
    border: gtk::CssProvider,
    font: pango::FontDescription,
}
impl Styles {
    fn new(z: f64) -> Self {
        let points = (11.0 * z).max(3.0);
        let mut font = pango::FontDescription::from_string("Monospace");
        font.set_size(round(points * pango::SCALE as f64));
        let border = theme::provider(&format!(
            ".diff-card {{ border-style: solid; border-width: {}px; }}",
            round(CARD_BORDER * z).max(1)
        ));
        let mut css = BTreeMap::new();
        for (bg, fg) in [
            ("panel", "node"),
            ("bg", "muted"),
            ("bg", "accent"),
            ("good_bg", "good"),
            ("bad_bg", "bad"),
            ("warn_bg", "warn"),
            ("connector", "connector"),
            ("good", "good"),
            ("bad", "bad"),
            ("warn", "warn"),
        ] {
            css.insert(
                (bg, fg),
                theme::provider(&format!(
                    "* {{ background-color: @cf_{bg}; color: @cf_{fg}; font-size: {points}pt; }}"
                )),
            );
        }
        let mut controls = BTreeMap::new();
        for fg in ["good", "bad", "warn"] {
            let padding = round(3.0 * z).max(1);
            let check = round(12.0 * z).max(4);
            controls.insert(fg,theme::provider(&format!("
                * {{font-size: {points}pt;}}
                button, checkbutton {{
                    min-width: 0; min-height: 0; padding: {padding}px; margin: 0; border: 0; border-radius: 0;
                    background-image: none; background-color: transparent; box-shadow: none; color: @cf_{fg};
                }}
                button:hover {{background-color: alpha(@cf_{fg}, 0.12);}}
                check {{min-width: {check}px; min-height: {check}px; padding: 0; margin: 0;}}
            ")));
        }
        Self {
            css,
            controls,
            border,
            font,
        }
    }

    fn style(&self, w: &impl IsA<gtk::Widget>, bg: &'static str, fg: &'static str) {
        w.style_context()
            .add_provider(&self.css[&(bg, fg)], PRIORITY);
    }
    fn label(&self, text: &str, bg: &'static str, fg: &'static str, z: f64) -> gtk::Label {
        let label = gtk::Label::new(Some(text));
        label.set_xalign(0.0);
        label.set_margin_start(round(8.0 * z).max(2));
        label.set_margin_end(round(8.0 * z).max(2));
        self.style(&label, bg, fg);
        label
    }
}

fn card_header(
    file: &FilePatch,
    is_viewed: bool,
    z: f64,
    styles: &Styles,
) -> (gtk::Box, gtk::EventBox, gtk::CheckButton, gtk::Button) {
    let (bg, fg) = status_colors(&file.status);
    let header = gtk::Box::new(H, round(6.0 * z).max(1));
    let name = file.path.rsplit('/').next().unwrap_or_default();
    let title = styles.label(&format!("{}  {name}", file.status), bg, fg, z);
    let tooltip = if file.old_path == file.path {
        file.path.clone()
    } else {
        format!("{} → {}", file.old_path, file.path)
    };
    let title_event = gtk::EventBox::new();
    title_event.add(&title);
    title.set_tooltip_text(Some(&tooltip));
    title_event.set_tooltip_text(Some("Click to select this file for reference analysis"));
    header.pack_start(&title_event, true, true, 0);
    let viewed = gtk::CheckButton::with_label("Viewed");
    viewed.set_active(is_viewed);
    let copy = gtk::Button::with_label("⧉");
    copy.set_tooltip_text(Some("Copy full path"));
    header.pack_start(&viewed, false, false, 0);
    header.pack_start(&copy, false, false, 0);
    styles.style(&header, bg, fg);
    for control in [viewed.upcast_ref::<gtk::Widget>(), copy.upcast_ref()] {
        control.set_valign(gtk::Align::Center);
        control
            .style_context()
            .add_provider(&styles.controls[fg], PRIORITY + 1);
    }
    (header, title_event, viewed, copy)
}

fn patch_size(text: &gtk::TextView, content: &str, font: &pango::FontDescription) -> (i32, i32) {
    let measure = text.create_pango_layout(Some(content));
    measure.set_font_description(Some(font));
    let (mut w, mut h) = measure.pixel_size();
    let columns = text.create_pango_layout(Some(&"0".repeat(300)));
    columns.set_font_description(Some(font));
    let max = columns.pixel_size().0;
    if w > max {
        measure.set_width(max * pango::SCALE);
        measure.set_wrap(pango::WrapMode::WordChar);
        h = measure.pixel_size().1;
        w = max;
    }
    (w, h)
}

// Save intrinsic 100% heights from the initial render. A file first expanded
// at a different zoom needs just one unzoomed text measurement, not another board.
pub(super) struct NaturalSizes {
    folder_heights: RefCell<HashMap<String, i32>>,
    headers: Vec<OnceCell<i32>>,
    bodies: Vec<OnceCell<i32>>,
    previews: Vec<OnceCell<i32>>,
    styles: OnceCell<Styles>,
}

impl NaturalSizes {
    pub fn new(files: usize) -> Self {
        Self {
            folder_heights: RefCell::default(),
            headers: vec![OnceCell::new(); files],
            bodies: vec![OnceCell::new(); files],
            previews: vec![OnceCell::new(); files],
            styles: OnceCell::new(),
        }
    }

    fn unit_styles(&self) -> &Styles {
        self.styles.get_or_init(|| Styles::new(1.0))
    }

    fn folder_height(&self, name: &str, zoom: f64, height: i32) -> i32 {
        let mut folders = self.folder_heights.borrow_mut();
        if let Some(height) = folders.get(name) {
            return *height;
        }
        let natural = if zoom == 1.0 {
            height
        } else {
            let label = self.unit_styles().label(name, "panel", "node", 1.0);
            label.show();
            label.preferred_height().1
        };
        folders.insert(name.to_owned(), natural);
        natural
    }

    fn card_height(
        &self,
        c: &Canvas,
        i: usize,
        header: &gtk::Box,
        body: Option<&gtk::TextView>,
        height: i32,
        zoom: f64,
    ) -> i32 {
        let unit_zoom = zoom == 1.0;
        let header = *self.headers[i].get_or_init(|| {
            let widget = if unit_zoom {
                header.clone()
            } else {
                let (header, ..) = card_header(&c.files[i], false, 1.0, self.unit_styles());
                header.show_all();
                header
            };
            widget.preferred_height().1 + 2 * round(CARD_BORDER)
        });
        let Some(text) = body else {
            return header;
        };
        let preview = c.visible_diff(i) == DiffMode::Preview;
        let cache = if preview {
            &self.previews
        } else {
            &self.bodies
        };
        let body = cache[i].get_or_init(|| {
            if unit_zoom {
                height - header
            } else {
                let patch = &c.patches[i];
                let snippet = if preview {
                    &patch.content[patch.preview.bytes.clone()]
                } else {
                    &patch.content
                };
                patch_size(text, snippet, &self.unit_styles().font).1
            }
        });
        header + body
    }
}

pub(super) struct Layout {
    pub(super) board: gtk::Layout,
    zoom: f64,
    cards: Vec<Card>,
    order: Vec<(usize, usize)>,
    index: usize,
    styles: Styles,
    flow_cells: Vec<flow_grid::FlowCell>,
    flow_column_offset: usize,
    column: Option<usize>,
    column_x: f64,
    right: f64,
    y: f64,
    logical_y: i64,
    slots: Vec<model::Slot>,
    bottom: f64,
    folders: HashMap<String, (f64, f64)>,
}

impl Layout {
    pub(super) fn new(c: &Rc<Canvas>, board: gtk::Layout, z: f64) -> Self {
        let flow = c.flow.borrow();
        // The graphless view starts with its complete assigned changes. The
        // existing file map and its navigation remain beside them.
        let (evidence_width, evidence_height) = flow
            .as_ref()
            .map(|flow| c.place_graphless_changes(flow, &board, z))
            .unwrap_or_default();
        let mut order: Vec<_> = c
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| !c.spec.is_active() || !is_spec(&f.path))
            .map(|(i, f)| {
                (
                    flow.as_ref()
                        .map(|flow| flow.positions[i].0)
                        .unwrap_or_else(|| {
                            COLUMNS
                                .iter()
                                .position(|&name| name == group(&f.path))
                                .unwrap_or(4)
                        }),
                    i,
                )
            })
            .collect();
        order.sort_by(|&(col, a), &(col2, b)| {
            if let Some(flow) = flow.as_ref() {
                let reading_order = |i: usize| {
                    let (group, step, file) = flow.positions[i];
                    (group, flow.grid[group][step], step, file)
                };
                reading_order(a).cmp(&reading_order(b))
            } else {
                col.cmp(&col2).then(c.files[a].path.cmp(&c.files[b].path))
            }
        });
        Self {
            board,
            zoom: z,
            cards: Vec::with_capacity(order.len()),
            order,
            index: 0,
            styles: Styles::new(z),
            flow_cells: Vec::new(),
            flow_column_offset: 0,
            column: None,
            column_x: evidence_width + 40.0 * z,
            right: 0.0,
            y: 0.0,
            logical_y: 0,
            slots: Vec::new(),
            bottom: evidence_height.max(800.0 * z),
            folders: HashMap::new(),
        }
    }
    pub(super) fn draw_next(&mut self, c: &Rc<Canvas>) -> Option<usize> {
        let &(column, index) = self.order.get(self.index)?;
        if let Some(flow) = c.flow.borrow().as_ref() {
            self.draw_flow_card(c, flow, column, index);
            self.index += 1;
            return Some(index);
        }
        let f = &c.files[index];
        let z = self.zoom;
        if self.column != Some(column) {
            self.folders.clear();
            if self.column.is_some() {
                self.column_x = self.right + 100.0 * z;
            }
            self.column = Some(column);
            self.y = 85.0 * z;
            self.logical_y = 85;
            self.right = self.column_x + 600.0 * z;
            let title = COLUMNS[column].to_uppercase();
            let label = self.styles.label(&title, "panel", "node", z);
            let (width, _) = self.put(&label, self.column_x, 25.0 * z);
            self.right = self.right.max(self.column_x + width);
        }
        let parts: Vec<_> = f.path.split('/').collect();
        let mut prefix = String::new();
        let mut parent = None;
        for (d, name) in parts.iter().take(parts.len() - 1).enumerate() {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(name);
            let point = if let Some(existing) = self.folders.get(&prefix) {
                *existing
            } else {
                let x = self.column_x + d as f64 * 28.0 * z;
                if let Some(origin) = parent {
                    self.connector(c, origin, x, self.y + 10.0 * z, "connector");
                }
                let node = self.styles.label(name, "panel", "node", z);
                node.set_tooltip_text(Some(&prefix));
                let size = self.put(&node, x, self.y);
                let point = (x + 12.0 * z, self.y + size.1);
                self.folders.insert(prefix.clone(), point);
                self.y += size.1 + 18.0 * z;
                self.logical_y +=
                    i64::from(c.natural_sizes.folder_height(name, z, size.1 as i32)) + 18;
                point
            };
            parent = Some(point);
        }
        let x = self.column_x + (parts.len() - 1) as f64 * 28.0 * z;
        let (frame, header, text) = c.make_card(index, &self.styles, z);
        if let Some(origin) = parent {
            self.connector(c, origin, x, self.y + 10.0 * z, status_colors(&f.status).1);
        }
        let (w, h) = self.put(&frame, x, self.y);
        let natural = c
            .natural_sizes
            .card_height(c, index, &header, text.as_ref(), h as i32, z);
        self.slots.push(model::Slot {
            file: index,
            column,
            top: self.logical_y,
            bottom: self.logical_y + i64::from(natural),
        });
        self.logical_y += i64::from(natural) + 40;
        self.cards.push(Card {
            index,
            rect: Rect { x, y: self.y, w, h },
            frame,
            text,
        });
        self.right = self.right.max(x + w);
        self.y += h + 40.0 * z;
        self.bottom = self.bottom.max(self.y);
        self.index += 1;
        Some(index)
    }
    pub(super) fn rect(&self, file: usize) -> Option<Rect> {
        self.cards
            .iter()
            .find(|card| card.index == file)
            .map(|card| card.rect)
    }
    pub(super) fn board_size(&self) -> (u32, u32) {
        let z = self.zoom;
        let x = if self.column.is_some() {
            self.right + 100.0 * z
        } else {
            self.column_x
        };
        (
            round(x + 400.0 * z) as u32,
            round(self.bottom + 500.0 * z) as u32,
        )
    }
    pub(super) fn finish(&mut self, c: &Canvas) {
        c.focused.set(None);
        c.cards.replace(std::mem::take(&mut self.cards));
        c.navigation
            .borrow_mut()
            .set_layout(std::mem::take(&mut self.slots));
        let (w, h) = self.board_size();
        self.board.set_size(w, h);
        let z = self.zoom;
        c.info.set_text(&format!(
            "{}% · Green added / Red deleted / Yellow modified",
            round(100.0 * z)
        ));
        let visible = self.order.len();
        let viewed = self
            .order
            .iter()
            .filter(|(_, i)| c.viewed.borrow().contains(i))
            .count();
        c.count.set_text(&format!("✓ {viewed} / {visible} viewed"));
        c.spec.set_label(&if c.spec.is_active() {
            format!("Specs hidden ({})", c.files.len() - visible)
        } else {
            "Hide specs".into()
        });
        if !self.order.iter().any(|(_, i)| Some(*i) == c.active.get()) {
            c.active.set(self.order.first().map(|(_, i)| *i));
        }
        c.update_location();
    }
    fn put(&self, w: &impl IsA<gtk::Widget>, x: f64, y: f64) -> (f64, f64) {
        self.board.put(w, round(x), round(y));
        w.show_all();
        let natural = w.preferred_size().1;
        (natural.width as f64, natural.height as f64)
    }
    fn connector(&self, c: &Rc<Canvas>, (px, py): (f64, f64), x: f64, y: f64, color: &'static str) {
        for (left, top, w, h) in [
            (px, py, 2.0, (y - py).max(2.0)),
            (px, y, (x - px).max(2.0), 2.0),
        ] {
            let line = gtk::EventBox::new();
            self.styles.style(&line, color, color);
            line.set_size_request(round(w), round(h));
            self.put(&line, left, top);
            c.bind_input(&line, None);
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum DiffMode {
    Header,
    Preview,
    Full,
}

impl Canvas {
    pub fn cancel_render(&self) {
        self.cancel_zoom();
        if let Some(id) = self.render_source.take() {
            id.remove();
        }
        self.invalidate_camera_restore();
    }
    fn start_render(self: &Rc<Self>) -> Layout {
        self.cancel_render();
        self.focused.set(None);
        self.cards.borrow_mut().clear();
        let board = self.board.borrow();
        for child in board.children() {
            board.remove(&child);
        }
        Layout::new(self, board.clone(), self.zoom.get())
    }
    pub fn render(self: &Rc<Self>) {
        if self.render_behavior() {
            return;
        }
        let mut layout = self.start_render();
        while layout.draw_next(self).is_some() {}
        layout.finish(self);
    }
    /// Paint between batches so the modal's progress and Cancel remain responsive.
    pub fn render_incrementally(
        self: &Rc<Self>,
        progress: impl Fn(usize, usize, &str) + 'static,
        done: impl FnOnce() + 'static,
    ) {
        if self.render_behavior() {
            done();
            return;
        }
        let mut layout = self.start_render();
        let mut done = Some(done);
        let weak = Rc::downgrade(self);
        let id = glib::idle_add_local(move || {
            let Some(c) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let deadline = Instant::now() + Duration::from_millis(12);
            while let Some(i) = layout.draw_next(&c) {
                progress(layout.index, layout.order.len(), &c.files[i].path);
                if Instant::now() >= deadline {
                    return glib::ControlFlow::Continue;
                }
            }
            c.render_source.take();
            layout.finish(&c);
            if let Some(f) = done.take() {
                f();
            }
            glib::ControlFlow::Break
        });
        self.render_source.replace(Some(id));
    }
    /// Measuring just the pivot card includes native checkbox and font rounding.
    /// Long patches keep the geometric preview until their regular layout slice.
    pub(super) fn preview_card_size(self: &Rc<Self>, i: usize, zoom: f64) -> Option<(f64, f64)> {
        if !self.viewed.borrow().contains(&i) && self.patches[i].content.len() > 16_384 {
            return None;
        }
        let (frame, _, _) = self.make_card(i, &Styles::new(zoom), zoom);
        frame.show_all();
        let natural = frame.preferred_size().1;
        Some((natural.width as f64, natural.height as f64))
    }

    pub(super) fn style_patch_tags(text: &gtk::TextView) {
        let table = text.buffer().unwrap().tag_table().unwrap();
        // GTK text tags store concrete RGBA values rather than symbolic CSS colors.
        if table
            .lookup("context")
            .and_then(|tag| tag.foreground_rgba())
            == Some(theme::color(text, "text_dim"))
        {
            return;
        }
        for (tag, bg, fg) in [
            ("add", "add_bg", "add_fg"),
            ("del", "del_bg", "del_fg"),
            ("context", "bg", "text_dim"),
            ("search-hit", "hit_bg", "hit_fg"),
            ("search-current", "current_bg", "current_fg"),
        ] {
            let style = table.lookup(tag).unwrap_or_else(|| {
                let style = gtk::TextTag::new(Some(tag));
                table.add(&style);
                style
            });
            let background = theme::color(text, bg);
            let foreground = theme::color(text, fg);
            if tag.starts_with("search") {
                style.set_background_rgba(Some(&background));
            } else {
                style.set_paragraph_background_rgba(Some(&background));
            }
            style.set_foreground_rgba(Some(&foreground));
        }
    }

    fn default_diff(&self, i: usize) -> DiffMode {
        let flow = self.flow.borrow();
        let Some(flow) = flow.as_ref() else {
            return DiffMode::Full;
        };
        if flow.positions[i].2 > 0 {
            return DiffMode::Header;
        }
        let patch = &self.patches[i];
        if patch.preview.bytes.len() < patch.content.len() {
            DiffMode::Preview
        } else {
            DiffMode::Full
        }
    }

    fn visible_diff(&self, i: usize) -> DiffMode {
        if self.hits.borrow().iter().any(|hit| hit.file == i) {
            DiffMode::Full
        } else if self.viewed.borrow().contains(&i) {
            DiffMode::Header
        } else if self.expanded_diffs.borrow().contains(&i) {
            DiffMode::Full
        } else {
            self.default_diff(i)
        }
    }

    fn make_card(
        self: &Rc<Self>,
        i: usize,
        styles: &Styles,
        z: f64,
    ) -> (gtk::Box, gtk::Box, Option<gtk::TextView>) {
        let file = &self.files[i];
        let frame = gtk::Box::new(V, 0);
        theme::style(&frame, "diff-card");
        frame.style_context().add_provider(&styles.border, PRIORITY);
        let (header, title_event, viewed, copy) =
            card_header(file, self.viewed.borrow().contains(&i), z, styles);
        frame.pack_start(&header, false, false, 0);
        self.bind_input(&title_event, Some(i));
        let path = file.path.clone();
        copy.connect_clicked(move |_| {
            gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).set_text(&path)
        });
        let weak = Rc::downgrade(self);
        viewed.connect_toggled(move |b| {
            if let Some(c) = weak.upgrade() {
                let requested = b.is_active();
                if requested != c.viewed.borrow().contains(&i) {
                    c.set_viewed(i, requested);
                    // An unwritable state database must leave both checkboxes
                    // showing the marker that actually persisted.
                    let stored = c.viewed.borrow().contains(&i);
                    if stored != requested {
                        b.set_active(stored);
                    }
                }
            }
        });
        let patch = &self.patches[i];
        let mode = self.visible_diff(i);
        let has_hits = self.hits.borrow().iter().any(|hit| hit.file == i);
        if self.default_diff(i) != DiffMode::Full && !viewed.is_active() && !has_hits {
            let full = mode == DiffMode::Full;
            let toggle =
                gtk::Button::with_label(if full { "Collapse diff" } else { "Expand diff" });
            toggle.style_context().add_provider(
                &styles.controls[status_colors(&file.status).1],
                PRIORITY + 1,
            );
            let rows = patch.preview.total_lines;
            let hint = match mode {
                DiffMode::Header => format!("Open all {rows} diff rows"),
                DiffMode::Preview => format!("Previewing 8 of {rows} diff rows"),
                DiffMode::Full => format!("Showing all {rows} diff rows"),
            };
            toggle.set_tooltip_text(Some(&hint));
            header.pack_start(&toggle, false, false, 0);
            let weak = Rc::downgrade(self);
            toggle.connect_clicked(move |_| {
                if let Some(c) = weak.upgrade() {
                    c.after_zoom(move |c| {
                        if full {
                            c.expanded_diffs.borrow_mut().remove(&i);
                        } else {
                            c.expanded_diffs.borrow_mut().insert(i);
                        }
                        c.render();
                        c.jump_to_file(&c.files[i].path);
                    });
                }
            });
        }
        if mode == DiffMode::Header {
            return (frame, header, None);
        }
        let text = gtk::TextView::new();
        text.set_editable(false);
        text.set_monospace(true);
        text.set_cursor_visible(false);
        text.set_wrap_mode(gtk::WrapMode::WordChar);
        // The buffer font tag supplies the zoom size. Keep selection colors in the theme.
        let buffer = text.buffer().unwrap();
        let (content, first_char, first_line) = if mode == DiffMode::Preview {
            (
                &patch.content[patch.preview.bytes.clone()],
                patch.preview.first_char,
                patch.preview.first_line,
            )
        } else {
            (patch.content.as_str(), 0, 0)
        };
        buffer.set_text(content);
        let table = buffer.tag_table().unwrap();
        let font_tag = gtk::TextTag::new(Some("font"));
        font_tag.set_font_desc(Some(&styles.font));
        table.add(&font_tag);
        buffer.apply_tag(&font_tag, &buffer.start_iter(), &buffer.end_iter());
        Self::style_patch_tags(&text);
        text.connect_style_updated(Self::style_patch_tags);
        let last_char = first_char + buffer.char_count();
        for &(kind, start, end) in &patch.ranges {
            let start = start.max(first_char) - first_char;
            let end = end.min(last_char) - first_char;
            if start >= end {
                continue;
            }
            buffer.apply_tag_by_name(
                kind,
                &buffer.iter_at_offset(start),
                &buffer.iter_at_offset(end),
            );
        }
        for h in self.hits.borrow().iter().filter(|hit| hit.file == i) {
            buffer.apply_tag_by_name(
                "search-hit",
                &buffer.iter_at_offset(h.start),
                &buffer.iter_at_offset(h.end),
            );
        }
        let (w, h) = patch_size(&text, content, &styles.font);
        text.set_size_request(round(540.0 * z).max(w + 24), h);
        let weak = Rc::downgrade(self);
        buffer.connect_mark_set(move |buf, _, _| {
            let Some(c) = weak.upgrade() else {
                return;
            };
            if c.updating.get() {
                return;
            }
            if let Some((start, end)) = buf.selection_bounds() {
                let path = c.files[i].path.clone();
                c.clear_button.set_sensitive(true);
                c.clear_button
                    .set_tooltip_text(Some(&format!("Attached to chat: {path}")));
                c.selection.replace(Some(Selection {
                    path,
                    text: buf.text(&start, &end, true).unwrap_or_default().into(),
                    first: first_line + start.line() + 1,
                    last: first_line + end.line() + i32::from(end.line_offset() != 0),
                }));
            }
        });
        self.bind_input(&text, Some(i));
        frame.pack_start(&text, false, false, 0);
        // GtkTextView validates at first allocation. Ask GTK for its final natural height.
        let first = Cell::new(true);
        frame.connect_size_allocate(move |frame, _| {
            if first.replace(false) {
                let weak = frame.downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(f) = weak.upgrade() {
                        f.queue_resize();
                    }
                });
            }
        });
        (frame, header, Some(text))
    }
}
