//! Builds the canvas toolbar, search and location rows, and review viewport.
use super::*;

pub(super) struct FileFilterMenu {
    button: gtk::MenuButton,
    checks: [gtk::CheckButton; 3],
}

impl FileFilterMenu {
    fn new() -> Self {
        let button = gtk::MenuButton::new();
        button.set_label("Hide files");
        button.set_tooltip_text(Some("Choose which files to hide from the diff map"));
        let popover = gtk::Popover::new(Some(&button));
        let list = gtk::Box::new(V, 4);
        list.set_margin(8);
        let checks = ["Specs and tests", "Translations", "index.ts"].map(|label| {
            let check = gtk::CheckButton::with_label(label);
            list.pack_start(&check, false, false, 0);
            check
        });
        popover.add(&list);
        list.show_all();
        button.set_popover(Some(&popover));
        Self { button, checks }
    }

    pub(super) fn filters(&self) -> model::FileFilters {
        let [specs, translations, indexes] = &self.checks;
        model::FileFilters {
            specs: specs.is_active(),
            translations: translations.is_active(),
            indexes: indexes.is_active(),
        }
    }

    pub(super) fn bind(&self, canvas: &Rc<Canvas>) {
        for check in &self.checks {
            check.connect_toggled(glib::clone!(@weak canvas => move |_| canvas.search_changed()));
        }
    }

    pub(super) fn show_count(&self, hidden: usize) {
        if self.checks.iter().any(|check| check.is_active()) {
            self.button.set_label(&format!("Hide files ({hidden})"));
        } else {
            self.button.set_label("Hide files");
        }
    }
}

pub(super) struct MapToolbar {
    pub(super) tools: gtk::Box,
    pub(super) zoom_out: gtk::Button,
    pub(super) zoom_in: gtk::Button,
    pub(super) reset: gtk::Button,
    pub(super) fit: gtk::Button,
    pub(super) filters: FileFilterMenu,
    pub(super) import: gtk::Button,
    pub(super) info: gtk::Label,
    pub(super) count: gtk::Label,
    pub(super) help: gtk::Label,
    pub(super) legend: gtk::Box,
    pub(super) references: gtk::CheckButton,
    pub(super) all_connections: gtk::CheckButton,
    pub(super) picker: gtk::ComboBoxText,
    pub(super) related: gtk::MenuButton,
    pub(super) flow_label: gtk::Label,
    pub(super) flow_description: gtk::Label,
    pub(super) flow_row: gtk::Box,
    pub(super) search_bar: gtk::Box,
    pub(super) search_entry: gtk::SearchEntry,
    pub(super) search_count: gtk::Label,
    pub(super) prev: gtk::Button,
    pub(super) next: gtk::Button,
    pub(super) close: gtk::Button,
    pub(super) location: gtk::Box,
    pub(super) path_label: gtk::Label,
    pub(super) file_label: gtk::Label,
    pub(super) sticky: gtk::CheckButton,
    pub(super) open_button: gtk::Button,
    pub(super) clear_button: gtk::Button,
}

