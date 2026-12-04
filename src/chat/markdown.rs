//! Render CommonMark and GitHub-style tables in the native sidebar.
use super::{copy_text, hbox, label, scroll, vbox};
use crate::widgets::{button, display_text};
use gtk::prelude::*;
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag};
use serde_json::Value;
use std::iter::Peekable;

pub(super) fn render(body: &gtk::Box, text: &str, context: &Value) {
    super::clear(body);
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let repo = crate::backend::repo_name();
    let mut document = Markdown {
        events: Parser::new_ext(text, options).peekable(),
        repo: &repo,
        head: context["head"].as_str().unwrap_or_default(),
    };
    document.blocks(body);
    body.show_all();
}

struct Markdown<'a> {
    events: Peekable<Parser<'a>>,
    repo: &'a str,
    head: &'a str,
}

impl<'a> Markdown<'a> {
    fn blocks(&mut self, body: &gtk::Box) {
        while let Some(event) = self.events.next() {
            match event {
                Event::End(_) => break,
                Event::Start(Tag::Paragraph) => paragraph(body, &self.inline(), &[]),
                Event::Start(Tag::Heading { .. }) => {
                    paragraph(
                        body,
                        &format!("<b>{}</b>", self.inline()),
                        &["chat-heading"],
                    );
                }
                Event::Start(Tag::BlockQuote(_)) => {
                    let quote = vbox(7);
                    crate::theme::style(&quote, "chat-quote");
                    self.blocks(&quote);
                    body.pack_start(&quote, false, false, 0);
                }
                Event::Start(Tag::List(start)) => self.list(body, start),
                Event::Start(Tag::Table(alignments)) => self.table(body, &alignments),
                Event::Start(Tag::CodeBlock(kind)) => {
                    let language = match &kind {
                        CodeBlockKind::Fenced(language) => {
                            language.split_whitespace().next().unwrap_or("Code")
                        }
                        CodeBlockKind::Indented => "Code",
                    };
                    code_block(body, language, &self.literal());
                }
                Event::Start(Tag::HtmlBlock) => code_block(body, "HTML", &self.literal()),
                Event::Rule => body.pack_start(
                    &gtk::Separator::new(gtk::Orientation::Horizontal),
                    false,
                    false,
                    0,
                ),
                event => {
                    // Tight lists emit inline content directly inside the list item.
                    let mut text = self.inline_event(event);
                    while self.events.peek().is_some_and(is_inline) {
                        let event = self.events.next().unwrap();
                        text.push_str(&self.inline_event(event));
                    }
                    paragraph(body, &text, &[]);
                }
            }
        }
    }

    fn list(&mut self, body: &gtk::Box, start: Option<u64>) {
        let list = vbox(5);
        let mut number = start;
        while matches!(self.events.next(), Some(Event::Start(Tag::Item))) {
            let item = hbox(7);
            let mark = number.map_or_else(|| "•".to_owned(), |n| format!("{n}."));
            let marker = label(&mark, &["muted"]);
            marker.set_valign(gtk::Align::Start);
            item.pack_start(&marker, false, false, 0);
            let content = vbox(5);
            self.blocks(&content);
            item.pack_start(&content, true, true, 0);
            list.pack_start(&item, false, false, 0);
            number = number.map(|n| n.saturating_add(1));
        }
        body.pack_start(&list, false, false, 0);
    }

    fn table(&mut self, body: &gtk::Box, alignments: &[Alignment]) {
        let grid = gtk::Grid::new();
        crate::theme::style(&grid, "chat-table");
        let mut row = 0;
        while let Some(Event::Start(tag @ (Tag::TableHead | Tag::TableRow))) = self.events.next() {
            let mut column = 0;
            while matches!(self.events.next(), Some(Event::Start(Tag::TableCell))) {
                let cell = rich_label(&self.inline(), &["chat-table-cell"]);
                if matches!(tag, Tag::TableHead) {
                    crate::theme::style(&cell, "chat-table-head");
                }
                cell.set_max_width_chars(22);
                cell.set_hexpand(true);
                cell.set_xalign(match alignments.get(column) {
                    Some(Alignment::Center) => 0.5,
                    Some(Alignment::Right) => 1.,
                    _ => 0.,
                });
                grid.attach(&cell, column as i32, row, 1, 1);
                column += 1;
            }
            row += 1;
        }
        if alignments.len() <= 4 {
            body.pack_start(&grid, false, false, 0);
        } else {
            grid.set_valign(gtk::Align::Start);
            let wrap = scroll(&grid);
            wrap.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
            wrap.set_min_content_height(0);
            wrap.set_propagate_natural_height(true);
            body.pack_start(&wrap, false, false, 0);
        }
    }

