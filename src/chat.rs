//! GTK sidebar panels. GitHub and the review agent run on workers, and only the GTK thread
//! touches widgets or changes which review is active.
mod conversations;
mod markdown;
mod notes;
mod review_edit;

use crate::backend::{self, pi, pr_scope, str_field, PrRevision, Result};
use crate::widgets::{button, clear, display_text, entry, hbox, label, scroll, vbox};
use gtk::prelude::*;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

pub struct Sidebar {
    pub chat: gtk::Box,
    pub notes: gtk::Box,
    pub conversations: gtk::Box,
    assistant: Rc<Chat>,
    notebook: Rc<notes::Notes>,
    threads: Rc<conversations::Conversations>,
}

impl Sidebar {
    pub fn new(
        root: PathBuf,
        context: impl Fn() -> Result<Value> + 'static,
        busy: impl Fn(bool) + 'static,
        revision_checked: impl Fn(u64, PrRevision, PrRevision) + 'static,
    ) -> Self {
        let assistant = Chat::new(root.clone(), context, busy, revision_checked);
        let notebook = notes::Notes::new();
        let threads = conversations::Conversations::new(root);
        Self {
            chat: assistant.panel.clone(),
            notes: notebook.panel.clone(),
            conversations: threads.panel.clone(),
            assistant,
            notebook,
            threads,
        }
    }
    pub fn configure(&self, number: Option<u64>) -> Result<()> {
        if self.assistant.number.get() == number {
            return Ok(());
        }
        if self.assistant.busy.get() {
            return Err("Stop the chat before switching PRs.".into());
        }
        let history = number
            .map(|n| pi::history(&pr_scope(n)))
            .transpose()?
            .unwrap_or_default();
        self.notebook.configure(number)?;
        self.assistant.configure(number, history);
        self.threads.configure(number);
        Ok(())
    }
    pub fn load_conversations(&self) {
        self.threads.load();
    }

    pub fn revision_refreshed(&self) {
        if self.assistant.status.text() == STALE_REVIEW {
            self.assistant.status.set_text("");
        }
    }
    pub fn stop(&self) {
        self.assistant.cancel.store(true, Ordering::Relaxed);
        if let Some(worker) = self.assistant.worker.borrow_mut().take() {
            if worker.join().is_err() {
                eprintln!("Review chat worker stopped unexpectedly.");
            }
        }
        self.threads.stop();
        if let Err(e) = self.notebook.flush() {
            eprintln!("{e}");
        }
    }
}

struct Card {
    widget: gtk::Box,
    content: gtk::Box,
    runtime: Option<gtk::Label>,
}

impl Card {
    fn new(list: &gtk::Box, user: bool, anchor: &str, text: &str, context: &Value) -> Self {
        let widget = vbox(10);
        widget.set_margin(2);
        crate::theme::style(&widget, if user { "chat-user" } else { "chat-agent" });
        let role = if user { "You" } else { "Agent" };
        let heading = label(
            &if anchor.is_empty() {
                role.to_owned()
            } else {
                format!("{role} · {anchor}")
            },
            &["chat-role"],
        );
        heading.set_ellipsize(pango::EllipsizeMode::Middle);
        widget.pack_start(&heading, false, false, 0);
        let content = vbox(10);
        widget.pack_start(&content, false, false, 0);
        list.pack_start(&widget, false, false, 0);
        markdown::render(&content, text, context);
        widget.show_all();
        Self {
            widget,
            content,
            runtime: None,
        }
    }

    fn runtime(&mut self, info: &Value) {
        let meta = self.runtime.get_or_insert_with(|| {
            let meta = label("", &["muted"]);
            meta.set_selectable(true);
            meta.set_ellipsize(pango::EllipsizeMode::Middle);
            self.widget.pack_start(&meta, false, false, 0);
            meta.show();
            meta
        });
        let text = runtime_text(info);
        meta.set_text(&text);
        meta.set_tooltip_text(Some(&text));
    }
}

