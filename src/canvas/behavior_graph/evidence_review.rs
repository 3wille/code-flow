//! Evidence selection, keyboard targeting, and approval state synchronization.
use super::*;

pub(in crate::canvas) struct EvidenceApproval {
    pub(super) file: usize,
    pub(super) rows: Rc<[usize]>,
    pub(super) button: Option<glib::WeakRef<gtk::CheckButton>>,
    pub(super) card: glib::WeakRef<gtk::Box>,
}

pub(in crate::canvas) struct EvidenceShortcut {
    pub(super) action: glib::WeakRef<gtk::Button>,
    pub(super) selection: Rc<RefCell<BlockSelection>>,
    pub(super) controls: Rc<RefCell<Vec<glib::WeakRef<gtk::ToggleButton>>>>,
    pub(super) updating: Rc<Cell<bool>>,
}

#[derive(Default)]
pub(super) struct BlockSelection {
    anchor: Option<usize>,
    pub(super) selected: HashSet<usize>,
}

impl BlockSelection {
    pub(super) fn select(&mut self, index: usize, extend: bool, toggle: bool) {
        if extend {
            let anchor = self.anchor.unwrap_or(index);
            if !toggle {
                self.selected.clear();
            }
            self.selected.extend(anchor.min(index)..=anchor.max(index));
            self.anchor = Some(anchor);
        } else {
            if !toggle {
                let was_selected = self.selected.len() == 1 && self.selected.contains(&index);
                self.selected.clear();
                if !was_selected {
                    self.selected.insert(index);
                }
            } else if !self.selected.remove(&index) {
                self.selected.insert(index);
            }
            self.anchor = Some(index);
        }
    }
}

#[test]
fn selects_a_range_and_toggles_individual_blocks() {
    let mut group = BlockSelection::default();
    group.select(2, false, false);
    group.select(5, true, false);
    assert_eq!(group.selected, HashSet::from([2, 3, 4, 5]));
    group.select(3, false, true);
    group.select(7, false, true);
    assert_eq!(group.selected, HashSet::from([2, 4, 5, 7]));
}

impl Canvas {
    pub(in crate::canvas) fn focused_evidence_approved(&self) -> bool {
        let Some((group, file)) = self.evidence_focus.get() else {
            return false;
        };
        group == self.graph_group.get()
            && self.evidence_approvals.borrow().iter().any(|card| {
                card.file == file
                    && !card.rows.is_empty()
                    && card
                        .rows
                        .iter()
                        .all(|row| self.review.approved.borrow()[file].contains(row))
            })
    }

    pub(in crate::canvas) fn next_unapproved_evidence(&self) -> Option<usize> {
        let cards = self.evidence_approvals.borrow();
        let after = self
            .evidence_focus
            .get()
            .filter(|(group, _)| *group == self.graph_group.get())
            .and_then(|(_, file)| cards.iter().position(|card| card.file == file))
            .map_or(0, |index| index + 1);
        let approved = self.review.approved.borrow();
        let (before, after) = cards.split_at(after);
        after
            .iter()
            .chain(before)
            .find(|card| {
                card.rows
                    .iter()
                    .any(|row| !approved[card.file].contains(row))
            })
            .map(|card| card.file)
    }

    pub(crate) fn has_evidence_focus(&self) -> bool {
        self.evidence_focus
            .get()
            .is_some_and(|(group, _)| group == self.graph_group.get())
    }

    pub(in crate::canvas) fn focus_evidence_file(&self, file: usize) {
        self.evidence_excerpt.set(None);
        self.clear_evidence_selection();
        self.evidence_focus
            .set(Some((self.graph_group.get(), file)));
        if let Some(graph) = self.behavior() {
            graph.inspector.close();
            graph.focus_evidence(self);
        }
        self.changes.clear_step_highlight();
        self.sync_evidence_approvals();
    }

    pub(in crate::canvas) fn clear_evidence_focus(&self) {
        self.evidence_excerpt.set(None);
        if self.evidence_focus.take().is_some() {
            self.sync_evidence_approvals();
        }
    }

    pub(in crate::canvas) fn approve_focused_evidence(&self) -> bool {
        let Some((group, file)) = self.evidence_focus.get() else {
            return false;
        };
        if group != self.graph_group.get() {
            return true;
        }
        let rows = self.flow.borrow().as_ref().and_then(|flow| {
            flow.changes
                .groups
                .get(group)?
                .files
                .iter()
                .find(|entry| entry.file == file)
                .map(|entry| entry.evidence_review_rows(&self.patches[file]))
        });
        if let Some(rows) = rows {
            if rows
                .iter()
                .any(|row| !self.review.approved.borrow()[file].contains(row))
            {
                self.set_review_rows(file, &rows, true);
            }
        }
        true
    }

    pub(crate) fn has_evidence_selection(&self) -> bool {
        self.evidence_shortcut
            .borrow()
            .as_ref()
            .and_then(|shortcut| shortcut.action.upgrade())
            .is_some_and(|button| button.is_mapped() && button.is_sensitive())
    }

    pub(in crate::canvas) fn approve_evidence_selection(&self) -> bool {
        let button = self
            .evidence_shortcut
            .borrow()
            .as_ref()
            .and_then(|shortcut| shortcut.action.upgrade());
        if let Some(button) = button.filter(|button| button.is_mapped() && button.is_sensitive()) {
            button.clicked();
            return true;
        }
        false
    }

    pub(in crate::canvas) fn clear_evidence_selection(&self) {
        let shortcut = self.evidence_shortcut.borrow();
        let Some(shortcut) = shortcut.as_ref() else {
            return;
        };
        shortcut.selection.replace(BlockSelection::default());
        shortcut.updating.set(true);
        for control in shortcut
            .controls
            .borrow()
            .iter()
            .filter_map(glib::WeakRef::upgrade)
        {
            control.set_active(false);
        }
        shortcut.updating.set(false);
        if let Some(action) = shortcut.action.upgrade() {
            action.set_label("Approve selected (0)");
            action.set_sensitive(false);
        }
    }

    pub(in crate::canvas) fn sync_evidence_approvals(&self) {
        let approved = self.review.approved.borrow();
        self.evidence_approvals.borrow_mut().retain(|control| {
            let Some(card) = control.card.upgrade() else {
                return false;
            };
            let done = control
                .rows
                .iter()
                .filter(|row| approved[control.file].contains(row))
                .count();
            let total = control.rows.len();
            if let Some(button) = control.button.as_ref().and_then(glib::WeakRef::upgrade) {
                super::super::review_widgets::show_approval(&button, done == total);
                button.set_tooltip_text(Some(&format!(
                    "{done} of {total} changes in this block approved"
                )));
            }
            let context = card.style_context();
            for (class, active) in [
                ("behavior-approved", total > 0 && done == total),
                (
                    "behavior-evidence-focused",
                    self.evidence_focus.get() == Some((self.graph_group.get(), control.file)),
                ),
            ] {
                if active {
                    context.add_class(class);
                } else {
                    context.remove_class(class);
                }
            }
            true
        });
    }
}