impl MapToolbar {
    pub(super) fn new(widget: &gtk::Box, flow: Option<&review_flow::ReviewFlow>) -> Self {
        let tools = gtk::Box::new(H, 8);
        let zoom_out = gtk::Button::with_label("−");
        let zoom_in = gtk::Button::with_label("+");
        let reset = gtk::Button::with_label("100%");
        let fit = gtk::Button::with_label("Fit all");
        fit.set_tooltip_text(Some(
            "Zoom out to see every card, so unchecked files stand out",
        ));
        for b in [&zoom_out, &zoom_in, &reset, &fit] {
            tools.pack_start(b, false, false, 0);
        }
        let filters = FileFilterMenu::new();
        let import = gtk::Button::with_label(if flow.is_some() {
            "Back to folders"
        } else {
            "Import flow JSON"
        });
        tools.pack_start(&filters.button, false, false, 0);
        let info = gtk::Label::new(None);
        info.set_ellipsize(pango::EllipsizeMode::End);
        info.set_max_width_chars(30);
        tools.pack_start(&info, false, false, 0);
        let count = gtk::Label::new(None);
        tools.pack_start(&count, false, false, 8);
        let hint="Middle-drag to pan · Pinch or Ctrl + wheel to zoom · Double-click a file title to zoom and center";
        let help = gtk::Label::new(Some(hint));
        help.set_ellipsize(pango::EllipsizeMode::End);
        help.set_max_width_chars(24);
        help.set_tooltip_text(Some(hint));
        help.set_no_show_all(true);
        help.set_visible(flow.is_none());
        tools.pack_start(&help, true, true, 12);
        let legend = review_flow::legend();
        legend.set_no_show_all(true);
        legend.set_visible(flow.is_some_and(review_flow::ReviewFlow::has_connections));
        tools.pack_start(&legend, false, false, 4);
        tools.pack_end(&import, false, false, 0);
        widget.pack_start(&tools, false, false, 0);
        let references = gtk::CheckButton::with_label("Reference mode");
        let all_connections = gtk::CheckButton::with_label("Show all connections");
        all_connections.set_no_show_all(true);
        all_connections.set_visible(flow.is_some_and(review_flow::ReviewFlow::has_connections));
        all_connections.set_tooltip_text(Some(
            "Draw the complete paths between callers and called methods.",
        ));
        let row = gtk::Box::new(H, 8);
        let picker = gtk::ComboBoxText::new();
        picker.set_tooltip_text(Some("Choose a flow. Follow calls down, returns back up, and the next top-level step to the right."));
        for cell in picker.cells() {
            if let Ok(text) = cell.downcast::<gtk::CellRendererText>() {
                text.set_max_width_chars(58);
                text.set_ellipsize(pango::EllipsizeMode::Middle);
            }
        }
        let related = gtk::MenuButton::new();
        related.set_label("Related diffs");
        related.set_no_show_all(true);
        let has_initial_flow = flow.is_some();
        picker.set_no_show_all(true);
        if let Some(flow) = flow {
            for (i, title) in flow.titles.iter().enumerate() {
                let count = flow.changes.groups[i].files.len();
                picker.append_text(&format!("{title} ({count})"));
            }
            picker.set_active(Some(0));
            picker.show();
        }
        let flow_label = gtk::Label::new(Some("Flow"));
        flow_label.set_no_show_all(true);
        flow_label.set_visible(has_initial_flow);
        crate::theme::style(&flow_label, "muted");
        row.pack_start(&flow_label, false, false, 0);
        row.pack_start(&picker, false, false, 0);
        row.pack_start(&related, false, false, 0);
        row.pack_start(&all_connections, false, false, 0);
        row.pack_end(&references, false, false, 0);
        let flow_description = gtk::Label::new(None);
        flow_description.set_no_show_all(true);
        flow_description.set_xalign(0.0);
        flow_description.set_line_wrap(true);
        flow_description.set_line_wrap_mode(pango::WrapMode::WordChar);
        flow_description.set_max_width_chars(100);
        flow_description.set_selectable(true);
        flow_description.set_margin(8);
        crate::theme::style(&flow_description, "behavior-flow-description");
        let flow_row = gtk::Box::new(V, 0);
        flow_row.pack_start(&row, false, false, 0);
        flow_row.pack_start(&flow_description, false, false, 0);
        widget.pack_start(&flow_row, false, false, 0);
        widget.reorder_child(&flow_row, 0);

        let search_bar = gtk::Box::new(H, 8);
        search_bar.set_no_show_all(true);
        let search_entry = gtk::SearchEntry::new();
        search_entry.set_placeholder_text(Some("Search changed text…"));
        search_bar.pack_start(&search_entry, true, true, 0);
        let search_count = gtk::Label::new(Some("0 hits"));
        search_bar.pack_start(&search_count, false, false, 0);
        let prev = gtk::Button::with_label("Previous");
        let next = gtk::Button::with_label("Next");
        let close = gtk::Button::with_label("Close");
        for b in [&prev, &next, &close] {
            search_bar.pack_start(b, false, false, 0);
        }
        widget.pack_start(&search_bar, false, false, 0);

        let location = gtk::Box::new(H, 16);
        location.set_margin(8);
        let labels = gtk::Box::new(V, 4);
        let path_label = gtk::Label::new(Some("Move to a file to see its path"));
        path_label.set_ellipsize(pango::EllipsizeMode::Middle);
        crate::theme::style(&path_label, "muted");
        let file_label = gtk::Label::new(None);
        file_label.set_ellipsize(pango::EllipsizeMode::End);
        for label in [&path_label, &file_label] {
            label.set_xalign(0.0);
            label.set_selectable(true);
            labels.pack_start(label, false, false, 0);
        }
        location.pack_start(&labels, true, true, 0);
        let sticky = gtk::CheckButton::with_label("Viewed");
        sticky.set_tooltip_text(Some("Toggle Viewed on the selected file (Space or V)"));
        let open_button = gtk::Button::with_label("Open in Zed");
        let clear_button = gtk::Button::with_label("Clear selection");
        sticky.set_sensitive(false);
        open_button.set_sensitive(false);
        clear_button.set_sensitive(false);
        location.pack_start(&sticky, false, false, 0);
        location.pack_start(&open_button, false, false, 0);
        location.pack_start(&clear_button, false, false, 0);
        widget.pack_start(&location, false, false, 0);
        Self {
            tools,
            zoom_out,
            zoom_in,
            reset,
            fit,
            filters,
            import,
            info,
            count,
            help,
            legend,
            references,
            all_connections,
            picker,
            related,
            flow_label,
            flow_description,
            flow_row,
            search_bar,
            search_entry,
            search_count,
            prev,
            next,
            close,
            location,
            path_label,
            file_label,
            sticky,
            open_button,
            clear_button,
        }
    }
}