fn runtime_text(info: &Value) -> String {
    if info["engine"] == "acp" {
        return ["model", "effort"]
            .iter()
            .filter_map(|key| info[key].as_str().filter(|s| !s.is_empty()))
            .fold("Codex ACP".to_owned(), |label, value| {
                format!("{label} · {value}")
            });
    }
    let model = ["provider", "model"]
        .iter()
        .filter_map(|key| info[key].as_str().filter(|s| !s.is_empty()))
        .collect::<Vec<_>>()
        .join("/");
    let source = if info["source"] == "target" {
        "Target"
    } else {
        "Used"
    };
    format!(
        "{source}: {} · Effort (Pi setting): {}",
        if model.is_empty() { "unknown" } else { &model },
        info["effort"].as_str().unwrap_or("unknown")
    )
}

fn copy_text(text: &str) {
    gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).set_text(&display_text(text));
}

fn reveal_reply_start(
    scroll: &gtk::ScrolledWindow,
    messages: &gtk::Box,
    reply: &gtk::Box,
) -> Option<f64> {
    let (_, top) = reply.translate_coordinates(messages, 0, 0)?;
    let adjustment = scroll.vadjustment();
    adjustment.set_value((f64::from(top) - 6.).max(adjustment.lower()));
    Some(adjustment.value())
}

struct Chat {
    panel: gtk::Box,
    model: gtk::Label,
    context_label: gtk::Label,
    messages: gtk::Box,
    scroll: gtk::ScrolledWindow,
    input: gtk::Entry,
    send: gtk::Button,
    stop: gtk::Button,
    status: gtk::Label,
    root: PathBuf,
    number: Cell<Option<u64>>,
    busy: Cell<bool>,
    cancel: Arc<AtomicBool>,
    worker: RefCell<Option<std::thread::JoinHandle<()>>>,
    context: Box<dyn Fn() -> backend::Result<Value>>,
    busy_changed: Box<dyn Fn(bool)>,
    revision_checked: Box<dyn Fn(u64, PrRevision, PrRevision)>,
    history: RefCell<Vec<Value>>,
    reply: RefCell<Option<Card>>,
    draft_context: RefCell<Option<Value>>,
}

const MODEL_HINT: &str = "Model / effort: checked when sending";
const STALE_REVIEW: &str = "Refresh this PR before using chat.";

impl Chat {
    fn new(
        root: PathBuf,
        context: impl Fn() -> Result<Value> + 'static,
        busy: impl Fn(bool) + 'static,
        revision_checked: impl Fn(u64, PrRevision, PrRevision) + 'static,
    ) -> Rc<Self> {
        let panel = vbox(10);
        panel.set_margin(12);
        panel.set_size_request(390, -1);
        let heading = hbox(8);
        heading.pack_start(&label("Review chat · Codex ACP", &[]), true, true, 0);
        let copy = button("Copy chat");
        copy.set_tooltip_text(Some("Copy this chat as plain text"));
        heading.pack_end(&copy, false, false, 0);
        panel.pack_start(&heading, false, false, 0);
        let model = label(MODEL_HINT, &["muted"]);
        model.set_ellipsize(pango::EllipsizeMode::Middle);
        panel.pack_start(&model, false, false, 0);
        let context_label = label("Select a PR, then open its diff map.", &[]);
        context_label.set_line_wrap(true);
        context_label.set_line_wrap_mode(pango::WrapMode::WordChar);
        context_label.set_max_width_chars(42);
        context_label.set_lines(3);
        context_label.set_ellipsize(pango::EllipsizeMode::End);
        context_label.set_yalign(0.);
        fn size(l: &gtk::Label) {
            l.set_size_request(-1, l.create_pango_layout(Some("Ag\nAg\nAg")).pixel_size().1);
        }
        size(&context_label);
        context_label.connect_style_updated(size);
        panel.pack_start(&context_label, false, false, 0);
        let messages = vbox(14);
        messages.set_margin(8);
        let view = scroll(&messages);
        view.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        panel.pack_start(&view, true, true, 0);
        let input = entry("Ask a question or request a change…");
        panel.pack_start(&input, false, false, 0);
        let actions = hbox(8);
        let send = button("Send");
        crate::theme::style(&send, "primary");
        let stop = button("Stop");
        send.set_sensitive(false);
        stop.set_sensitive(false);
        actions.pack_start(&send, false, false, 0);
        actions.pack_start(&stop, false, false, 0);
        panel.pack_start(&actions, false, false, 0);
        let status = label("", &[]);
        status.set_line_wrap(true);
        status.set_line_wrap_mode(pango::WrapMode::WordChar);
        status.set_max_width_chars(42);
        panel.pack_start(&status, false, false, 0);
        let obj = Rc::new(Self {
            panel,
            model,
            context_label,
            messages,
            scroll: view,
            input,
            send,
            stop,
            status,
            root,
            number: Cell::new(None),
            busy: Cell::new(false),
            cancel: Arc::new(AtomicBool::new(false)),
            worker: Default::default(),
            context: Box::new(context),
            busy_changed: Box::new(busy),
            revision_checked: Box::new(revision_checked),
            history: Default::default(),
            reply: Default::default(),
            draft_context: Default::default(),
        });
        obj.send
            .connect_clicked(glib::clone!(@weak obj => move |_| obj.send()));
        obj.input
            .connect_activate(glib::clone!(@weak obj => move |_| {
                if obj.send.is_sensitive() {
                    obj.send.emit_clicked();
                }
            }));
        let weak = Rc::downgrade(&obj);
        obj.stop.connect_clicked(move |_| {
            if let Some(c) = weak.upgrade() {
                c.cancel.store(true, Ordering::Relaxed);
            }
        });
        let weak = Rc::downgrade(&obj);
        copy.connect_clicked(move |_| {
            if let Some(c) = weak.upgrade() {
                c.copy();
            }
        });
        let weak = Rc::downgrade(&obj);
        glib::timeout_add_local(Duration::from_millis(400), move || {
            let Some(c) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !c.busy.get() {
                c.preview();
            }
            glib::ControlFlow::Continue
        });
        obj
    }

