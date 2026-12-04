//! Review state and persistence. GTK views read session state and dispatch actions through Canvas.
use super::{
    box_review::BoxReview,
    progress::{BoxChanges, Progress},
    review_flow::ReviewFlow,
    *,
};

pub(super) struct ReviewSession {
    progress: Progress,
    pub(super) approved: RefCell<Vec<HashSet<usize>>>,
    pub(super) manually_approved: RefCell<Vec<HashSet<usize>>>,
    pub(super) approved_boxes: RefCell<HashSet<String>>,
    pub(super) box_changes: RefCell<BoxChanges>,
    pub(super) viewed: RefCell<HashSet<usize>>,
}

impl ReviewSession {
    pub(super) fn open(
        scope: &str,
        merge: &str,
        head: &str,
        flow: Option<&ReviewFlow>,
        files: &[FilePatch],
        patches: &[PatchText],
    ) -> Result<Self, String> {
        let progress = Progress::open(scope, merge, head)?;
        let box_changes = match flow {
            Some(flow) => progress
                .reconcile_boxes(&flow.box_reviews, files)
                .map_err(|e| e.to_string())?,
            None => BoxChanges::default(),
        };
        let approved_boxes = progress.approved_boxes().map_err(|e| e.to_string())?;
        let mut viewed = HashSet::new();
        let mut approved = Vec::with_capacity(files.len());
        let mut manually_approved = Vec::with_capacity(files.len());
        for (i, f) in files.iter().enumerate() {
            let all = patches[i].review_rows();
            let rows = progress.approvals(f, all).map_err(|e| e.to_string())?;
            if !all.is_empty() && rows.effective.len() == all.len() {
                viewed.insert(i);
            }
            approved.push(rows.effective);
            manually_approved.push(rows.manual);
        }
        Ok(Self {
            progress,
            approved: RefCell::new(approved),
            manually_approved: RefCell::new(manually_approved),
            approved_boxes: RefCell::new(approved_boxes),
            box_changes: RefCell::new(box_changes),
            viewed: RefCell::new(viewed),
        })
    }

    pub(super) fn reconcile(&self, flow: &ReviewFlow, files: &[FilePatch]) -> rusqlite::Result<()> {
        let changes = self.progress.reconcile_boxes(&flow.box_reviews, files)?;
        self.approved_boxes.replace(self.progress.approved_boxes()?);
        self.box_changes.replace(changes);
        Ok(())
    }

    fn set_effective(&self, file: usize, total: usize, approved: HashSet<usize>) {
        if total > 0 && approved.len() == total {
            self.viewed.borrow_mut().insert(file);
        } else {
            self.viewed.borrow_mut().remove(&file);
        }
        self.approved.borrow_mut()[file] = approved;
    }

    fn set_box(
        &self,
        item: &BoxReview,
        files: &[FilePatch],
        patches: &[PatchText],
        value: bool,
    ) -> rusqlite::Result<()> {
        let rows = self.progress.set_box(item, files, patches, value)?;
        if value {
            self.approved_boxes.borrow_mut().insert(item.key.clone());
        } else {
            self.approved_boxes.borrow_mut().remove(&item.key);
        }
        for (file, rows) in rows {
            self.manually_approved.borrow_mut()[file] = rows.manual;
            self.set_effective(file, patches[file].review_rows().len(), rows.effective);
        }
        Ok(())
    }

    fn set_rows(
        &self,
        file: usize,
        patch: &FilePatch,
        all: &[usize],
        rows: &[usize],
        value: bool,
    ) -> rusqlite::Result<()> {
        let approved = self.progress.set_rows(patch, all, rows, value)?;
        self.manually_approved.borrow_mut()[file] = approved.manual;
        self.set_effective(file, all.len(), approved.effective);
        Ok(())
    }

    fn set_file(
        &self,
        file: usize,
        patch: &FilePatch,
        all: &[usize],
        value: bool,
    ) -> rusqlite::Result<()> {
        self.progress.set(patch, value)?;
        self.approved_boxes.replace(self.progress.approved_boxes()?);
        let approved = if value {
            all.iter().copied().collect()
        } else {
            HashSet::new()
        };
        self.manually_approved.borrow_mut()[file] = approved.clone();
        self.set_effective(file, all.len(), approved);
        Ok(())
    }
}

