//! A native GTK layout keeps text selectable and lets the scrolled window
//! handle accelerated, two-axis touchpad movement without rebuilding cards.
mod behavior_graph;
mod behavior_inspector;
mod box_review;
mod change_pane;
mod flow_changes;
pub(crate) use flow_changes::patch_hunks;
mod input;
mod model;
mod pan;
mod progress;
mod render;
mod review_flow;
mod zoom;

use gtk::prelude::*;
use gtk::{Orientation::Horizontal as H, Orientation::Vertical as V};
pub(crate) use model::patch_text;
pub use model::{group, is_spec, FilePatch, COLUMNS};
use model::{PatchText, Rect};
use progress::Progress;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
};

#[derive(Debug, Clone)]
pub struct Selection {
    pub path: String,
    pub text: String,
    pub first: i32,
    pub last: i32,
}

struct Card {
    index: usize,
    rect: Rect,
    frame: gtk::Box,
    text: Option<gtk::TextView>,
}

#[derive(Clone, Copy)]
struct Hit {
    file: usize,
    start: i32,
    end: i32,
}

pub type OpenFile = Rc<dyn Fn(&str)>;
type CameraUpdate = Box<dyn FnOnce(&Rc<Canvas>)>;

pub struct Canvas {
    pub merge: String,
    pub widget: gtk::Box,
    pub scroll: gtk::ScrolledWindow,
    board: RefCell<gtk::Layout>,
    preview: gtk::DrawingArea,
    zoom_animation: zoom::ZoomAnimation,
    spec: gtk::ToggleButton,
    info: gtk::Label,
    count: gtk::Label,
    references: gtk::CheckButton,
    all_connections: gtk::CheckButton,
    path_label: gtk::Label,
    file_label: gtk::Label,
    sticky: gtk::CheckButton,
    open_button: gtk::Button,
    clear_button: gtk::Button,
    search_bar: gtk::Box,
    search_entry: gtk::SearchEntry,
    search_count: gtk::Label,

    flow: RefCell<Option<review_flow::ReviewFlow>>,
    folder_backup: RefCell<Option<review_flow::ReviewFlow>>,
    changes: change_pane::ChangePane,
    updating_flows: Cell<bool>,
    graph_group: Cell<usize>,
    graph: std::cell::OnceCell<behavior_graph::BehaviorGraph>,
    files: Vec<FilePatch>,
    patches: Vec<PatchText>,
    expanded_diffs: RefCell<HashSet<usize>>,
    natural_sizes: render::NaturalSizes,
    navigation: RefCell<model::Navigation>,
    paths: HashMap<String, usize>,
    progress: Progress,
    approved: RefCell<Vec<HashSet<usize>>>,
    approved_boxes: RefCell<HashSet<String>>,
    box_changes: RefCell<progress::BoxChanges>,
    viewed: RefCell<HashSet<usize>>,
    open: Option<OpenFile>,
    changed: RefCell<Option<Box<dyn Fn()>>>,
    zoom: Cell<f64>,
    drag: Cell<Option<input::Drag>>,
    center_press: Cell<Option<input::CardPress>>,
    pending_pan: Cell<Option<(f64, f64)>>,
    pan_queued: Cell<bool>,
    key_pan: pan::KeyPan,
    pinch: RefCell<Option<input::Pinch>>,
    cards: RefCell<Vec<Card>>,
    active: Cell<Option<usize>>,
    focused: Cell<Option<usize>>,
    selection: RefCell<Option<Selection>>,
    updating: Cell<bool>,
    hits: RefCell<Vec<Hit>>,
    hit_index: Cell<Option<usize>>,
    search_revision: Cell<usize>,
    render_source: RefCell<Option<glib::SourceId>>,
    generation: Cell<usize>,
    camera_updates: RefCell<Vec<CameraUpdate>>,
}

impl Canvas {
    pub fn shows_flow(&self) -> bool {
        self.flow.borrow().is_some()
    }
    pub fn is_authored(&self) -> bool {
        self.flow
            .borrow()
            .as_ref()
            .is_some_and(|f| f.author.is_some())
    }