    fn configure(&self, number: Option<u64>, history: Vec<Value>) {
        if self.number.replace(number) != number {
            self.draft_context.replace(None);
        }
        self.reply.replace(None);
        self.model.set_text(MODEL_HINT);
        self.model.set_tooltip_text(None);
        clear(&self.messages);
        for item in &history {
            let anchor = str_field(&item["context"], "head")
                .chars()
                .take(10)
                .collect::<String>();
            let user = item["role"] == "user";
            let mut card = Card::new(
                &self.messages,
                user,
                &anchor,
                str_field(item, "text"),
                &item["context"],
            );
            if !user {
                card.runtime(&item["runtime"]);
            }
        }
        self.history.replace(history);
        self.set_busy(false);
    }
    fn copy(&self) {
        let Some(number) = self.number.get() else {
            self.status.set_text("Select a PR to copy its chat.");
            return;
        };
        let mut lines = vec!["Code Flow chat".into(), pr_scope(number), String::new()];
        for row in self.history.borrow().iter() {
            let role = if row["role"] == "user" {
                "You"
            } else {
                "Agent"
            };
            let head = str_field(&row["context"], "head")
                .chars()
                .take(10)
                .collect::<String>();
            lines.push(if head.is_empty() {
                role.into()
            } else {
                format!("{role} · {head}")
            });
            lines.push(str_field(row, "text").into());
            lines.push(String::new());
        }
        copy_text(&(lines.join("\n").trim_end().to_owned() + "\n"));
        self.status.set_text("Chat copied to clipboard.");
    }
    fn preview(&self) {
        let context = (self.context)();
        let message = match context {
            Ok(value) => {
                let mut s = format!(
                    "PR #{} · {}\n{}",
                    value["pr"],
                    str_field(&value, "head")
                        .chars()
                        .take(10)
                        .collect::<String>(),
                    value["file"].as_str().unwrap_or("PR overview")
                );
                if let Some(rows) = value["selection_diff_rows"]
                    .as_array()
                    .filter(|r| r.len() == 2)
                {
                    s.push_str(&format!(
                        "\nAttached: diff rows {}–{} (until cleared)",
                        rows[0], rows[1]
                    ));
                }
                if let Some(title) = value["flow"]["title"].as_str() {
                    s.push_str(&format!("\nFlow: {title}"));
                }
                s
            }
            Err(e) => e,
        };
        if self.context_label.tooltip_text().as_deref() != Some(message.as_str()) {
            self.context_label.set_text(&message.replace('\n', " · "));
            self.context_label.set_tooltip_text(Some(&message));
        }
    }
    fn set_busy(&self, busy: bool) {
        self.busy.set(busy);
        self.input.set_sensitive(!busy);
        self.send
            .set_sensitive(self.number.get().is_some() && !busy);
        self.stop.set_sensitive(busy);
        (self.busy_changed)(busy);
    }
    fn send(self: &Rc<Self>) {
        let Some(number) = self.number.get().filter(|_| !self.busy.get()) else {
            return;
        };
        let question = self.input.text().trim().to_owned();
        if question.is_empty() {
            return;
        }
        let context = match (self.context)() {
            Ok(c) => c,
            Err(e) => {
                self.status.set_text(&e);
                return;
            }
        };
        self.with_fresh_revision(context, move |chat, context| {
            chat.send_question(number, question, context);
        });
    }

