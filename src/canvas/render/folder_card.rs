//! Reusable file card and native patch surface for the folder map.
use super::*;

pub(super) fn card_header(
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

pub(super) fn patch_size(
    text: &gtk::TextView,
    content: &str,
    font: &pango::FontDescription,
) -> (i32, i32) {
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

impl Canvas {
    pub(super) fn make_card(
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
            card_header(file, self.review.viewed.borrow().contains(&i), z, styles);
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
                if requested != c.review.viewed.borrow().contains(&i) {
                    c.set_viewed(i, requested);
                    // An unwritable state database must leave both checkboxes
                    // showing the marker that actually persisted.
                    let stored = c.review.viewed.borrow().contains(&i);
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
        let text = super::super::patch_view::text();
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
        super::patch_view::apply_ranges(&buffer, patch, first_char);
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