    fn literal(&mut self) -> String {
        let mut text = String::new();
        for event in self
            .events
            .by_ref()
            .take_while(|event| !matches!(event, Event::End(_)))
        {
            if let Event::Text(content) | Event::Html(content) = event {
                text.push_str(&content);
            }
        }
        text
    }

    fn inline(&mut self) -> String {
        let mut text = String::new();
        while let Some(event) = self.events.next() {
            if matches!(event, Event::End(_)) {
                break;
            }
            text.push_str(&self.inline_event(event));
        }
        text
    }

    fn inline_event(&mut self, event: Event<'a>) -> String {
        match event {
            Event::Text(text) | Event::InlineHtml(text) => escape(&text),
            Event::Code(code) => format!("<tt>{}</tt>", escape(&code)),
            Event::SoftBreak => " ".into(),
            Event::HardBreak => "\n".into(),
            Event::TaskListMarker(true) => "☑ ".into(),
            Event::TaskListMarker(false) => "☐ ".into(),
            Event::Start(Tag::Strong) => format!("<b>{}</b>", self.inline()),
            Event::Start(Tag::Emphasis) => format!("<i>{}</i>", self.inline()),
            Event::Start(Tag::Strikethrough) => format!("<s>{}</s>", self.inline()),
            Event::Start(Tag::Link { dest_url, .. }) => {
                let label = self.inline();
                match link(&dest_url, self.repo, self.head) {
                    Some(uri) => format!("<a href=\"{}\">{label}</a>", escape(&uri)),
                    None => label,
                }
            }
            Event::Start(Tag::Image { .. }) => self.inline(),
            _ => String::new(),
        }
    }
}

fn is_inline(event: &Event<'_>) -> bool {
    matches!(
        event,
        Event::Text(_)
            | Event::Code(_)
            | Event::SoftBreak
            | Event::HardBreak
            | Event::InlineHtml(_)
            | Event::TaskListMarker(_)
            | Event::Start(
                Tag::Strong
                    | Tag::Emphasis
                    | Tag::Strikethrough
                    | Tag::Link { .. }
                    | Tag::Image { .. }
            )
    )
}

fn paragraph(body: &gtk::Box, text: &str, classes: &[&str]) {
    if !text.is_empty() {
        let label = rich_label(text, classes);
        body.pack_start(&label, false, false, 0);
    }
}

fn rich_label(markup: &str, classes: &[&str]) -> gtk::Label {
    let label = label("", classes);
    crate::theme::style(&label, "chat-prose");
    label.set_markup(markup);
    label.set_selectable(true);
    label.set_line_wrap(true);
    label.set_line_wrap_mode(pango::WrapMode::WordChar);
    label.set_max_width_chars(44);
    label.set_yalign(0.);
    label.connect_activate_link(|_, uri| {
        if let Some(url) = web_url(uri) {
            if let Err(error) =
                gio::AppInfo::launch_default_for_uri(url, gio::AppLaunchContext::NONE)
            {
                eprintln!("Could not open chat link: {error}");
            }
        }
        glib::Propagation::Stop
    });
    label
}

fn code_block(body: &gtk::Box, language: &str, text: &str) {
    let panel = vbox(6);
    crate::theme::style(&panel, "chat-code");
    let bar = hbox(8);
    bar.pack_start(&label(language, &["muted"]), true, true, 0);
    let copy = button("Copy");
    let value = text.to_owned();
    copy.connect_clicked(move |_| copy_text(&value));
    bar.pack_end(&copy, false, false, 0);
    panel.pack_start(&bar, false, false, 0);
    let code = label(text.trim_end_matches('\n'), &["code-text"]);
    code.set_selectable(true);
    let wrap = scroll(&code);
    wrap.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
    wrap.set_propagate_natural_height(true);
    panel.pack_start(&wrap, false, false, 0);
    body.pack_start(&panel, false, false, 0);
}

fn escape(text: &str) -> String {
    glib::markup_escape_text(&display_text(text)).to_string()
}

fn web_url(url: &str) -> Option<&str> {
    let (scheme, address) = url.split_once("://")?;
    (matches!(scheme, "http" | "https")
        && !address.split(['/', '?', '#']).next()?.is_empty()
        && !url
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || ch == '\\'))
    .then_some(url)
}

