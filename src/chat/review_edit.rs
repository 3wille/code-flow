//! Explicit edit preview and push actions. Normal chat remains read-only.
use super::*;
use crate::backend::review_edit::Draft;

impl Chat {
    pub(super) fn prepare_review_edit(self: &Rc<Self>) {
        if self.busy.get() {
            return;
        }
        let request = self.input.text().trim().to_owned();
        if request.is_empty() {
            self.status
                .set_text("Type the change you want to make first.");
            return;
        }
        let context = match (self.context)() {
            Ok(context) if context["file"].is_string() => context,
            Ok(_) => {
                self.status.set_text("Select a step or file to edit.");
                return;
            }
            Err(error) => {
                self.status.set_text(&error);
                return;
            }
        };
        self.with_fresh_revision(context, move |chat, context| {
            chat.prepare_edit_for(context, request);
        });
    }

    fn prepare_edit_for(self: &Rc<Self>, context: Value, request: String) {
        let root = self.root.clone();
        let scope = pr_scope(context["pr"].as_u64().unwrap_or_default());
        self.add_edit_activity(&scope, &context, true, &request);
        let activity_context = context.clone();
        let cancel = self.cancel.clone();
        cancel.store(false, Ordering::Relaxed);
        self.set_busy(true);
        self.status.set_text("Preparing a proposed edit with Pi…");
        glib::MainContext::default().spawn_local(glib::clone!(@weak self as chat => async move {
            let result = gio::spawn_blocking(move || backend::review_edit::prepare(&root, &context, &request, &cancel)).await;
            chat.set_busy(false);
            match result {
                Ok(Ok(draft)) => {
                    chat.add_edit_activity(&scope, &activity_context, false, "I prepared a diff. You can revise it here or push it from the preview.");
                    chat.status.set_text("Review the proposed diff before pushing.");
                    chat.review_draft(draft);
                }
                Ok(Err(error)) => chat.status.set_text(&error),
                Err(_) => chat.status.set_text("The edit could not be prepared."),
            }
        }));
    }

    fn add_edit_activity(&self, scope: &str, context: &Value, user: bool, text: &str) {
        let snapshot = json!({"head":context["head"], "file":context["file"], "pr":context["pr"]});
        let anchor = str_field(&snapshot, "head")
            .chars()
            .take(10)
            .collect::<String>();
        Card::new(&self.messages, user, &anchor, text);
        let adjustment = self.scroll.vadjustment();
        glib::idle_add_local_once(glib::clone!(@weak adjustment => move || {
            adjustment.set_value((adjustment.upper() - adjustment.page_size()).max(0.));
        }));
        self.history.borrow_mut().push(json!({
            "role": if user { "user" } else { "assistant" }, "text": text,
            "context": snapshot, "runtime": null
        }));
        if let Err(error) = pi::record_edit_activity(scope, user, text, context) {
            eprintln!("Could not save editing chat activity: {error}");
        }
    }

    fn review_draft(self: &Rc<Self>, draft: Draft) {
        let parent = self
            .panel
            .toplevel()
            .and_then(|widget| widget.downcast::<gtk::Window>().ok());
        let dialog = edit_dialog(parent.as_ref(), &draft.target(), &draft.diff);
        let pending = RefCell::new(Some(draft));
        dialog.connect_response(glib::clone!(@weak self as chat => move |dialog, response| {
            let draft = pending.borrow_mut().take();
            dialog.close();
            if response == gtk::ResponseType::Accept {
                if let Some(draft) = draft {
                    chat.push_review_edit(draft);
                }
            } else if response == gtk::ResponseType::Apply {
                chat.status.set_text("Describe how to revise the proposal.");
                chat.input.set_text("");
                chat.input.grab_focus();
            } else {
                chat.status.set_text("Proposed edit discarded.");
            }
        }));
        dialog.show_all();
    }

    fn push_review_edit(self: &Rc<Self>, draft: Draft) {
        let revision = (self.context)()
            .ok()
            .and_then(|context| context_revision(&context));
        self.set_busy(true);
        self.stop.set_sensitive(false);
        self.status.set_text("Pushing the reviewed edit…");
        glib::MainContext::default().spawn_local(glib::clone!(@weak self as chat => async move {
            let result = gio::spawn_blocking(move || draft.push()).await;
            chat.set_busy(false);
            match result {
                Ok(Ok(commit)) => {
                    chat.status.set_text(&format!("Pushed {} to the PR.", &commit[..10]));
                    chat.input.set_text("");
                    if let Some((number, displayed)) = revision {
                        let latest = PrRevision { head: commit, base: displayed.base.clone() };
                        (chat.revision_checked)(number, displayed, latest);
                    }
                }
                Ok(Err(error)) => chat.status.set_text(&error),
                Err(_) => chat.status.set_text("Could not push the edit."),
            }
        }));
    }
}

fn edit_dialog(parent: Option<&gtk::Window>, target: &str, diff: &str) -> gtk::Dialog {
    let dialog = gtk::Dialog::with_buttons(
        Some("Review proposed edit"),
        parent,
        gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
        &[
            ("Cancel", gtk::ResponseType::Cancel),
            ("Revise in chat", gtk::ResponseType::Apply),
            ("Push to PR", gtk::ResponseType::Accept),
        ],
    );
    dialog.set_default_size(940, 620);
    dialog.set_default_response(gtk::ResponseType::Cancel);
    let content = dialog.content_area();
    content.pack_start(&label(target, &[]), false, false, 8);
    let text = crate::canvas::review_diff_text(diff);
    content.pack_start(&scroll(&text), true, true, 0);
    content.pack_start(
        &label("Tests have not been run for this edit.", &["muted"]),
        false,
        false,
        8,
    );
    dialog
}

#[test]
#[ignore = "requires a visible desktop and an artifact directory"]
fn edit_preview_shows_the_target_and_requires_an_explicit_push() {
    gtk::init().unwrap();
    let _appearance = crate::theme::Appearance::new(true);
    let output = PathBuf::from(std::env::var_os("CODE_FLOW_BENCH_OUTPUT").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    let dialog = edit_dialog(
        None,
        "example/repo · #42 · my-review",
        "@@ -1 +1 @@\n-old()\n+new()\n",
    );
    dialog.show_all();
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_millis(450) {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(3));
    }
    assert!(dialog
        .widget_for_response(gtk::ResponseType::Accept)
        .is_some());
    crate::widgets::capture_window(&dialog, &output.join("review-edit-preview.png"));
    dialog.close();
}
