//! Highlight the two sides of a TypeScript hunk independently.
use gtk::prelude::*;
use std::ops::Range;
use tree_sitter::{Node, Parser};

const PALETTE: &[(&str, bool)] = &[
    ("source", false),
    ("keyword", false),
    ("definition", true),
    ("call", false),
    ("constant", false),
    ("type", false),
    ("string", false),
    ("comment", false),
];

#[derive(Debug)]
pub(super) struct Span {
    kind: &'static str,
    line: i32,
    columns: Range<i32>,
}

#[derive(Clone, Copy)]
pub(super) enum Language {
    TypeScript,
    Tsx,
}

impl Language {
    pub fn from_path(path: &str) -> Option<Self> {
        match path.rsplit_once('.')?.1 {
            "ts" | "mts" | "cts" | "js" | "mjs" | "cjs" => Some(Self::TypeScript),
            "tsx" | "jsx" => Some(Self::Tsx),
            _ => None,
        }
    }

    fn parser(self) -> Parser {
        let mut parser = Parser::new();
        let grammar = match self {
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX,
        };
        parser
            .set_language(&grammar.into())
            .expect("bundled TypeScript grammar");
        parser
    }
}

#[derive(Default)]
pub(super) struct Hunk {
    base: Source,
    head: Source,
}

#[derive(Default)]
struct Source {
    text: String,
    rows: Vec<SourceRow>,
}

struct SourceRow {
    visible: i32,
    bytes: Range<usize>,
    context: bool,
}

impl Hunk {
    pub fn push(&mut self, line: i32, row: &str) {
        match row.as_bytes().first() {
            Some(b'-') => self.base.push(line, &row[1..], false),
            Some(b'+') => self.head.push(line, &row[1..], false),
            Some(b' ') => {
                self.base.push(line, &row[1..], true);
                self.head.push(line, &row[1..], true);
            }
            _ => {}
        }
    }

    pub fn paint(self, base: Option<Language>, head: Option<Language>, spans: &mut Vec<Span>) {
        if let Some(language) = base {
            self.base.paint(language, head.is_none(), 1, spans);
        }
        if let Some(language) = head {
            self.head.paint(language, true, 1, spans);
        }
    }
}

impl Source {
    fn push(&mut self, visible: i32, text: &str, context: bool) {
        let start = self.text.len();
        self.text.push_str(text);
        self.rows.push(SourceRow {
            visible,
            bytes: start..self.text.len(),
            context,
        });
        self.text.push('\n');
    }

    fn paint(&self, language: Language, include_context: bool, offset: i32, out: &mut Vec<Span>) {
        if self.rows.is_empty() || self.text.len() > 512 * 1024 {
            return;
        }
        for row in self
            .rows
            .iter()
            .filter(|row| include_context || !row.context)
        {
            if !row.bytes.is_empty() {
                out.push(Span {
                    kind: "source",
                    line: row.visible,
                    columns: offset..offset + self.text[row.bytes.clone()].chars().count() as i32,
                });
            }
        }
        let Some(tree) = language.parser().parse(&self.text, None) else {
            return;
        };
        let mut pending = vec![tree.root_node()];
        while let Some(node) = pending.pop() {
            if let Some(kind) = classify(node, &self.text) {
                let bytes = node.byte_range();
                for row in self
                    .rows
                    .iter()
                    .skip(
                        self.rows
                            .partition_point(|row| row.bytes.end <= bytes.start),
                    )
                    .take_while(|row| row.bytes.start < bytes.end)
                    .filter(|row| include_context || !row.context)
                {
                    let start = bytes.start.max(row.bytes.start);
                    let end = bytes.end.min(row.bytes.end);
                    if start < end {
                        let col = offset + self.text[row.bytes.start..start].chars().count() as i32;
                        let length = self.text[start..end].chars().count() as i32;
                        out.push(Span {
                            kind,
                            line: row.visible,
                            columns: col..col + length,
                        });
                    }
                }
            } else {
                pending.extend(node.children(&mut node.walk()));
            }
        }
    }
}

pub(super) fn source_spans(path: &str, text: &str) -> Vec<Span> {
    let Some(language) = Language::from_path(path) else {
        return Vec::new();
    };
    let mut source = Source::default();
    for (row, line) in text.lines().enumerate() {
        source.push(row as i32, line, false);
    }
    let mut spans = Vec::new();
    source.paint(language, true, 0, &mut spans);
    spans
}

