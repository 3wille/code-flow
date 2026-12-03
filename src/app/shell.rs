//! Composes the review window's controls without owning review actions.
use super::*;

pub(super) struct Header {
    pub(super) mode: gtk::ComboBoxText,
    pub(super) selector: gtk::Stack,
    pub(super) branch: gtk::Entry,
    pub(super) pr: gtk::Entry,
    pub(super) base: gtk::Entry,
    pub(super) menu: gtk::Popover,
    pub(super) choices: gtk::ListBox,
    pub(super) home: gtk::Button,
    pub(super) refresh: gtk::Button,
    pub(super) toggle: gtk::Button,
    pub(super) shortcuts: gtk::Button,
    pub(super) status: gtk::Label,
    pub(super) stop_tracing: gtk::Button,
}

impl Header {
    pub(super) fn new(outer: &gtk::Box, appearance: &Rc<crate::theme::Appearance>) -> Self {
        let bar = hbox(8);
        outer.pack_start(&bar, false, false, 0);
        let branch = entry("Search branches…");
        branch
            .set_icon_from_icon_name(gtk::EntryIconPosition::Secondary, Some("pan-down-symbolic"));
        let menu = gtk::Popover::new(Some(&branch));
        menu.set_modal(false);
        menu.set_position(gtk::PositionType::Bottom);
        let choices = gtk::ListBox::new();
        let options_scroll = scroll(&choices);
        options_scroll.set_size_request(520, 300);
        menu.add(&options_scroll);
        let base = entry("Base branch");
        let pr = entry("PR number — press Enter");
        let mode = gtk::ComboBoxText::new();
        mode.append_text("Branch");
        mode.append_text("Pull request");
        mode.set_active(Some(0));
        let selector = gtk::Stack::new();
        selector.add_named(&branch, "branch");
        selector.add_named(&pr, "pr");
        bar.pack_start(&mode, false, false, 0);
        bar.pack_start(&selector, true, true, 0);
        let home = button("Home");
        home.set_tooltip_text(Some("Back to recent reviews"));
        let refresh = button("Refresh");
        refresh.set_tooltip_text(Some("Fetch branches from the remote"));
        let toggle = gtk::Button::new();
        show_sidebar_toggle(&toggle, false);
        let shortcuts = button("?");
        for item in [&home, &refresh, &toggle, &shortcuts] {
            bar.pack_start(item, false, false, 0);
        }
        let status = label("Loading branches…", &["muted"]);
        status.set_selectable(true);
        let status_row = hbox(8);
        status_row.pack_start(&status, true, true, 0);
        let stop_tracing = button("Stop remaining diagrams");
        stop_tracing.set_no_show_all(true);
        status_row.pack_start(&stop_tracing, false, false, 0);
        status_row.pack_end(&appearance.toggle(|| {}), false, false, 0);
        status.set_ellipsize(pango::EllipsizeMode::End);
        outer.pack_start(&status_row, false, false, 0);
        Self {
            mode,
            selector,
            branch,
            pr,
            base,
            menu,
            choices,
            home,
            refresh,
            toggle,
            shortcuts,
            status,
            stop_tracing,
        }
    }
}

/// Keep the same outline visible in either theme, independent of GTK's icon pack.
pub(super) fn show_sidebar_toggle(button: &gtk::Button, expanded: bool) {
    let label = if expanded {
        "Hide sidebar"
    } else {
        "Show sidebar"
    };
    let icon = gtk::DrawingArea::new();
    icon.set_has_window(false);
    icon.set_size_request(16, 16);
    icon.connect_draw(move |icon, cr| {
        let foreground = crate::theme::color(icon, "text");
        cr.set_source_rgba(
            foreground.red(),
            foreground.green(),
            foreground.blue(),
            foreground.alpha(),
        );
        cr.set_line_width(1.5);
        cr.rectangle(1.5, 2.5, 13., 11.);
        let _ = cr.stroke();
        if expanded {
            cr.rectangle(9.5, 3.25, 4.25, 9.5);
            let _ = cr.fill();
        } else {
            cr.move_to(9.5, 2.5);
            cr.line_to(9.5, 13.5);
            let _ = cr.stroke();
        }
        Propagation::Proceed
    });
    button.set_image(Some(&icon));
    icon.show();
    button.set_tooltip_text(Some(&format!("{label} (Ctrl/Cmd+B)")));
    if let Some(accessible) = button.accessible() {
        accessible.set_name(label);
    }
}

pub(super) struct Actions {
    pub(super) actions: gtk::Box,
    pub(super) flows: gtk::Button,
    pub(super) diagrams: gtk::Button,
    pub(super) diff: gtk::Button,
    pub(super) use_pi: gtk::CheckButton,
    pub(super) github: gtk::LinkButton,
    pub(super) pi_options: gtk::Box,
    pub(super) pi_model: gtk::ComboBoxText,
    pub(super) pi_thinking: gtk::ComboBoxText,
    pub(super) save_pi: gtk::Button,
    pub(super) saved_pi: backend::pi::Selection,
}