/// Active review scopes. A graph with no focused target never falls back to a file.
#[derive(Debug, PartialEq, Eq)]
enum ReviewTarget {
    EvidenceSelection,
    EvidenceFile,
    FlowBox(usize),
    FolderFile,
    NoTarget,
}

impl ReviewTarget {
    fn resolve(selection: bool, evidence: bool, graph_box: Option<Option<usize>>) -> Self {
        match (selection, evidence, graph_box) {
            (true, _, _) => Self::EvidenceSelection,
            (_, true, _) => Self::EvidenceFile,
            (_, _, Some(Some(node))) => Self::FlowBox(node),
            (_, _, Some(None)) => Self::NoTarget,
            (_, _, None) => Self::FolderFile,
        }
    }
}

#[test]
fn routes_review_key_to_the_active_surface_without_falling_back_from_a_graph() {
    assert_eq!(
        ReviewTarget::resolve(true, true, Some(Some(2))),
        ReviewTarget::EvidenceSelection
    );
    assert_eq!(
        ReviewTarget::resolve(false, true, Some(Some(2))),
        ReviewTarget::EvidenceFile
    );
    assert_eq!(
        ReviewTarget::resolve(false, false, Some(Some(2))),
        ReviewTarget::FlowBox(2)
    );
    assert_eq!(
        ReviewTarget::resolve(false, false, Some(None)),
        ReviewTarget::NoTarget
    );
    assert_eq!(
        ReviewTarget::resolve(false, false, None),
        ReviewTarget::FolderFile
    );
}