fn classify(node: Node<'_>, source: &str) -> Option<&'static str> {
    let parent = node.parent()?;
    let match_field = |name| parent.child_by_field_name(name) == Some(node);
    match node.kind() {
        "comment" => Some("comment"),
        "string" | "regex" | "string_fragment" | "escape_sequence" | "`" => Some("string"),
        "number" | "true" | "false" | "null" | "undefined" => Some("constant"),
        "type_identifier" | "predefined_type" => Some("type"),
        "{" | "}"
            if parent.kind() == "statement_block"
                && parent.parent().is_some_and(|p| function(p.kind())) =>
        {
            Some("definition")
        }
        "function" | "=>" => Some("definition"),
        "identifier" | "property_identifier" => {
            if (function(parent.kind()) && match_field("name"))
                || (parent.kind() == "variable_declarator"
                    && match_field("name")
                    && parent
                        .child_by_field_name("value")
                        .is_some_and(|n| function(n.kind())))
            {
                Some("definition")
            } else if (parent.kind() == "call_expression" && match_field("function"))
                || (parent.kind() == "member_expression"
                    && match_field("property")
                    && parent.parent().is_some_and(|call| {
                        call.kind() == "call_expression"
                            && call.child_by_field_name("function") == Some(parent)
                    }))
            {
                Some("call")
            } else if parent.kind().starts_with("jsx_") && match_field("name") {
                Some("type")
            } else if (parent.kind() == "variable_declarator"
                && match_field("name")
                && parent
                    .parent()
                    .and_then(|declaration| declaration.child(0))
                    .is_some_and(|keyword| keyword.kind() == "const"))
                || source[node.byte_range()]
                    .bytes()
                    .any(|b| b.is_ascii_uppercase())
                    && source[node.byte_range()]
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            {
                Some("constant")
            } else {
                None
            }
        }
        "as" | "async" | "await" | "break" | "case" | "catch" | "class" | "const" | "continue"
        | "declare" | "default" | "delete" | "do" | "else" | "enum" | "export" | "extends"
        | "finally" | "for" | "from" | "if" | "implements" | "import" | "in" | "instanceof"
        | "interface" | "keyof" | "let" | "new" | "of" | "private" | "protected" | "public"
        | "readonly" | "return" | "satisfies" | "static" | "super" | "switch" | "this"
        | "throw" | "try" | "type" | "typeof" | "var" | "void" | "while" | "yield" => {
            Some("keyword")
        }
        _ => None,
    }
}

fn function(kind: &str) -> bool {
    matches!(
        kind,
        "function_declaration"
            | "function_expression"
            | "arrow_function"
            | "method_definition"
            | "generator_function_declaration"
            | "generator_function"
            | "function_signature"
            | "method_signature"
    )
}

pub(super) fn style(view: &gtk::TextView) {
    let table = view.buffer().unwrap().tag_table().unwrap();
    for (name, bold) in PALETTE {
        let name = format!("syntax-{name}");
        let color = crate::theme::color(view, &name.replace('-', "_"));
        let tag = table.lookup(&name).unwrap_or_else(|| {
            let tag = gtk::TextTag::new(Some(&name));
            if *bold {
                tag.set_weight(700);
            }
            table.add(&tag);
            tag
        });
        if tag.foreground_rgba() != Some(color) {
            tag.set_foreground_rgba(Some(&color));
        }
    }
    for name in ["add", "del"] {
        let Some(tag) = table.lookup(name) else {
            continue;
        };
        let color = crate::theme::color(view, &format!("syntax_{name}_bg"));
        if tag.paragraph_background_rgba() != Some(color) {
            tag.set_paragraph_background_rgba(Some(&color));
        }
    }
}

pub(super) fn apply(buffer: &gtk::TextBuffer, spans: Vec<Span>) {
    for span in spans {
        let name = format!("syntax-{}", span.kind);
        buffer.apply_tag_by_name(
            &name,
            &buffer.iter_at_line_offset(span.line, span.columns.start),
            &buffer.iter_at_line_offset(span.line, span.columns.end),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token<'a>(rows: &[&'a str], span: &Span) -> String {
        rows[span.line as usize]
            .chars()
            .skip(span.columns.start as usize)
            .take(span.columns.len())
            .collect()
    }

    #[test]
    fn highlights_source_without_a_diff_prefix() {
        let source = "export function café() {\r\n  return 42;\r\n}\r\n";
        let rows: Vec<_> = source.lines().collect();
        let spans = source_spans("script.ts", source);
        for (kind, expected) in [
            ("keyword", "export"),
            ("definition", "café"),
            ("constant", "42"),
        ] {
            assert!(spans
                .iter()
                .any(|span| span.kind == kind && token(&rows, span) == expected));
        }
    }

    #[test]
    fn distinguishes_functions_constants_calls_and_braces_on_both_diff_sides() {
        let rows = [
            " export function calculate(rate: number) {",
            "-  const café = oldValue(rate);",
            "+  const café = nextValue(rate);",
            "+  const check = () => {",
            "+    return café > 1;",
            "+  };",
            " }",
        ];
        let mut hunk = Hunk::default();
        for (index, row) in rows.iter().enumerate() {
            hunk.push(index as i32, row);
        }
        let mut spans = Vec::new();
        hunk.paint(
            Some(Language::TypeScript),
            Some(Language::TypeScript),
            &mut spans,
        );
        for (line, kind, expected) in [
            (0, "definition", "calculate"),
            (0, "type", "number"),
            (1, "constant", "café"),
            (1, "call", "oldValue"),
            (2, "call", "nextValue"),
            (3, "definition", "check"),
            (3, "definition", "{"),
            (4, "keyword", "return"),
            (5, "definition", "}"),
            (6, "definition", "}"),
        ] {
            assert!(
                spans.iter().any(|span| span.line == line
                    && span.kind == kind
                    && token(&rows, span) == expected),
                "missing {kind} {expected} on row {line}: {spans:?}"
            );
        }
        assert_eq!(
            spans
                .iter()
                .filter(|s| s.line == 0 && s.kind == "source")
                .count(),
            1
        );
    }

    #[test]
    fn a_deleted_multiline_comment_does_not_color_the_new_tsx() {
        let rows = [
            "-/* old",
            "+export const Hint = () => <Badge title='Discount' />;",
            "- * return hidden(); */",
        ];
        let mut hunk = Hunk::default();
        for (index, row) in rows.iter().enumerate() {
            hunk.push(index as i32, row);
        }
        let mut spans = Vec::new();
        hunk.paint(Some(Language::Tsx), Some(Language::Tsx), &mut spans);
        assert!(spans.iter().any(|s| s.line == 2 && s.kind == "comment"));
        assert!(!spans.iter().any(|s| s.line == 1 && s.kind == "comment"));
        for (kind, expected) in [
            ("definition", "Hint"),
            ("type", "Badge"),
            ("string", "'Discount'"),
        ] {
            assert!(spans
                .iter()
                .any(|s| s.line == 1 && s.kind == kind && token(&rows, s) == expected));
        }
    }
}
