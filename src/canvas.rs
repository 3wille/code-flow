//! A native GTK layout keeps text selectable and lets the scrolled window
//! handle accelerated, two-axis touchpad movement without rebuilding cards.
mod behavior_graph;
mod behavior_inspector;
mod box_review;
mod change_pane;
mod code_selection;
mod definition_view;
mod diff_syntax;
mod flow_changes;
mod flow_patch;
mod review_widgets;
pub(crate) use flow_changes::patch_hunks;
mod input;
mod model;
mod pan;
mod patch_view;
mod progress;
mod render;
mod review_flow;
mod review_focus;
mod review_position;
mod session;
mod surface;
mod zoom;

use gtk::prelude::*;
use gtk::{Orientation::Horizontal as H, Orientation::Vertical as V};
pub(crate) use model::patch_text;
pub(crate) fn review_diff_text(raw: &str) -> gtk::TextView {
    let patch = model::patch_text(raw);
    let text = patch_view::text();
    text.set_left_margin(8);
    text.set_right_margin(8);
    patch_view::set_patch(&text.buffer().unwrap(), &patch, &patch.content, 0);
    text
}
pub use model::{group, is_spec, FilePatch, COLUMNS};
use model::{PatchText, Rect};
use session::ReviewSession;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::PathBuf,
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
    feedback: review_widgets::ReviewFeedback,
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
    position_path: PathBuf,
    resume_step: Cell<Option<(usize, usize)>>,
    graph: std::cell::OnceCell<behavior_graph::BehaviorGraph>,
    files: Vec<FilePatch>,
    patches: Vec<PatchText>,
    expanded_diffs: RefCell<HashSet<usize>>,
    natural_sizes: render::NaturalSizes,
    navigation: RefCell<model::Navigation>,
    paths: HashMap<String, usize>,
    review: ReviewSession,
    evidence_approvals: RefCell<Vec<behavior_graph::EvidenceApproval>>,
    evidence_shortcut: RefCell<Option<behavior_graph::EvidenceShortcut>>,
    evidence_focus: Cell<Option<(usize, usize)>>,
    evidence_excerpt: Cell<Option<(usize, usize)>>,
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
        let review = ReviewSession::open(scope, merge, head, flow.as_ref(), &files, &patches)?;
        let has_initial_flow = flow.is_some();
        let position_path = review_position::ReviewPosition::path(scope, merge, head);
        let resume = flow
            .as_ref()
            .and_then(|flow| review_position::ReviewPosition::load(&position_path)?.locate(flow));
        let widget = gtk::Box::new(V, 8);
        let surface::MapToolbar {
            tools,
            zoom_out,
            zoom_in,
            reset,
            fit,
            spec,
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
        } = surface::MapToolbar::new(&widget, flow.as_ref());

        let surface::ReviewViewport {
            scroll,
            board,
            preview,
            changes,
            detail,
            map_tools,
            feedback,
        } = surface::ReviewViewport::new(&widget);
        if let Some((group, _, _)) = resume {
            picker.set_active(Some(group as u32));
        }
        let natural_sizes = render::NaturalSizes::new(files.len());
        let canvas = Rc::new(Self {
            merge: merge.to_owned(),
            widget,
            scroll,
            board: RefCell::new(board),
            preview,
            feedback,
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
            graph_group: Cell::new(resume.map_or(0, |(group, _, _)| group)),
            position_path,
            resume_step: Cell::new(resume.map(|(_, node, step)| (node, step))),
            graph: std::cell::OnceCell::new(),
            files,
            patches,
            natural_sizes,
            expanded_diffs: RefCell::default(),
            navigation: RefCell::default(),
            paths,
            review,
            evidence_approvals: RefCell::default(),
            evidence_shortcut: RefCell::default(),
            evidence_focus: Cell::new(None),
            evidence_excerpt: Cell::new(None),
            open,
            changed: RefCell::default(),
            zoom: Cell::new(0.90),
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
            &detail,
            &map_tools,
            [tools, flow_row, location],
            &import,
            &picker,
        );
        let _ = canvas.graph.set(graph);
        canvas.changes.bind_definition(&canvas, head);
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
                canvas.graph_group.set(column as usize);
                canvas.change_graph();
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

    pub fn chat_file(&self) -> Option<&FilePatch> {
        if let Some((group, file)) = self.evidence_focus.get() {
            if group == self.graph_group.get() {
                return self.files.get(file);
            }
        }
        self.active_file()
    }

    pub fn chat_source_line(&self) -> Option<usize> {
        self.behavior()?.chat_source_line(self)
    }

    pub fn chat_excerpt(&self) -> Option<String> {
        let (file, offset) = self.evidence_excerpt.get()?;
        let flow = self.flow.borrow();
        let changes = flow.as_ref()?.changes.groups.get(self.graph_group.get())?;
        let patch = &self.files.get(file)?.patch;
        let entry = changes.files.iter().find(|entry| entry.file == file)?;
        let hunk = entry.evidence.iter().find(|hunk| hunk.start == offset)?;
        Some(
            hunk.rows
                .iter()
                .flat_map(|row| patch[row.clone()].chars())
                .take(12_000)
                .collect(),
        )
    }
    pub fn selection(&self) -> Option<Selection> {
        self.changes
            .selection(self)
            .or_else(|| self.selection.borrow().clone())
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
            self.sticky
                .set_active(self.review.viewed.borrow().contains(&i));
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