fn link(destination: &str, repo: &str, head: &str) -> Option<String> {
    if let Some(url) = web_url(destination) {
        return Some(url.to_owned());
    }
    let (path, line) = destination.split_once("#L")?;
    let path = path.strip_prefix("./").unwrap_or(path);
    if head.len() != 40
        || !head.bytes().all(|byte| byte.is_ascii_hexdigit())
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        || path.contains([':', '\\', '?', '#'])
        || path.chars().any(char::is_control)
        || line
            .split("-L")
            .any(|n| n.is_empty() || !n.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return None;
    }
    let path = glib::uri_escape_string(path, Some("/"), false);
    Some(format!(
        "https://github.com/{repo}/blob/{head}/{path}#L{line}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        time::{Duration, Instant},
    };

    #[test]
    fn inline_formatting_escapes_html_and_resolves_links_at_the_reviewed_commit() {
        let head = "12".repeat(20);
        let source = "**Same total** with `totalGross`. See [PDF](src/pdf.ts#L76), <b>x</b>, [unsafe](local:///example).";
        let mut md = Markdown {
            events: Parser::new(source).peekable(),
            repo: "example/repo",
            head: &head,
        };
        assert!(matches!(
            md.events.next(),
            Some(Event::Start(Tag::Paragraph))
        ));
        assert_eq!(
            md.inline(),
            format!("<b>Same total</b> with <tt>totalGross</tt>. See <a href=\"https://github.com/example/repo/blob/{head}/src/pdf.ts#L76\">PDF</a>, &lt;b&gt;x&lt;/b&gt;, unsafe.")
        );
        assert_eq!(
            link("src/pdf table.ts#L76-L80", "example/repo", &head).unwrap(),
            format!("https://github.com/example/repo/blob/{head}/src/pdf%20table.ts#L76-L80")
        );
        for bad in [
            "//example.org/x",
            "../file.ts#L1",
            "file.ts#L1?x=y",
            "https:///missing-host",
        ] {
            assert_eq!(link(bad, "example/repo", &head), None);
        }
    }

    #[test]
    #[ignore = "requires a visible desktop and an artifact directory"]
    fn renders_a_formatted_review_reply_at_sidebar_width() {
        gtk::init().unwrap();
        let _appearance = crate::theme::Appearance::new(true);
        let output = PathBuf::from(std::env::var_os("CODE_FLOW_BENCH_OUTPUT").unwrap());
        std::fs::create_dir_all(&output).unwrap();
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.set_default_size(420, 755);
        let messages = vbox(10);
        messages.set_margin(8);
        let view = scroll(&messages);
        view.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        let panel = vbox(8);
        panel.pack_start(&view, true, true, 0);
        let input = crate::widgets::entry("Ask a question or request a change…");
        panel.pack_end(&input, false, false, 8);
        window.add(&panel);
        let context = serde_json::json!({"head": "b".repeat(40)});
        let reply = r#"**The editor and PDF show the same payable total**, but the printed discount lines can imply different VAT.

Both use `getBalanceEntries`, which reads `document.totalGross`. See the [editor](apps/app/src/components/Editor/PlancraftEditor/BalanceBlock/index.tsx#L163) and [PDF cent allocation](pkgs/document/document-shared/src/utils/document/italianInvoiceDiscount.ts#L76).

| What you check | Editor | Printed lines |
| --- | ---: | ---: |
| VAT | €0.50 | €0.49 |
| Payable | **€4.99** | €4.98 |

> Compare the footer **and** the printed lines.

1. Check both footers.
2. Recalculate VAT from the PDF lines.

```ts
expect(total).toBe(499)
```
"#;
        let card = super::super::Card::new(&messages, false, "VAT rounding", reply, &context);
        window.show_all();
        input.grab_focus();
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(450) {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(3));
        }
        let children = card.content.children();
        let intro = children[0].clone().downcast::<gtk::Label>().unwrap();
        assert!(intro.label().contains("<b>"));
        assert!(!intro.text().contains("**"));
        let sources = children[1].clone().downcast::<gtk::Label>().unwrap();
        assert!(sources.label().contains("<a href="));
        let table = children[2].clone().downcast::<gtk::Grid>().unwrap();
        assert_eq!(table.children().len(), 9);
        assert!(table.allocated_height() < 150);
        assert_eq!(children.len(), 6);
        crate::widgets::capture_window(&window, &output.join("review-chat-markdown.png"));
        window.close();
    }
}