    fn with_fresh_revision(
        self: &Rc<Self>,
        context: Value,
        ready: impl FnOnce(&Rc<Self>, Value) + 'static,
    ) {
        let Some((number, displayed)) = context_revision(&context) else {
            self.status.set_text("Open the PR review first.");
            return;
        };
        self.set_busy(true);
        self.status.set_text("Checking for PR updates…");
        self.cancel.store(false, Ordering::Relaxed);
        let root = self.root.clone();
        let cancel = self.cancel.clone();
        glib::MainContext::default().spawn_local(glib::clone!(@weak self as chat => async move {
            let result = gio::spawn_blocking(move || PrRevision::fetch(&root, number, Some(&cancel))).await;
            chat.set_busy(false);
            if chat.cancel.load(Ordering::Relaxed) {
                chat.status.set_text("Stopped.");
                return;
            }
            match result {
                Ok(Ok(latest)) => {
                    let fresh = displayed == latest;
                    (chat.revision_checked)(number, displayed, latest);
                    if fresh {
                        ready(&chat, context);
                    } else {
                        chat.status.set_text(STALE_REVIEW);
                    }
                }
                Ok(Err(err)) => chat.status.set_text(&format!("Could not check the PR: {err}")),
                Err(_) => chat.status.set_text("Could not check the PR."),
            }
        }));
    }