impl Canvas {
    pub fn file_review_marker(&self, i: usize) -> &'static str {
        if self.review.viewed.borrow().contains(&i) {
            "✓"
        } else if self.review.approved.borrow()[i].is_empty() {
            "○"
        } else {
            "◐"
        }
    }
    pub fn on_viewed_changed(&self, callback: impl Fn() + 'static) {
        self.changed.replace(Some(Box::new(callback)));
    }
    pub fn toggle_viewed(self: &Rc<Self>) {
        self.toggle_review(false);
    }

    pub(super) fn toggle_review(self: &Rc<Self>, advance_box: bool) {
        let graph = self.behavior();
        let target = ReviewTarget::resolve(
            self.has_evidence_selection(),
            self.has_evidence_focus(),
            graph.map(|graph| graph.active_review_box()),
        );
        match target {
            ReviewTarget::EvidenceSelection => {
                self.approve_evidence_selection();
            }
            ReviewTarget::EvidenceFile => {
                self.toggle_focused_evidence();
            }
            ReviewTarget::FlowBox(node) => {
                self.set_box_approved(node, !self.box_approved(node), advance_box)
            }
            ReviewTarget::NoTarget => {}
            ReviewTarget::FolderFile => {
                // Resolve the folder card after pending keyboard and camera navigation.
                self.after_zoom(|c| {
                    if let Some(file) = c.active.get() {
                        let value = !c.review.viewed.borrow().contains(&file);
                        c.apply_viewed(file, value);
                    }
                });
            }
        }
    }
    pub(super) fn set_viewed(self: &Rc<Self>, i: usize, value: bool) {
        self.after_zoom(move |c| c.apply_viewed(i, value));
    }
    pub(super) fn file_progress(&self, i: usize) -> (usize, usize) {
        (
            self.review.approved.borrow()[i].len(),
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
    pub(super) fn box_approved(&self, node: usize) -> bool {
        self.flow
            .borrow()
            .as_ref()
            .and_then(|f| f.box_reviews.get(self.graph_group.get()))
            .and_then(|boxes| boxes.get(node))
            .is_some_and(|b| self.review.approved_boxes.borrow().contains(&b.key))
    }
    pub(super) fn all_box_progress(&self) -> Option<(usize, usize)> {
        let flow = self.flow.borrow();
        let groups = &flow.as_ref()?.box_reviews;
        if groups.iter().filter(|g| !g.is_empty()).count() < 2 {
            return None;
        }
        let markers = self.review.approved_boxes.borrow();
        let done = groups
            .iter()
            .flatten()
            .filter(|b| markers.contains(&b.key))
            .count();
        Some((done, groups.iter().map(Vec::len).sum()))
    }
    pub(super) fn set_box_approved(self: &Rc<Self>, node: usize, value: bool, advance: bool) {
        let changed = self.box_approved(node) != value;
        let group = self.graph_group.get();
        let flow = self.flow.borrow();
        let Some(b) = flow
            .as_ref()
            .and_then(|f| f.box_reviews.get(group))
            .and_then(|boxes| boxes.get(node))
        else {
            return;
        };
        let saved = self.review.set_box(b, &self.files, &self.patches, value);
        drop(flow);
        match saved {
            Ok(()) => {
                self.sync_evidence_approvals();
                self.refresh_review_controls();
                if changed && value {
                    let complete = self
                        .behavior()
                        .is_some_and(|g| g.next_unapproved_box(self).is_none());
                    let message = if complete && self.next_unapproved_evidence().is_some() {
                        "✦ All boxes checked off. File changes are next."
                    } else if complete && self.next_unreviewed_flow().is_some() {
                        "✦ Flow done. Next flow is ready."
                    } else if complete {
                        "✦ All boxes checked off!"
                    } else {
                        "✓ Box checked off"
                    };
                    self.feedback
                        .show(message, complete, self.animations_enabled());
                    if advance && self.graph_group.get() == group {
                        if let Some(graph) = self.behavior() {
                            graph.advance_after_box_approval(self, node);
                        }
                    }
                } else if changed {
                    self.feedback.clear();
                }
            }
            Err(e) => self.review_error(&e),
        }
    }
    pub(super) fn review_error(&self, error: &rusqlite::Error) {
        if let Some(graph) = self.behavior() {
            graph.sync_progress(self);
            graph.inspector.sync_viewed();
            graph.show_progress_error(&error.to_string());
        } else {
            self.count
                .set_text(&format!("Could not save review progress: {error}"));
        }
    }
    pub(super) fn set_review_rows(&self, i: usize, rows: &[usize], value: bool) {
        let all = self.patches[i].review_rows();
        if rows.is_empty() {
            return;
        }
        let newly_approved = value
            && rows
                .iter()
                .any(|row| !self.review.manually_approved.borrow()[i].contains(row));
        match self.review.set_rows(i, &self.files[i], all, rows, value) {
            Ok(()) => {
                self.sync_evidence_approvals();
                self.refresh_review_controls();
                if newly_approved {
                    self.feedback
                        .show("✓ Changes checked off", false, self.animations_enabled());
                }
            }
            Err(e) => self.review_error(&e),
        }
    }

    pub(super) fn refresh_review_controls(&self) {
        self.changes.sync_reviewed_in_flow(self);
        if let Some(graph) = self.behavior() {
            graph.sync_progress(self);
            graph.inspector.sync_viewed();
        }
        self.update_location();
        if let Some(callback) = &*self.changed.borrow() {
            callback();
        }
    }
    pub(super) fn apply_viewed(self: &Rc<Self>, i: usize, value: bool) {
        let previously_viewed = self.review.viewed.borrow().contains(&i);
        if let Err(e) =
            self.review
                .set_file(i, &self.files[i], self.patches[i].review_rows(), value)
        {
            self.count
                .set_text(&format!("Could not save viewed marker: {e}"));
            eprintln!("Could not save viewed marker: {e}");
            self.update_location();
            return;
        }
        self.sync_evidence_approvals();
        self.changes.sync_reviewed_in_flow(self);
        let next = if value {
            self.navigation
                .borrow()
                .next_unviewed(i, &self.review.viewed.borrow())
        } else {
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
        if value && !previously_viewed && self.review.viewed.borrow().contains(&i) {
            self.feedback
                .show("✓ File checked off", false, self.animations_enabled());
        } else if !value && previously_viewed {
            self.feedback.clear();
        }
    }
}