impl Actions {
    pub(super) fn new(outer: &gtk::Box, state_dir: &Path) -> Self {
        let actions = hbox(12);
        let flows = button("Review by flow");
        let diagrams = button("Generate diagrams");
        diagrams.set_tooltip_text(Some("Generate source-verified diagrams for all flows"));
        crate::theme::style(&flows, "primary");
        flows.set_can_default(true);
        let diff = button("Open diff map");
        diff.set_can_default(true);
        let use_pi = gtk::CheckButton::with_label("Use Pi");
        use_pi.set_active(true);
        use_pi.set_tooltip_text(Some(
            "Author flows with your configured Pi model. Clear for deterministic rules.",
        ));
        let github =
            gtk::LinkButton::with_label("https://github.com/plancraft/plancraft", "View on GitHub");
        actions.pack_start(&flows, false, false, 0);
        actions.pack_start(&diagrams, false, false, 0);
        actions.pack_start(&diff, false, false, 0);
        actions.pack_start(&use_pi, false, false, 0);
        let pi_options = hbox(6);
        let pi_model = gtk::ComboBoxText::new();
        let pi_thinking = gtk::ComboBoxText::new();
        let saved_pi = backend::pi::Selection::load(state_dir).unwrap_or_else(|error| {
            eprintln!("Could not read flow Pi defaults: {error}");
            Default::default()
        });
        let settings = backend::pi::settings().unwrap_or_default();
        let provider = backend::str_field(&settings, "defaultProvider");
        let model = backend::str_field(&settings, "defaultModel");
        let default_model = if model.is_empty() {
            "Pi default model".into()
        } else if provider.is_empty() {
            format!("{model} (Pi default)")
        } else {
            format!("{provider}/{model} (Pi default)")
        };
        pi_model.append(Some(""), &default_model);
        pi_model.set_active(Some(0));
        if let Some(model) = &saved_pi.model {
            pi_model.append(Some(model), model);
            pi_model.set_active_id(Some(model));
        }
        pi_model.set_tooltip_text(Some("Model for flow generation only"));
        let effort = settings["modelThinkingLevels"][format!("{provider}/{model}")]
            .as_str()
            .or(settings["defaultThinkingLevel"].as_str());
        let default_thinking = effort.map_or_else(
            || "Pi default thinking".into(),
            |effort| format!("{effort} (Pi default)"),
        );
        pi_thinking.append(Some(""), &default_thinking);
        for level in ["off", "minimal", "low", "medium", "high", "xhigh", "max"] {
            pi_thinking.append(Some(level), level);
        }
        pi_thinking.set_active(Some(0));
        if let Some(thinking) = &saved_pi.thinking {
            pi_thinking.set_active_id(Some(thinking));
        }
        pi_thinking.set_tooltip_text(Some("Thinking level for flow generation only"));
        pi_options.pack_start(&pi_model, false, false, 0);
        pi_options.pack_start(&pi_thinking, false, false, 0);
        let save_pi = button("Set as default");
        save_pi.set_tooltip_text(Some(
            "Save these choices for future flow reviews in this repository",
        ));
        pi_options.pack_start(&save_pi, false, false, 0);
        // The action row is shown selectively; GTK does not show its children
        // when only the containing box is made visible.
        pi_model.show();
        pi_thinking.show();
        save_pi.show();
        actions.pack_start(&pi_options, false, false, 0);
        actions.pack_start(&github, false, false, 0);
        actions.set_no_show_all(true);
        outer.pack_start(&actions, false, false, 0);
        Self {
            actions,
            flows,
            diagrams,
            diff,
            use_pi,
            github,
            pi_options,
            pi_model,
            pi_thinking,
            save_pi,
            saved_pi,
        }
    }
}

pub(super) struct Panes {
    pub(super) overview: gtk::Box,
    pub(super) views: gtk::Stack,
    pub(super) progress: Progress,
    pub(super) notebook: gtk::Notebook,
}

impl Panes {
    pub(super) fn new(outer: &gtk::Box) -> Self {
        let overview = hbox(24);
        let views = gtk::Stack::new();
        views.add_named(&scroll(&overview), "overview");
        let progress = Progress::new();
        views.add_named(&progress.widget, "loading");
        let notebook = gtk::Notebook::new();
        crate::theme::style(&notebook, "review-sidebar");
        let split = gtk::Paned::new(gtk::Orientation::Horizontal);
        split.pack1(&views, true, false);
        split.pack2(&notebook, false, false);
        split.set_position(950);
        outer.pack_start(&split, true, true, 0);
        Self {
            overview,
            views,
            progress,
            notebook,
        }
    }
}
