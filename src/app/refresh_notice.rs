//! Check the PR's branch revisions without changing the open review.
use super::*;
use backend::PrRevision;

const CHECK_INTERVAL: Duration = Duration::from_secs(45);

#[derive(Default)]
struct PendingRefresh(Option<PrRevision>);

impl PendingRefresh {
    fn observe(&mut self, displayed: &PrRevision, latest: PrRevision) -> bool {
        if displayed == &latest {
            self.0 = None;
            return false;
        }
        if self.0.as_ref() == Some(&latest) {
            return false;
        }
        self.0 = Some(latest);
        true
    }
}

pub(super) struct RefreshNotice {
    pub(super) popover: gtk::Popover,
    message: gtk::Label,
    pub now: gtk::Button,
    pending: RefCell<PendingRefresh>,
    checking: Cell<bool>,
    checked: Cell<u64>,
}

impl RefreshNotice {
    pub fn new(refresh: &gtk::Button) -> Self {
        let popover = gtk::Popover::new(Some(refresh));
        popover.set_modal(false);
        popover.set_position(gtk::PositionType::Bottom);
        let body = vbox(10);
        body.set_margin(14);
        body.pack_start(
            &label("PR update available", &["flow-changes-title"]),
            false,
            false,
            0,
        );
        let message = label("", &[]);
        body.pack_start(&message, false, false, 0);
        let actions = hbox(8);
        let later = button("Refresh later");
        let now = button("Refresh now");
        crate::theme::style(&now, "primary");
        actions.pack_end(&now, false, false, 0);
        actions.pack_end(&later, false, false, 0);
        body.pack_start(&actions, false, false, 0);
        popover.add(&body);
        body.show_all();
        later.connect_clicked(clone!(@weak popover => move |_| popover.popdown()));
        Self {
            popover,
            message,
            now,
            pending: RefCell::default(),
            checking: Cell::new(false),
            checked: Cell::new(0),
        }
    }

    pub fn hide(&self) {
        self.popover.popdown();
    }

    pub fn show_pending(&self) -> bool {
        let available = self.pending.borrow().0.is_some();
        if available {
            self.popover.popup();
        }
        available
    }
}

impl App {
    pub(super) fn current_pr_revision(&self) -> Option<(u64, PrRevision)> {
        let selection = self.selection.borrow();
        let metadata = selection.as_ref()?.1.as_ref()?;
        let number = metadata["number"].as_u64()?;
        let revision = if self.map_visible() {
            PrRevision {
                head: self.head.borrow().clone(),
                base: self.review_base.borrow().clone(),
            }
        } else if let Some(review) = self.pinned.borrow().as_ref() {
            PrRevision {
                head: review.head.clone(),
                base: review.base.clone(),
            }
        } else if self.views.visible_child_name().as_deref() == Some("overview") {
            PrRevision::from_metadata(metadata)?
        } else {
            return None;
        };
        Some((number, revision))
    }

    pub(super) fn watch_pr_revision(self: &Rc<Self>) {
        self.window.connect_focus_in_event(
            clone!(@weak self as app => @default-return Propagation::Proceed, move |_, _| {
                app.check_pr_revision();
                Propagation::Proceed
            }),
        );
        glib::timeout_add_local(
            CHECK_INTERVAL,
            clone!(@weak self as app => @default-return ControlFlow::Break, move || {
                if app.closed.get() {
                    return ControlFlow::Break;
                }
                app.check_pr_revision();
                ControlFlow::Continue
            }),
        );
    }

    pub(super) fn check_pr_revision(self: &Rc<Self>) {
        let Some((number, displayed)) = self.current_pr_revision() else {
            return;
        };
        if self.refreshing.get()
            || self.chatting.get()
            || self.refresh_notice.checking.replace(true)
        {
            return;
        }
        let checked = self.refresh_notice.checked.get();
        let root = self.root.clone();
        glib::MainContext::default().spawn_local(clone!(@weak self as app => async move {
            let result = gio::spawn_blocking(move || PrRevision::fetch(&root, number, None)).await;
            app.refresh_notice.checking.set(false);
            if !app.chatting.get() && app.refresh_notice.checked.get() == checked {
                if let Ok(Ok(latest)) = result {
                    app.observe_pr_revision(number, displayed, latest);
                }
            }
        }));
    }

    pub(super) fn observe_pr_revision(
        &self,
        number: u64,
        displayed: PrRevision,
        latest: PrRevision,
    ) {
        if self.closed.get()
            || self.refreshing.get()
            || self.current_pr_revision().as_ref() != Some(&(number, displayed.clone()))
        {
            return;
        }
        let notice = &self.refresh_notice;
        notice.checked.set(notice.checked.get().wrapping_add(1));
        let changed = match (displayed.head != latest.head, displayed.base != latest.base) {
            (true, true) => "Both branches have changed.",
            (true, false) => "The PR branch has changed.",
            (false, true) => "The branch this PR is compared with has changed.",
            (false, false) => "",
        };
        if notice.pending.borrow_mut().observe(&displayed, latest) {
            notice.message.set_text(changed);
            notice.popover.popup();
        } else if changed.is_empty() {
            notice.hide();
        }
        self.update_refresh_label();
    }

    pub(super) fn clear_refresh_notice(&self) {
        let notice = &self.refresh_notice;
        notice.pending.replace(PendingRefresh::default());
        notice.checked.set(notice.checked.get().wrapping_add(1));
        notice.hide();
        self.update_refresh_label();
    }

    pub(super) fn update_refresh_label(&self) {
        self.refresh_button.set_label(if self.refreshing.get() {
            "Refreshing…"
        } else if self.refresh_notice.pending.borrow().0.is_some() {
            "Refresh available"
        } else {
            "Refresh"
        });
    }

    pub(super) fn refresh_pr_overview(self: &Rc<Self>, number: u64) {
        let root = self.root.clone();
        glib::MainContext::default().spawn_local(clone!(@weak self as app => async move {
            let result = gio::spawn_blocking(move || backend::overview(&root, "", Some(&number.to_string()))).await;
            app.refreshing.set(false);
            app.update_refresh_label();
            app.sync_busy();
            if app.closed.get() || app.map_visible() || app.current_pr_revision().map(|(id, _)| id) != Some(number) {
                return;
            }
            match result {
                Ok(Ok(metadata)) => {
                    if metadata.as_ref().and_then(PrRevision::from_metadata).is_some_and(|latest| {
                        !app.head.borrow().is_empty()
                            && (latest.head != *app.head.borrow() || latest.base != *app.review_base.borrow())
                    }) {
                        app.discard_map();
                    }
                    if let Some((_, current)) = app.selection.borrow_mut().as_mut() {
                        *current = metadata;
                    }
                    app.clear_refresh_notice();
                    app.side().revision_refreshed();
                    app.show_overview();
                }
                Ok(Err(err)) => app.error(format!("Could not refresh the PR: {err}")),
                Err(_) => app.error("PR refresh stopped unexpectedly.".into()),
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn announces_head_and_base_changes_once_per_revision() {
        let revision = |head: &str, base: &str| PrRevision {
            head: head.into(),
            base: base.into(),
        };
        let displayed = revision("a", "b");
        let mut pending = PendingRefresh::default();
        assert!(!pending.observe(&displayed, displayed.clone()));
        assert!(pending.observe(&displayed, revision("a", "c")));
        assert!(!pending.observe(&displayed, revision("a", "c")));
        assert!(pending.observe(&displayed, revision("d", "c")));
        assert!(!pending.observe(&displayed, displayed.clone()));
        assert!(pending.0.is_none());
    }
}