    fn send_question(self: &Rc<Self>, number: u64, question: String, mut context: Value) {
        if let Some(draft) = self.draft_context.borrow().as_ref().filter(|draft| {
            ["pr", "head", "file"]
                .iter()
                .all(|key| draft[*key] == context[*key])
        }) {
            context["previous_proposed_diff"] = draft["diff"].clone();
        }
        self.preview();
        self.set_busy(true);
        self.model.set_text(MODEL_HINT);
        self.model.set_tooltip_text(None);
        self.status.set_text("Connecting to Codex ACP…");
        self.reply.replace(None);
        self.cancel.store(false, Ordering::Relaxed);
        let (tx, rx) = std::sync::mpsc::channel();
        let root = self.root.clone();
        let cancel = self.cancel.clone();
        let request = context.clone();
        let q = question.clone();
        let worker = std::thread::spawn(move || {
            pi::ask_acp(&pr_scope(number), &root, &request, &q, &cancel, |e| {
                let _ = tx.send(e);
            })
        });
        self.worker.replace(Some(worker));
        let weak = Rc::downgrade(self);
        let mut answer = String::new();
        let mut proposed_edit = None;
        let last_reveal = Rc::new(Cell::new(None::<f64>));
        let mut revealed = false;
        glib::timeout_add_local(Duration::from_millis(60), move || {
            let Some(obj) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let mut redraw = false;
            let mut finished = false;
            for event in rx.try_iter() {
                match event {
                    pi::Event::User => {
                        // The worker has recorded the question. Until then it is a retryable draft.
                        obj.input.set_text("");
                        let head = str_field(&context, "head")
                            .chars()
                            .take(10)
                            .collect::<String>();
                        let path = context["file"].as_str().unwrap_or("overview");
                        Card::new(
                            &obj.messages,
                            true,
                            &format!("{head} · {path}"),
                            &question,
                            &context,
                        );
                        obj.history
                            .borrow_mut()
                            .push(json!({"role":"user","text":question,"context":context}));
                        obj.reply
                            .replace(Some(Card::new(&obj.messages, false, "", "", &context)));
                        obj.history
                            .borrow_mut()
                            .push(json!({"role":"assistant","text":"","context":context}));
                    }
                    pi::Event::Runtime(v) => {
                        let msg = runtime_text(&v);
                        obj.model.set_text(&msg);
                        obj.model.set_tooltip_text(Some(&msg));
                        if let Some(card) = obj.reply.borrow_mut().as_mut() {
                            card.runtime(&v);
                        }
                        if let Some(row) = obj.history.borrow_mut().last_mut() {
                            row["runtime"] = v;
                        }
                    }
                    pi::Event::Delta(s) => {
                        answer.push_str(&s);
                        redraw = true;
                    }
                    pi::Event::Status(s) => obj.status.set_text(&s),
                    pi::Event::DraftRequested(request) => proposed_edit = Some(request),
                    pi::Event::Finished(result) => {
                        match result {
                            Ok(()) => {
                                obj.status.set_text("Ready");
                                redraw = true;
                                if answer.is_empty() {
                                    answer.push_str("(No text response.)");
                                }
                            }
                            Err(e) => {
                                eprintln!("Review chat: {e}");
                                obj.status.set_text(&e);
                                if obj.reply.borrow().is_some() {
                                    if !answer.is_empty() {
                                        answer.push_str("\n\n");
                                    }
                                    answer.push_str(&format!("[Incomplete] {e}"));
                                    redraw = true;
                                }
                            }
                        }
                        finished = true;
                    }
                }
            }
            if redraw {
                if let Some(card) = obj.reply.borrow().as_ref() {
                    markdown::render(&card.content, &answer, &context);
                    if !answer.trim().is_empty() && (!revealed || finished) {
                        let last_reveal = last_reveal.clone();
                        let reply = &card.widget;
                        let scroll = &obj.scroll;
                        let messages = &obj.messages;
                        glib::idle_add_local_once(
                            glib::clone!(@weak reply, @weak scroll, @weak messages => move || {
                                let current = scroll.vadjustment().value();
                                // Leave the viewport alone if the reviewer scrolled while reading.
                                if last_reveal.get().is_none_or(|previous| (current - previous).abs() < 1.) {
                                    last_reveal.set(reveal_reply_start(&scroll, &messages, &reply));
                                }
                            }),
                        );
                        revealed = true;
                    }
                }
                if let Some(row) = obj.history.borrow_mut().last_mut() {
                    row["text"] = json!(answer);
                }
            }
            if finished {
                if let Some(request) = proposed_edit.take() {
                    obj.prepare_edit_for(context.clone(), request);
                } else {
                    obj.set_busy(false);
                }
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }
}

fn context_revision(context: &Value) -> Option<(u64, PrRevision)> {
    let number = context["pr"].as_u64()?;
    let head = context["head"]
        .as_str()
        .filter(|value| !value.is_empty())?
        .to_owned();
    let base = context["base"]
        .as_str()
        .filter(|value| !value.is_empty())?
        .to_owned();
    Some((number, PrRevision { head, base }))
}

#[test]
#[ignore = "requires a visible desktop and an artifact directory"]
fn reveal_starts_at_the_agent_reply_after_a_long_question() {
    gtk::init().unwrap();
    let _appearance = crate::theme::Appearance::new(true);
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_default_size(420, 400);
    let messages = vbox(14);
    let scroll = scroll(&messages);
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    window.add(&scroll);
    let context = json!({});
    Card::new(
        &messages,
        true,
        "",
        &"A long question.\n\n".repeat(36),
        &context,
    );
    let reply = Card::new(
        &messages,
        false,
        "",
        &format!(
            "**Start of the new reply.**\n\n{}",
            "Supporting details.\n\n".repeat(36)
        ),
        &context,
    );
    window.show_all();
    let wait_frame = || {
        let frame = std::time::Instant::now();
        while frame.elapsed() < Duration::from_millis(300) {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(3));
        }
    };
    wait_frame();
    let adjustment = scroll.vadjustment();
    adjustment.set_value(adjustment.lower());
    let start = reveal_reply_start(&scroll, &messages, &reply.widget).unwrap();
    let (_, reply_top) = reply.widget.translate_coordinates(&messages, 0, 0).unwrap();
    assert!((f64::from(reply_top) - start - 6.).abs() < 1.);
    assert!(start + adjustment.page_size() < adjustment.upper());
    wait_frame();
    let output = PathBuf::from(std::env::var_os("CODE_FLOW_BENCH_OUTPUT").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    crate::widgets::capture_window(&window, &output.join("review-chat-reply-start.png"));
    window.close();
}
