//! Recent reviews and PR overview screens.
use super::*;

impl App {
    pub(super) fn recent_panel(self: &Rc<Self>) {
        clear(&self.overview);
        let panel = vbox(8);
        panel.set_margin(24);
        panel.set_halign(gtk::Align::Center);
        panel.set_valign(gtk::Align::Start);
        self.overview.pack_start(&panel, true, true, 0);
        let items = read_recent(&self.state_dir).unwrap_or_else(|e| {
            self.error(format!("Could not read recent selections: {e}"));
            Vec::new()
        });
        if !items.is_empty() {
            panel.pack_start(&label("Recent reviews", &[]), false, false, 0);
            for item in items {
                let is_pr = item.mode == "pr";
                let button = button(&format!(
                    "{} · {}",
                    if is_pr { "Pr" } else { "Branch" },
                    item.title
                ));
                let app = self;
                button.connect_clicked(clone!(@weak app => move |_| {
                    app.mode.set_active(Some(if is_pr {1} else {0}));
                    (if is_pr {&app.pr} else {&app.branch}).set_text(&item.value);
                    app.load();
                }));
                panel.pack_start(&button, false, false, 0);
            }
        }
        panel.show_all();
    }

    pub(super) fn remember(&self, entry: Recent) {
        if let Err(e) = remember_recent(&self.state_dir, entry) {
            self.error(format!("Could not save recent reviews: {e}"));
        }
    }

    pub(super) fn show_overview(self: &Rc<Self>) {
        let selection = self.selection.borrow();
        let Some((branch, metadata)) = selection.as_ref() else {
            return;
        };
        let number = metadata.as_ref().and_then(|p| p["number"].as_u64());
        if let Err(e) = self.side().configure(number) {
            self.error(e);
            return;
        }
        if self.notebook.current_page() == Some(2) {
            self.side().load_conversations();
        }
        self.views.set_visible_child_name("overview");
        self.refresh_button.set_tooltip_text(Some(if number.is_some() {
            "Reload this pull request"
        } else {
            "Fetch branches from the remote"
        }));
        self.diff.set_label("Open diff map");
        self.home.show();
        clear(&self.overview);
        self.refresh_files();
        let panel = vbox(14);
        panel.set_margin(16);
        panel.set_size_request(700, -1);
        panel.set_valign(gtk::Align::Start);
        crate::theme::style(&panel, "overview-card");
        self.overview.pack_start(&panel, true, true, 0);
        let add = |text: &str, classes: &[&str]| {
            let widget = label(text, classes);
            widget.set_selectable(true);
            widget.set_line_wrap(true);
            widget.set_max_width_chars(85);
            if classes.contains(&"badge") {
                widget.set_halign(gtk::Align::Start);
            }
            panel.pack_start(&widget, false, false, 0);
        };
        if let Some(pr) = metadata {
            let field = |name: &str| pr[name].as_str().unwrap_or_default();
            let num = number.unwrap_or_default();
            self.remember(Recent {
                mode: "pr".into(),
                value: num.to_string(),
                title: field("title").into(),
            });
            add(&format!("PULL REQUEST  #{num}"), &["eyebrow"]);
            add(field("title"), &["review-title"]);
            let state = match field("state") {
                "OPEN" if pr["isDraft"] == true => "Draft",
                "OPEN" => "Open",
                "CLOSED" => "Closed",
                "MERGED" => "Merged",
                s => s,
            };
            let decision = match field("reviewDecision") {
                "APPROVED" => "Approved",
                "CHANGES_REQUESTED" => "Changes requested",
                "REVIEW_REQUIRED" => "Review required",
                _ => "No review decision",
            };
            add(
                &format!("{state} · {decision}"),
                &[
                    "badge",
                    if decision == "Changes requested" {
                        "attention"
                    } else {
                        "neutral"
                    },
                ],
            );
            add(
                &format!("{}  →  {}", field("headRefName"), field("baseRefName")),
                &["muted"],
            );
            let checks = backend::checks_summary(&pr["statusCheckRollup"]);
            add(
                &checks,
                &[
                    "badge",
                    if checks == "Checks: no failures" {
                        "good"
                    } else {
                        "neutral"
                    },
                ],
            );
            if let Some(count) = pr["changedFiles"].as_u64() {
                let stats = hbox(24);
                crate::theme::style(&stats, "stats");
                for (text, class) in [
                    (format!("{count} changed files"), "stat-files"),
                    (
                        format!("+{} added", grouped(pr["additions"].as_u64().unwrap_or(0))),
                        "stat-added",
                    ),
                    (
                        format!(
                            "−{} removed",
                            grouped(pr["deletions"].as_u64().unwrap_or(0))
                        ),
                        "stat-removed",
                    ),
                ] {
                    let widget = label(&text, &[class]);
                    widget.set_selectable(true);
                    stats.pack_start(&widget, false, false, 0);
                }
                panel.pack_start(&stats, false, false, 0);
            }
            add("PURPOSE", &["section-title"]);
            add(&backend::purpose_excerpt(field("body")), &["purpose"]);
            add(
                "From the PR description · Full details and discussion on GitHub",
                &["muted"],
            );
            self.github.set_uri(field("url"));
        } else {
            self.remember(Recent {
                mode: "branch".into(),
                value: branch.clone(),
                title: branch.clone(),
            });
            add(branch, &[]);
            add("No pull request found for this branch.", &[]);
            add("Compare with", &[]);
            if let Some(parent) = self
                .base
                .parent()
                .and_then(|w| w.downcast::<gtk::Container>().ok())
            {
                parent.remove(&self.base);
            }
            panel.pack_start(&self.base, false, false, 0);
        }
        self.status
            .set_text("Overview · Details and discussion on GitHub.");
        self.actions.show();
        self.diff.show();
        self.flows.set_visible(metadata.is_some());
        self.diagrams.hide();
        self.use_pi.set_visible(metadata.is_some());
        self.pi_options.set_visible(metadata.is_some());
        self.github.set_visible(metadata.is_some());
        self.overview.show_all();
        let primary = if metadata.is_some() {
            self.diff.style_context().remove_class("primary");
            &self.flows
        } else {
            crate::theme::style(&self.diff, "primary");
            &self.diff
        };
        self.window.set_default(Some(primary));
        primary.grab_focus();
    }
}