pub(super) struct ReviewViewport {
    pub(super) scroll: gtk::ScrolledWindow,
    pub(super) board: gtk::Layout,
    pub(super) preview: gtk::DrawingArea,
    pub(super) changes: change_pane::ChangePane,
    pub(super) detail: gtk::Stack,
    pub(super) map_tools: gtk::Box,
    pub(super) feedback: super::review_widgets::ReviewFeedback,
}

impl ReviewViewport {
    pub(super) fn new(widget: &gtk::Box) -> Self {
        let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        // Keep the native scrollbar hit targets outside the selectable diff surface.
        scroll.set_overlay_scrolling(false);
        crate::theme::style(&scroll, "review-scroll");
        scroll.set_kinetic_scrolling(true);
        let board = gtk::Layout::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.add(&board);
        let viewport = gtk::Overlay::new();
        viewport.add(&scroll);
        let preview = gtk::DrawingArea::new();
        preview.set_no_show_all(true);
        viewport.add_overlay(&preview);
        viewport.set_overlay_pass_through(&preview, false);
        let feedback = super::review_widgets::ReviewFeedback::new(&viewport);
        // The zoom preview accepts pointer input, but its window must never
        // overlap the native scrollbar tracks around the map.
        scroll.connect_size_allocate(glib::clone!(@weak preview => move |scroll, _| {
            let Some(page) = scroll.child() else { return };
            let Some((x, y)) = page.translate_coordinates(scroll, 0, 0) else { return };
            let left = x.max(0);
            let right = (scroll.allocated_width() - x - page.allocated_width()).max(0);
            let (start, end) = if scroll.direction() == gtk::TextDirection::Rtl {
                (right, left)
            } else {
                (left, right)
            };
            preview.set_margin_start(start);
            preview.set_margin_end(end);
            preview.set_margin_top(y.max(0));
            preview.set_margin_bottom((scroll.allocated_height() - y - page.allocated_height()).max(0));
        }));
        let changes = change_pane::ChangePane::new();
        let detail = gtk::Stack::new();
        detail.set_homogeneous(false);
        detail.set_size_request(320, -1);
        detail.set_no_show_all(true);
        detail.add_named(&changes.widget, "changes");
        let columns = gtk::Paned::new(H);
        columns.set_widget_name("code-flow-review-columns");
        let map = gtk::Box::new(V, 0);
        let map_tools = gtk::Box::new(H, 6);
        map_tools.set_no_show_all(true);
        crate::theme::style(&map_tools, "map-code-map-tools");
        map.pack_start(&map_tools, false, false, 0);
        map.pack_start(&viewport, true, true, 0);
        columns.pack1(&map, false, true);
        columns.pack2(&detail, true, true);
        let last_width = Cell::new(0);
        let place_divider = |columns: &gtk::Paned| {
            let width = columns.allocated_width();
            if columns.is_mapped()
                && width > 1
                && columns.child2().is_some_and(|detail| detail.is_visible())
            {
                columns.set_position(width * 48 / 100);
            }
        };
        columns.connect_map(move |columns| {
            glib::idle_add_local_once(
                glib::clone!(@weak columns => move || place_divider(&columns)),
            );
        });
        columns.connect_size_allocate(move |columns, allocation| {
            let width = allocation.width();
            if columns.is_mapped() && last_width.replace(width) != width {
                glib::idle_add_local_once(
                    glib::clone!(@weak columns => move || place_divider(&columns)),
                );
            }
        });
        detail.connect_visible_notify(glib::clone!(@weak columns => move |detail| {
            if detail.is_visible() {
                glib::idle_add_local_once(glib::clone!(@weak columns => move || place_divider(&columns)));
            }
        }));
        changes
            .widget
            .connect_visible_notify(glib::clone!(@weak detail => move |_| {
                detail.set_visible(detail.children().iter().any(|child| child.is_visible()));
            }));
        widget.pack_start(&columns, true, true, 0);
        Self {
            scroll,
            board,
            preview,
            changes,
            detail,
            map_tools,
            feedback,
        }
    }
}
