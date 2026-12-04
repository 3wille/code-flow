use gtk::prelude::*;
use std::borrow::Cow;

/// GTK strings cannot represent embedded NUL. Use one replacement character
/// per NUL so text selection, formatting, and search keep their character offsets.
pub fn display_text(text: &str) -> Cow<'_, str> {
    if text.as_bytes().contains(&0) {
        Cow::Owned(text.replace('\0', "�"))
    } else {
        Cow::Borrowed(text)
    }
}

pub fn vbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}
pub fn hbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, spacing)
}
pub fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::new(Some(&display_text(text)));
    label.set_xalign(0.);
    for class in classes {
        crate::theme::style(&label, class);
    }
    label
}
pub fn button(text: &str) -> gtk::Button {
    gtk::Button::with_label(&display_text(text))
}
pub fn entry(placeholder: &str) -> gtk::Entry {
    let entry = gtk::Entry::new();
    entry.set_placeholder_text(Some(placeholder));
    entry
}
pub fn scroll(widget: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroll.add(widget);
    scroll
}
/// Common native text surface for source code and diffs.
pub fn read_only_code() -> gtk::TextView {
    let text = gtk::TextView::new();
    text.set_editable(false);
    text.set_monospace(true);
    text
}

#[cfg(test)]
pub fn capture_window(widget: &impl IsA<gtk::Widget>, path: &std::path::Path) {
    use gdk::prelude::WindowExtManual;
    let window = widget.window().expect("mapped window");
    let pixels = window
        .pixbuf(0, 0, window.width(), window.height())
        .expect("window pixels");
    // The Windows compositor can return a blank backing store after a paned
    // child is mapped. Draw the allocated GTK tree when that happens.
    let pixels = if pixels.read_pixel_bytes().as_ref().iter().all(|&byte| byte == 0) {
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, window.width(), window.height())
            .expect("capture surface");
        let context = cairo::Context::new(&surface).expect("capture context");
        widget.draw(&context);
        gdk::pixbuf_get_from_surface(&surface, 0, 0, window.width(), window.height())
            .expect("rendered GTK tree")
    } else {
        pixels
    };
    pixels.savev(path, "png", &[]).expect("save window capture");
}

pub fn clear(container: &impl IsA<gtk::Container>) {
    for widget in container.children() {
        container.remove(&widget);
    }
}

pub struct Progress {
    pub browse: gtk::Button,
    pub widget: gtk::Box,
    title: gtk::Label,
    bar: gtk::ProgressBar,
    steps: Vec<gtk::Label>,
    spinner: gtk::Spinner,
    detail: gtk::Label,
    plan: gtk::Label,
    pub button: gtk::Button,
    stage: std::cell::Cell<usize>,
}

const STAGES: [&str; 3] = ["Checkout", "Read changes", "Draw map"];

impl Progress {
    pub fn new() -> Self {
        let widget = vbox(16);
        widget.set_margin(32);
        widget.set_hexpand(true);
        widget.set_valign(gtk::Align::Center);
        let title = label("Building diff map", &["review-title"]);
        widget.pack_start(&title, false, false, 0);
        let bar = gtk::ProgressBar::new();
        bar.set_show_text(true);
        bar.set_tooltip_text(Some(
            "Progress through the build steps, not an estimate of remaining time.",
        ));
        widget.pack_start(&bar, false, false, 0);
        let steps = STAGES
            .iter()
            .map(|stage| {
                let step = label(stage, &[]);
                widget.pack_start(&step, false, false, 0);
                step
            })
            .collect();
        let row = hbox(8);
        let spinner = gtk::Spinner::new();
        row.pack_start(&spinner, false, false, 0);
        let detail = label("", &[]);
        detail.set_selectable(true);
        detail.set_ellipsize(pango::EllipsizeMode::Middle);
        detail.set_max_width_chars(90);
        row.pack_start(&detail, true, true, 0);
        widget.pack_start(&row, false, false, 0);
        let plan = label("", &[]);
        plan.set_line_wrap(true);
        widget.pack_start(&plan, false, false, 0);
        let button = button("Cancel build");
        button.set_halign(gtk::Align::Start);
        let actions = hbox(8);
        let browse = gtk::Button::with_label("Browse pinned diff");
        browse.set_no_show_all(true);
        actions.pack_start(&button, false, false, 0);
        actions.pack_start(&browse, false, false, 0);
        widget.pack_start(&actions, false, false, 0);
        Self {
            browse,
            widget,
            title,
            bar,
            steps,
            spinner,
            detail,
            plan,
            button,
            stage: 0.into(),
        }
    }
    pub fn start(&self) {
        self.browse.hide();
        self.plan.hide();
        self.title.set_text("Building diff map");
        self.button.set_label("Cancel build");
        self.button.set_sensitive(true);
        self.spinner.start();
        self.update(0, "Preparing the review clone…", 0.);
    }
    pub fn plan(&self, titles: &[String], done: usize) {
        let mut text = format!("Flow plan · {done}/{} ready", titles.len());
        for (index, title) in titles.iter().enumerate() {
            let marker = if index < done {
                "✓"
            } else if index == done {
                "→"
            } else {
                "○"
            };
            text.push_str(&format!("\n{marker} {}", display_text(title)));
        }
        self.plan.set_text(&text);
        self.plan.show();
    }
    pub fn update(&self, stage: usize, detail: &str, fraction: f64) {
        self.stage.set(stage);
        for (i, step) in self.steps.iter().enumerate() {
            let marker = match i.cmp(&stage) {
                std::cmp::Ordering::Less => "✓",
                std::cmp::Ordering::Equal => "→",
                std::cmp::Ordering::Greater => "○",
            };
            step.set_text(&format!("{marker} {}. {}", i + 1, STAGES[i]));
        }
        self.bar
            .set_fraction((stage as f64 + fraction.clamp(0., 1.)) / 3.);
        self.bar.set_text(Some(&format!(
            "Step {} of 3 · {}",
            stage + 1,
            STAGES[stage]
        )));
        let detail = display_text(detail);
        self.detail.set_text(&detail);
        self.detail.set_tooltip_text(Some(&detail));
    }
    pub fn cancelling(&self) {
        self.button.set_sensitive(false);
        self.detail
            .set_text("Cancelling… Waiting for the current process to stop.");
    }
    pub fn failed(&self, message: &str) {
        let i = self.stage.get();
        self.spinner.stop();
        self.title
            .set_text(&format!("Build stopped · {}", STAGES[i]));
        self.steps[i].set_text(&format!("× {}. {}", i + 1, STAGES[i]));
        let message = display_text(message);
        self.detail.set_text(&message);
        self.detail.set_tooltip_text(Some(&message));
        self.button.set_label("Back to overview");
        self.button.set_sensitive(true);
    }
    pub fn finish(&self) {
        self.spinner.stop();
        self.bar.set_fraction(1.);
        self.bar.set_text(Some("Diff map ready"));
    }
}