    pub fn has_diagrams(&self) -> bool {
        self.flow
            .borrow()
            .as_ref()
            .is_some_and(|f| f.graphs.iter().any(Option::is_some))
    }

    pub fn folder_view_of_diagrams(&self) -> bool {
        self.folder_backup
            .borrow()
            .as_ref()
            .is_some_and(|f| f.graphs.iter().any(Option::is_some))
    }

    pub fn new(
        files: Vec<FilePatch>,
        scope: &str,
        merge: &str,
        head: &str,
        bundle: Option<&[u8]>,
        open: Option<OpenFile>,
    ) -> Result<Rc<Self>, String> {
        let progress = Progress::open(scope, merge, head)?;
        let patches: Vec<_> = files.iter().map(|f| patch_text(&f.patch)).collect();
        let paths = files
            .iter()
            .enumerate()
            .map(|(i, f)| (f.path.clone(), i))
            .collect();
        let flow = bundle
            .map(|bytes| {
                review_flow::ReviewFlow::load(bytes, merge, head, &paths, &files, &patches)
            })
            .transpose()?;
        let box_changes = match &flow {
            Some(flow) => progress
                .reconcile_boxes(&flow.box_reviews, &files)
                .map_err(|e| e.to_string())?,
            None => progress::BoxChanges::default(),
        };
        let approved_boxes = progress.approved_boxes().map_err(|e| e.to_string())?;
        let mut viewed = HashSet::new();
        let mut approved = Vec::with_capacity(files.len());
        for (i, f) in files.iter().enumerate() {
            let all = patches[i].review_rows();
            let rows = progress.approved_rows(f, all).map_err(|e| e.to_string())?;
            if !all.is_empty() && rows.len() == all.len() {
                viewed.insert(i);
            }
            approved.push(rows);
        }
        let widget = gtk::Box::new(V, 8);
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
        let spec = gtk::ToggleButton::with_label("Hide specs");
        spec.set_tooltip_text(Some(
            "Hide spec/test files (*.spec.*, *.test.*, test_*.py, spec folders) to reduce noise",
        ));
        let import = gtk::Button::with_label(if flow.is_some() {
            "Back to folders"
        } else {
            "Import flow JSON"
        });
        tools.pack_start(&spec, false, false, 0);
        let info = gtk::Label::new(None);
        info.set_ellipsize(pango::EllipsizeMode::End);
        info.set_max_width_chars(30);
        tools.pack_start(&info, false, false, 0);
        let count = gtk::Label::new(None);
        tools.pack_start(&count, false, false, 8);
        let hint="Middle-drag to pan · Pinch or Ctrl + wheel to zoom · Ctrl + double-click a card to center it · Hover filename for full path";
        let help = gtk::Label::new(Some(hint));
        help.set_ellipsize(pango::EllipsizeMode::End);
        help.set_max_width_chars(24);
        help.set_tooltip_text(Some(hint));
        help.set_no_show_all(true);
        help.set_visible(flow.is_none());
        tools.pack_start(&help, true, true, 12);
        let legend = review_flow::legend();
        legend.set_no_show_all(true);
        legend.set_visible(
            flow.as_ref()
                .is_some_and(review_flow::ReviewFlow::has_connections),
        );
        tools.pack_start(&legend, false, false, 4);
        tools.pack_end(&import, false, false, 0);
        widget.pack_start(&tools, false, false, 0);
        let references = gtk::CheckButton::with_label("Reference mode");
        let all_connections = gtk::CheckButton::with_label("Show all connections");
        all_connections.set_no_show_all(true);
        all_connections.set_visible(
            flow.as_ref()
                .is_some_and(review_flow::ReviewFlow::has_connections),
        );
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
        if let Some(flow) = &flow {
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
        let sticky = gtk::CheckButton::with_label("Viewed (V)");
        let open_button = gtk::Button::with_label("Open in Zed");
        let clear_button = gtk::Button::with_label("Clear selection");
        sticky.set_sensitive(false);
        open_button.set_sensitive(false);
        clear_button.set_sensitive(false);
        location.pack_start(&sticky, false, false, 0);
        location.pack_start(&open_button, false, false, 0);
        location.pack_start(&clear_button, false, false, 0);
        widget.pack_start(&location, false, false, 0);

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
        let split = gtk::Paned::new(V);
        split.pack1(&viewport, true, false);
        let changes = change_pane::ChangePane::new();
        let columns = gtk::Paned::new(H);
        columns.pack1(&split, true, false);
        columns.pack2(&changes.widget, false, true);
        widget.pack_start(&columns, true, true, 0);
        let natural_sizes = render::NaturalSizes::new(files.len());
        let canvas = Rc::new(Self {
            merge: merge.to_owned(),
            widget,
            scroll,
            board: RefCell::new(board),
            preview,
            zoom_animation: zoom::ZoomAnimation::default(),
            spec,
            info,
            count,
            references,
            all_connections,
            path_label,
            file_label,
            sticky,
            open_button,
            clear_button,
            search_bar,
            search_entry,
            search_count,
            flow: RefCell::new(flow),
            folder_backup: RefCell::default(),
            changes,
            updating_flows: Cell::new(false),
            graph_group: Cell::new(0),
            graph: std::cell::OnceCell::new(),
            files,
            patches,
            natural_sizes,
            expanded_diffs: RefCell::default(),
            navigation: RefCell::default(),
            paths,
            progress,
            approved: RefCell::new(approved),
            approved_boxes: RefCell::new(approved_boxes),
            box_changes: RefCell::new(box_changes),
            viewed: RefCell::new(viewed),
            open,
            changed: RefCell::default(),
            zoom: Cell::new(1.0),
            drag: Cell::default(),
            center_press: Cell::default(),
            pending_pan: Cell::default(),
            pan_queued: Cell::new(false),
            key_pan: pan::KeyPan::default(),
            pinch: RefCell::default(),
            cards: RefCell::default(),
            active: Cell::default(),
            focused: Cell::default(),
            selection: RefCell::default(),
            updating: Cell::new(false),
            hits: RefCell::default(),
            hit_index: Cell::default(),
            search_revision: Cell::default(),
            render_source: RefCell::default(),
            generation: Cell::default(),
            camera_updates: RefCell::default(),
        });
        let graph = behavior_graph::BehaviorGraph::new(
            &canvas,
            &split,
            [tools, flow_row, location],
            &import,
            &picker,
        );
        let _ = canvas.graph.set(graph);
        let update_links = glib::clone!(@weak canvas, @weak related => move |picker: &gtk::ComboBoxText| {
            let menu = gtk::Menu::new();
            let flow = canvas.flow.borrow();
            let entries = picker.active().and_then(|i|flow.as_ref()?.links.get(i as usize));
            for (step,path) in entries.into_iter().flatten() {
                let item = gtk::MenuItem::with_label(&format!("{step} → {path}"));
                let path=path.clone();
                item.connect_activate(glib::clone!(@weak canvas => move |_|canvas.jump_to_file(&path)));
                menu.append(&item);
            }
            menu.show_all();
            related.set_popup(Some(&menu));
            related.set_visible(!menu.children().is_empty());
        });
        update_links(&picker);
        picker.connect_changed(update_links);
        let update_description = glib::clone!(@weak canvas, @weak flow_description => move |picker: &gtk::ComboBoxText| {
            let flow = canvas.flow.borrow();
            let text = picker.active().and_then(|i| {
                let flow = flow.as_ref()?;
                flow.descriptions.get(i as usize)?.as_deref()
            });
            flow_description.set_text(text.unwrap_or(""));
            flow_description.set_visible(text.is_some());
            if let Some(flow) = flow.as_ref() {
                let title = picker.active().and_then(|i| flow.titles.get(i as usize));
                let tooltip = title.map(|title| match &flow.author {
                    Some(author) => format!("{title}\n{author}"),
                    None => title.clone(),
                });
                picker.set_tooltip_text(tooltip.as_deref());
            }
        });
        update_description(&picker);
        picker.connect_changed(update_description.clone());
        picker.connect_changed(glib::clone!(@weak canvas => move |picker| {
            if canvas.updating_flows.get() { return }
            if let Some(column) = picker.active() {
                let was_graph = canvas.behavior().is_some();
                canvas.graph_group.set(column as usize);
                canvas.changes.update(&canvas, false);
                let is_graph = canvas.behavior().is_some();
                if was_graph || is_graph {
                    canvas.change_graph();
                    if is_graph { return; }
                }
                let target = canvas.flow.borrow().as_ref().and_then(|flow| {
                    flow.positions.iter().enumerate()
                        .filter(|(i, p)| p.0 == column as usize && (!canvas.spec.is_active() || !is_spec(&canvas.files[*i].path)))
                        .min_by_key(|(_, p)| (flow.grid[p.0][p.1], p.2)).map(|(i, _)| i)
                });
                if let Some(i) = target { canvas.jump_to_file(&canvas.files[i].path); }
            }
        }));
        let merge = merge.to_owned();
        let head = head.to_owned();
        import.connect_clicked(glib::clone!(@weak canvas => move |button| {
            if has_initial_flow {
                let previous = canvas.flow.replace(canvas.folder_backup.take());
                canvas.folder_backup.replace(previous);
                canvas.graph_group.set(0);
                let showing = canvas.flow.borrow().is_some();
                button.set_label(if showing { "Back to folders" } else { "Review by flow" });
                picker.set_visible(showing);
                flow_label.set_visible(showing);
                related.set_visible(showing && picker.active().is_some_and(|i|canvas.flow.borrow().as_ref().is_some_and(|f|!f.links[i as usize].is_empty())));
                canvas.clear_selection();
                canvas.active.set(None);
                canvas.render();
                picker.set_active(Some(0));
                update_description(&picker);
                canvas.pan_to((0.0, 0.0));
            } else {
                canvas.graph_group.set(0);
                canvas.toggle_review_flow(button, &merge, &head);
                picker.remove_all();
                if let Some(flow) = canvas.flow.borrow().as_ref() {
                    for title in &flow.titles { picker.append_text(title); }
                }
                picker.set_visible(canvas.shows_flow());
                flow_label.set_visible(canvas.shows_flow());
                if canvas.shows_flow() {picker.set_active(Some(0));}
                update_description(&picker);
            }
            let connections = canvas.flow.borrow().as_ref().is_some_and(review_flow::ReviewFlow::has_connections);
            legend.set_visible(connections);
            canvas.all_connections.set_visible(connections);
            help.set_visible(!canvas.shows_flow());
        }));
        for (button, action) in [(&zoom_in, 1.2), (&zoom_out, 1.0 / 1.2), (&reset, 0.0)] {
            let weak = Rc::downgrade(&canvas);
            button.connect_clicked(move |_| {
                if let Some(c) = weak.upgrade() {
                    c.set_zoom(if action == 0.0 {
                        1.0
                    } else {
                        c.zoom_target() * action
                    })
                }
            });
        }
        canvas
            .all_connections
            .connect_toggled(glib::clone!(@weak canvas => move |_| {
                canvas.render();
                if let Some(i) = canvas.active.get() {
                    canvas.after_layout(move |c| c.center_view(i));
                }
            }));
        canvas
            .references
            .connect_toggled(glib::clone!(@weak canvas => move |_| {
                canvas.update_reference_output();
            }));
        fit.connect_clicked(glib::clone!(@weak canvas => move |_| canvas.fit_all()));
        canvas
            .spec
            .connect_toggled(glib::clone!(@weak canvas => move |_| canvas.search_changed()));
        close.connect_clicked(glib::clone!(@weak canvas => move |_| canvas.close_search()));
        prev.connect_clicked(glib::clone!(@weak canvas => move |_| canvas.search_next(-1)));
        next.connect_clicked(glib::clone!(@weak canvas => move |_| canvas.search_next(1)));
        canvas
            .search_entry
            .connect_search_changed(glib::clone!(@weak canvas => move |_| canvas.search_changed()));
        canvas.search_entry.connect_key_press_event(glib::clone!(@weak canvas => @default-return glib::Propagation::Proceed, move |_,e| {
            use gdk::keys::constants as key;
            match e.keyval() {
                key::Escape => canvas.close_search(),
                key::Return | key::KP_Enter => canvas.search_next(if e.state().contains(gdk::ModifierType::SHIFT_MASK) {-1} else {1}),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        }));
        canvas.sticky.connect_toggled(glib::clone!(@weak canvas => move |b| {
            if !canvas.updating.get() { if let Some(i)=canvas.active.get(){canvas.set_viewed(i,b.is_active());} }
        }));
        canvas
            .open_button
            .connect_clicked(glib::clone!(@weak canvas => move |_| {
                if let (Some(file),Some(open))=(canvas.active_file(),&canvas.open) {
                    if !file.status.starts_with('D'){open(&file.path);}
                }
            }));
        canvas
            .clear_button
            .connect_clicked(glib::clone!(@weak canvas => move |_| canvas.clear_selection()));
        canvas.bind_input(&*canvas.board.borrow(), None);
        canvas.bind_zoom_preview();
        canvas.bind_key_pan();
        canvas.pinch.replace(Some(input::pinch(&canvas)));
        Ok(canvas)
    }

    pub fn files(&self) -> &[FilePatch] {
        &self.files
    }
    pub fn active_file(&self) -> Option<&FilePatch> {
        self.active.get().map(|i| &self.files[i])
    }
    pub fn selection(&self) -> Option<Selection> {
        self.selection.borrow().clone()
    }
    pub fn file_review_marker(&self, i: usize) -> &'static str {
        if self.viewed.borrow().contains(&i) {
            "✓"
        } else if self.approved.borrow()[i].is_empty() {
            "○"
        } else {
            "◐"
        }
    }
    pub fn on_viewed_changed(&self, callback: impl Fn() + 'static) {
        self.changed.replace(Some(Box::new(callback)));
    }
    pub fn toggle_viewed(self: &Rc<Self>) {
        if let Some(graph) = self.behavior() {
            graph.toggle_box(self);
            return;
        }
        // Resolve the active file at dispatch. A previous V or arrow in this
        // same burst may have advanced to a different card.
        self.after_zoom(|c| {
            if let Some(i) = c.active.get() {
                let value = !c.viewed.borrow().contains(&i);
                c.apply_viewed(i, value);
            }
        });
    }
    fn set_viewed(self: &Rc<Self>, i: usize, value: bool) {
        self.after_zoom(move |c| c.apply_viewed(i, value));
    }
    fn file_progress(&self, i: usize) -> (usize, usize) {
        (
            self.approved.borrow()[i].len(),
            self.patches[i].review_rows().len(),
        )
    }
    pub fn shows_box_graph(&self) -> bool {
        self.behavior().is_some()
    }
    pub fn navigate_step(self: &Rc<Self>, forward: bool) {
        if let Some(graph) = self.behavior() {
            graph.navigate_step(self, forward);
        }
    }
    fn box_approved(&self, node: usize) -> bool {
        self.flow
            .borrow()
            .as_ref()
            .and_then(|f| f.box_reviews.get(self.graph_group.get()))
            .and_then(|boxes| boxes.get(node))
            .is_some_and(|b| self.approved_boxes.borrow().contains(&b.key))
    }
    fn all_box_progress(&self) -> Option<(usize, usize)> {
        let flow = self.flow.borrow();
        let groups = &flow.as_ref()?.box_reviews;
        if groups.iter().filter(|g| !g.is_empty()).count() < 2 {
            return None;
        }
        let markers = self.approved_boxes.borrow();
        let done = groups
            .iter()
            .flatten()
            .filter(|b| markers.contains(&b.key))
            .count();
        Some((done, groups.iter().map(Vec::len).sum()))
    }
    fn set_box_approved(&self, node: usize, value: bool) {
        let flow = self.flow.borrow();
        let Some(b) = flow
            .as_ref()
            .and_then(|f| f.box_reviews.get(self.graph_group.get()))
            .and_then(|boxes| boxes.get(node))
        else {
            return;
        };
        match self.progress.set_box(b, &self.files, &self.patches, value) {
            Ok(files) => {
                if value {
                    self.approved_boxes.borrow_mut().insert(b.key.clone());
                } else {
                    self.approved_boxes.borrow_mut().remove(&b.key);
                }
                for (index, rows) in files {
                    self.update_approved_rows(index, rows);
                }
                self.refresh_review_controls();
            }
            Err(e) => self.review_error(&e),
        }
    }
    fn review_error(&self, error: &rusqlite::Error) {
        if let Some(graph) = self.behavior() {
            graph.sync_progress(self);
            graph.inspector.sync_viewed();
            graph.show_progress_error(&error.to_string());
        } else {
            self.count
                .set_text(&format!("Could not save review progress: {error}"));
        }
    }
    fn review_rows_in(&self, i: usize, range: std::ops::Range<usize>) -> &[usize] {
        let rows = self.patches[i].review_rows();
        let start = rows.partition_point(|&r| r < range.start);
        let len = rows[start..].partition_point(|&r| r < range.end);
        &rows[start..start + len]
    }
    fn snippet_progress(&self, i: usize, range: std::ops::Range<usize>) -> (usize, usize) {
        let rows = self.review_rows_in(i, range);
        let approved = self.approved.borrow();
        (
            rows.iter().filter(|r| approved[i].contains(r)).count(),
            rows.len(),
        )
    }
    fn next_unreviewed_row(&self, i: usize, from: usize) -> Option<usize> {
        let rows = self.patches[i].review_rows();
        let start = rows.partition_point(|&r| r < from);
        let approved = self.approved.borrow();
        rows[start..]
            .iter()
            .chain(&rows[..start])
            .copied()
            .find(|r| !approved[i].contains(r))
    }
    fn set_snippet_reviewed(&self, i: usize, range: std::ops::Range<usize>, value: bool) {
        let all = self.patches[i].review_rows();
        let rows = self.review_rows_in(i, range);
        if rows.is_empty() {
            return;
        }
        match self.progress.set_rows(&self.files[i], all, rows, value) {
            Ok(approved) => {
                self.update_approved_rows(i, approved);
                self.refresh_review_controls();
            }
            Err(e) => self.review_error(&e),
        }
    }
    fn update_approved_rows(&self, i: usize, approved: HashSet<usize>) {
        if !approved.is_empty() && approved.len() == self.patches[i].review_rows().len() {
            self.viewed.borrow_mut().insert(i);
        } else {
            self.viewed.borrow_mut().remove(&i);
        }
        self.approved.borrow_mut()[i] = approved;
    }
    fn reload_box_markers(&self) {
        match self.progress.approved_boxes() {
            Ok(markers) => {
                self.approved_boxes.replace(markers);
            }
            Err(e) => self.review_error(&e),
        }
    }
    fn refresh_review_controls(&self) {
        if let Some(graph) = self.behavior() {
            graph.sync_progress(self);
            graph.inspector.sync_viewed();
        }
        self.update_location();
        if let Some(callback) = &*self.changed.borrow() {
            callback();
        }
    }
    fn apply_viewed(self: &Rc<Self>, i: usize, value: bool) {
        if let Err(e) = self.progress.set(&self.files[i], value) {
            self.count
                .set_text(&format!("Could not save viewed marker: {e}"));
            eprintln!("Could not save viewed marker: {e}");
            self.update_location();
            return;
        }
        self.reload_box_markers();
        self.approved.borrow_mut()[i] = if value {
            self.patches[i].review_rows().iter().copied().collect()
        } else {
            HashSet::new()
        };
        let next = if value {
            let mut viewed = self.viewed.borrow_mut();
            viewed.insert(i);
            self.navigation.borrow().next_unviewed(i, &viewed)
        } else {
            self.viewed.borrow_mut().remove(&i);
            None
        };
        if let Some(graph) = self.behavior() {
            graph.sync_progress(self);
            graph.inspector.sync_viewed();
            self.update_location();
        } else {
            self.render();
            if let Some(next) = next {
                // Select synchronously so a repeated V acts on the next file even
                // before GTK finishes allocating the newly collapsed card.
                self.select_file(next);
                self.after_layout(move |c| c.center(next));
            } else {
                self.jump_to_file(&self.files[i].path);
            }
        }
        if let Some(callback) = &*self.changed.borrow() {
            callback();
        }
    }
    fn update_reference_output(&self) {
        // The review builder deliberately does not resolve or infer dependency
        // edges. Preserve the original per-file summary when the mode is used.
        let summary = self
            .active_file()
            .filter(|_| self.references.is_active())
            .map(|file| {
                format!(
                    "Reference links for {}\nFile dependencies are not analyzed for this review.",
                    file.path
                )
            });
        self.references.set_tooltip_text(summary.as_deref());
    }

    fn update_location(&self) {
        let active = self.active.get();
        let previous = self.focused.replace(active);
        if previous != active {
            self.update_reference_output();
            for c in self.cards.borrow().iter() {
                if Some(c.index) == previous {
                    c.frame.style_context().remove_class("focused-card");
                }
                if Some(c.index) == active {
                    crate::theme::style(&c.frame, "focused-card");
                }
            }
        }
        self.updating.set(true);
        if let Some(i) = active {
            let file = &self.files[i];
            let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
            self.path_label.set_text(&if folder.is_empty() {
                "(repository root)".into()
            } else {
                folder.replace('/', " › ")
            });
            self.path_label.set_tooltip_text(Some(&file.path));
            if let Some(flow) = self.flow.borrow().as_ref() {
                let (column, step, _) = flow.positions[i];
                let context = format!(
                    "{} › {} · {}",
                    flow.titles[column], flow.steps[column][step], name
                );
                self.file_label.set_text(&context);
                self.file_label.set_tooltip_text(Some(&context));
            } else {
                self.file_label.set_text(name);
                self.file_label.set_tooltip_text(None);
            }
            self.sticky.set_active(self.viewed.borrow().contains(&i));
            self.open_button
                .set_sensitive(self.open.is_some() && !file.status.starts_with('D'));
        } else {
            self.path_label.set_text("No file selected");
            self.path_label.set_tooltip_text(None);
            self.file_label.set_text("");
            self.sticky.set_active(false);
            self.open_button.set_sensitive(false);
        }
        self.sticky.set_sensitive(active.is_some());
        self.updating.set(false);
    }
    fn clear_selection(&self) {
        self.updating.set(true);
        for c in self.cards.borrow().iter() {
            if let Some(buffer) = c.text.as_ref().and_then(|t| t.buffer()) {
                buffer.place_cursor(&buffer.start_iter());
            }
        }
        self.selection.take();
        self.clear_button.set_sensitive(false);
        self.clear_button.set_tooltip_text(None);
        self.updating.set(false);
    }
    pub fn open_search(&self) {
        self.search_bar.set_no_show_all(false);
        self.search_bar.show_all();
        self.search_entry.grab_focus();
    }
    fn close_search(&self) {
        self.search_entry.set_text("");
        self.search_bar.hide();
        self.search_bar.set_no_show_all(true);
    }
    fn search_changed(self: &Rc<Self>) {
        // Typing and toggling specs while a zoom settles can supersede a
        // search. Rebuild once for the latest query/filter on the new board.
        let revision = self.search_revision.get().wrapping_add(1);
        self.search_revision.set(revision);
        self.after_zoom(move |c| {
            if c.search_revision.get() == revision {
                c.find_hits();
            }
        });
    }
    fn find_hits(self: &Rc<Self>) {
        let query = self.search_entry.text();
        let mut hits = Vec::new();
        if !query.is_empty() {
            let regex = regex::RegexBuilder::new(&regex::escape(&query))
                .case_insensitive(true)
                .build()
                .expect("escaped query");
            for (i, f) in self.files.iter().enumerate() {
                if self.spec.is_active() && is_spec(&f.path) {
                    continue;
                }
                let content = &self.patches[i].content;
                let (mut pos, mut chars) = (0, 0);
                for m in regex.find_iter(content) {
                    let start = chars + content[pos..m.start()].chars().count() as i32;
                    chars = start + m.as_str().chars().count() as i32;
                    pos = m.end();
                    hits.push(Hit {
                        file: i,
                        start,
                        end: chars,
                    });
                }
            }
        }
        self.search_count.set_text(&format!("{} hits", hits.len()));
        self.hits.replace(hits);
        self.hit_index.set(None);
        if self.behavior().is_none() {
            self.render();
        }
        self.search_next(1);
    }
    fn search_next(self: &Rc<Self>, step: i32) {
        if self.zoom_in_flight() {
            self.after_zoom(move |c| c.search_next(step));
            return;
        }
        let n = self.hits.borrow().len();
        if n == 0 {
            return;
        }
        let index =
            (self.hit_index.get().map_or(-1, |v| v as i32) + step).rem_euclid(n as i32) as usize;
        if let Some(old) = self.hit_index.replace(Some(index)) {
            let old = self.hits.borrow()[old];
            self.highlight_hit(old, false);
        }
        let hit = self.hits.borrow()[index];
        self.search_count.set_text(&format!("{} / {n}", index + 1));
        if self.behavior().is_some() {
            self.jump_to_file(&self.files[hit.file].path);
            if let Some(graph) = self.behavior() {
                graph.inspector.highlight_hit(hit);
            }
            return;
        }
        self.jump_to_file(&self.files[hit.file].path);
        self.after_layout(move |c| c.highlight_hit(hit, true));
    }
    fn highlight_hit(&self, hit: Hit, current: bool) {
        let cards = self.cards.borrow();
        let Some(card) = cards.iter().find(|c| c.index == hit.file) else {
            return;
        };
        let Some(text) = &card.text else {
            return;
        };
        let buffer = text.buffer().unwrap();
        let start = buffer.iter_at_offset(hit.start);
        let end = buffer.iter_at_offset(hit.end);
        if current {
            buffer.apply_tag_by_name("search-current", &start, &end);
            let glyph = text.iter_location(&start);
            let (x, y) =
                text.buffer_to_window_coords(gtk::TextWindowType::Widget, glyph.x(), glyph.y());
            if let Some((x, y)) = text.translate_coordinates(&card.frame, x, y) {
                let x = card.rect.x + f64::from(x);
                let y = card.rect.y + f64::from(y);
                self.scroll
                    .hadjustment()
                    .clamp_page((x - 12.0).max(0.0), x + 12.0);
                self.scroll
                    .vadjustment()
                    .clamp_page((y - 12.0).max(0.0), y + f64::from(glyph.height()) + 12.0);
            }
        } else {
            buffer.remove_tag_by_name("search-current", &start, &end);
        }
    }
    fn after_layout(self: &Rc<Self>, f: impl FnOnce(&Rc<Canvas>) + 'static) {
        // A reflow may queue both a camera restore and subsequent relative pans.
        // Dispatch them in input order after GTK allocates the new bounds.
        let mut updates = self.camera_updates.borrow_mut();
        let schedule = updates.is_empty();
        updates.push(Box::new(f));
        if !schedule {
            return;
        }
        let weak = Rc::downgrade(self);
        let generation = self.generation.get();
        glib::idle_add_local_once(move || {
            let Some(c) = weak.upgrade() else {
                return;
            };
            if c.generation.get() == generation {
                let updates = c.camera_updates.take();
                for update in updates {
                    if c.generation.get() != generation {
                        break;
                    }
                    update(&c);
                }
            }
        });
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        if let Some(id) = self.render_source.get_mut().take() {
            id.remove();
        }
    }
}