pub fn help(parent: &gtk::Window) -> gtk::Window {
    const SECTIONS: &[(&str, &[(&str, &str)])] = &[
        (
            "Move around the diff map",
            &[
                (
                    "Click a card",
                    "Select it. Scrolling never changes the selection",
                ),
                (
                    "↑ ↓ ← →",
                    "Select the nearest file card in that direction and center it",
                ),
                ("Shift + ↑ ↓ ← →", "Scroll the map in that direction"),
                ("Space or V", "Toggle Viewed on the selected file card"),
                ("Ctrl/Cmd + F", "Search inside the diffs"),
                ("Ctrl/Cmd + click a symbol", "Open its JavaScript or TypeScript definition"),
            ],
        ),
        (
            "Review a Flowgen diagram",
            &[
                ("Ctrl + ← / →", "Open the previous or next flow"),
                ("→", "Follow calls, then file cards, then the next flow"),
                ("←", "Go back along the same review path"),
                (
                    "↓ / ↑ or J / K",
                    "Move through steps, then continue to the next or previous review item",
                ),
                (
                    "Space or V",
                    "Approve or undo box approval, or approve selected file changes",
                ),
            ],
        ),
        (
            "Zoom and pan",
            &[
                ("Ctrl/Cmd + scroll", "Zoom in and out"),
                ("Two-finger scroll, middle-drag", "Pan the map"),
                ("Double-click a box or file title", "Zoom in and center it"),
                (
                    "Ctrl + double-click in a file card’s diff",
                    "Zoom in and center that file",
                ),
                (
                    "Fit all",
                    "Zoom out to see every card and what is still unviewed",
                ),
            ],
        ),
        (
            "Reduce noise",
            &[
                (
                    "Hide files",
                    "Hide specs and tests, translations, or index.ts files from the map",
                ),
                (
                    "Reference mode",
                    "Show the dependency-analysis status for the selected file in a tooltip",
                ),
            ],
        ),
        (
            "Anywhere",
            &[
                (
                    "Ctrl/Cmd + B",
                    "Hide or show the sidebar (chat, files, notes) for more room",
                ),
                ("?", "Show this help again"),
            ],
        ),
    ];
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title("Code Flow — Shortcuts");
    window.set_default_size(620, -1);
    window.set_transient_for(Some(parent));
    window.set_destroy_with_parent(true);
    let body = vbox(6);
    body.set_margin(24);
    body.pack_start(&label("KEYS AND FEATURES", &["eyebrow"]), false, false, 0);
    for (title, rows) in SECTIONS {
        body.pack_start(
            &label(&title.to_uppercase(), &["section-title"]),
            false,
            false,
            0,
        );
        let grid = gtk::Grid::new();
        grid.set_column_spacing(16);
        grid.set_row_spacing(6);
        for (i, (keys, info)) in rows.iter().enumerate() {
            let keycap = label(keys, &["keycap"]);
            keycap.set_valign(gtk::Align::Center);
            keycap.set_halign(gtk::Align::Start);
            let text = label(info, &[]);
            text.set_line_wrap(true);
            grid.attach(&keycap, 0, i as i32, 1, 1);
            grid.attach(&text, 1, i as i32, 1, 1);
        }
        body.pack_start(&grid, false, false, 0);
    }
    let close = button("Got it");
    crate::theme::style(&close, "primary");
    close.set_halign(gtk::Align::End);
    close.set_margin_top(12);
    close.connect_clicked(glib::clone!(@weak window => move |_| window.close()));
    body.pack_start(&close, false, false, 0);
    window.add(&body);
    window.show_all();
    window
}
