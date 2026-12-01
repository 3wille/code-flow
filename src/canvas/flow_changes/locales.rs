//! A locale edit can support a diagram when a pinned source file calls the
//! translator with its exact namespace and key. This is never a call edge.
use crate::{
    backend::{authored::locale, pinned_sources},
    canvas::{
        is_spec,
        review_flow::{Graph, GraphRelated},
        FilePatch, PatchText,
    },
};
use oxc_allocator::Allocator;
use oxc_ast::{ast::*, AstKind};
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType};
use std::collections::{BTreeSet, HashMap};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct CallLines {
    pub start: usize,
    pub key: usize,
}

pub(super) type Links = HashMap<(usize, usize), Vec<(usize, bool, CallLines)>>;

fn namespace(path: &str) -> Option<(&str, &str)> {
    let (root, name) = locale(path)?;
    Some((root, name.strip_suffix(".json")?))
}

fn within(root: &str, path: &str) -> bool {
    root.is_empty() || path.strip_prefix(root).is_some_and(|s| s.starts_with('/'))
}

fn script(path: &str) -> bool {
    !is_spec(path) && SourceType::from_path(path).is_ok_and(|s| !s.is_typescript_definition())
}

pub(super) fn consumers(
    merge: &str,
    head: &str,
    files: &[FilePatch],
    patches: &[PatchText],
) -> Links {
    let mut links = Links::new();
    for (base, oid) in [(false, head), (true, merge)] {
        let path = |i: usize| {
            if base {
                &files[i].old_path
            } else {
                &files[i].path
            }
        };
        let locales: Vec<_> = (0..files.len())
            .filter_map(|i| {
                let (root, ns) = namespace(path(i))?;
                patches[i].edited_lines(base).next().map(|_| (i, root, ns))
            })
            .collect();
        if locales.is_empty() {
            continue;
        }
        let scripts: Vec<_> = (0..files.len())
            .filter(|&i| {
                script(path(i)) && locales.iter().any(|&(_, root, _)| within(root, path(i)))
            })
            .collect();
        let other_spec = |i: usize| {
            let other = if base {
                &files[i].path
            } else {
                &files[i].old_path
            };
            (namespace(path(i)) == namespace(other)
                && patches[i].edited_lines(!base).next().is_some())
            .then(|| format!("{}:{other}", if base { head } else { merge }))
        };
        let spec = |i| format!("{oid}:{}", path(i));
        let specs: BTreeSet<_> = scripts
            .iter()
            .copied()
            .chain(locales.iter().map(|l| l.0))
            .map(spec)
            .chain(locales.iter().filter_map(|l| other_spec(l.0)))
            .collect();
        let Ok(sources) = pinned_sources::load(specs) else {
            continue;
        };
        let mut keys = HashMap::<(String, String), Vec<(&str, usize, usize)>>::new();
        for (i, root, ns) in locales {
            let Some(source) = sources.get(&spec(i)) else {
                continue;
            };
            let rows: HashMap<_, _> = patches[i]
                .review_rows()
                .iter()
                .filter_map(|&row| Some((patches[i].source_line(row, base)?, row)))
                .collect();
            // A minified JSON hunk can carry unrelated, unchanged messages on the same row.
            let mut unchanged = HashMap::new();
            if let Some(other) = other_spec(i) {
                let Some(before) = sources.get(&other) else {
                    continue;
                };
                unchanged.extend(
                    messages(before)
                        .into_iter()
                        .map(|(key, _, value)| (key, value)),
                );
            }
            for (key, line, value) in messages(source) {
                if unchanged.get(&key) == Some(&value) {
                    continue;
                }
                if let Some(&row) = rows.get(&line) {
                    keys.entry((ns.to_owned(), key))
                        .or_default()
                        .push((root, i, row));
                }
            }
        }
        for i in scripts {
            let Some(source) = sources.get(&spec(i)) else {
                continue;
            };
            for (ns, key, plural, line) in references(path(i), source) {
                let mut connect = |key| {
                    if let Some(rows) = keys.get(&(ns.clone(), key)) {
                        for &(root, file, row) in rows {
                            if within(root, path(i)) {
                                links.entry((file, row)).or_default().push((i, base, line));
                            }
                        }
                    }
                };
                if plural {
                    for form in ["zero", "one", "two", "few", "many", "other"] {
                        connect(format!("{key}_{form}"));
                    }
                }
                connect(key);
            }
        }
    }
    for consumers in links.values_mut() {
        consumers.sort_unstable();
        consumers.dedup();
    }
    links
}

pub(super) fn attach(
    graphs: &mut [Option<Graph>],
    files: &[FilePatch],
    patches: &[PatchText],
    links: &Links,
) {
    // The source picker addresses the exact Git side and line, including pre-rename paths.
    let path = |i: usize, base| {
        if base {
            files[i].old_path.as_str()
        } else {
            files[i].path.as_str()
        }
    };
    let mut translations = HashMap::<_, BTreeSet<_>>::new();
    for (&(locale, row), uses) in links {
        for &(consumer, base, lines) in uses {
            if let Some(line) = patches[locale].source_line(row, base) {
                translations
                    .entry((path(consumer, base), base, lines.start))
                    .or_default()
                    .insert((path(locale, base), line));
            }
        }
    }
    for node in graphs
        .iter_mut()
        .flatten()
        .flat_map(|graph| &mut graph.nodes)
    {
        for anchor in &mut node.anchors {
            let at = (node.file.as_str(), anchor.side == "base", anchor.line);
            let Some(targets) = translations.get(&at) else {
                continue;
            };
            for &(file, line) in targets {
                let same_file = |link: &GraphRelated| link.file == file && link.side == anchor.side;
                if anchor
                    .related
                    .iter()
                    .any(|link| same_file(link) && link.line == Some(line))
                {
                    continue;
                }
                if let Some(link) = anchor
                    .related
                    .iter_mut()
                    .find(|link| same_file(link) && link.line.is_none() && link.source.is_none())
                {
                    link.line = Some(line);
                } else {
                    anchor.related.push(GraphRelated {
                        file: file.into(),
                        label: "Translation".into(),
                        line: Some(line),
                        source: None,
                        side: anchor.side.clone(),
                    });
                }
            }
        }
    }
}

fn messages(source: &str) -> Vec<(String, usize, &str)> {
    let allocator = Allocator::default();
    let mut result = Vec::new();
    // JSON validation bounds nesting and excludes JavaScript-only syntax.
    if serde_json::from_str::<serde_json::Value>(source).is_err() {
        return result;
    }
    let Ok(Expression::ObjectExpression(root)) =
        Parser::new(&allocator, source, SourceType::default()).parse_expression()
    else {
        return result;
    };
    let lines: Vec<_> = source.match_indices('\n').map(|(i, _)| i).collect();
    let line = |byte: u32| lines.partition_point(|&i| i < byte as usize) + 1;
    let mut pending = vec![(String::new(), &*root)];
    while let Some((prefix, object)) = pending.pop() {
        for prop in &object.properties {
            let ObjectPropertyKind::ObjectProperty(p) = prop else {
                continue;
            };
            let PropertyKey::StringLiteral(name) = &p.key else {
                continue;
            };
            let key = format!("{prefix}{}", name.value);
            match &p.value {
                Expression::ObjectExpression(child) => pending.push((format!("{key}."), child)),
                Expression::StringLiteral(value) => {
                    let key_line = line(name.span.start);
                    let value_line = line(value.span.start);
                    let raw = value.span.source_text(source);
                    if key_line != value_line {
                        result.push((key.clone(), key_line, raw));
                    }
                    result.push((key, value_line, raw));
                }
                _ => {}
            }
        }
    }
    result
}

fn hook_namespace<'a>(semantic: &Semantic<'a>, call: &CallExpression<'a>) -> Option<&'a str> {
    let hook = call.callee.get_identifier_reference()?.reference_id.get()?;
    let declaration =
        semantic.symbol_declaration(semantic.symbols().get_reference(hook).symbol_id()?);
    let AstKind::ImportSpecifier(import) = declaration.kind() else {
        return None;
    };
    let Some(AstKind::ImportDeclaration(module)) = semantic.nodes().parent_kind(declaration.id())
    else {
        return None;
    };
    if module.source.value != "react-i18next" || import.imported.name() != "useTranslation" {
        return None;
    }
    // A hook with dynamic options may replace the namespace or prefix.
    match call.arguments.as_slice() {
        [Argument::StringLiteral(s)] => Some(s.value.as_str()),
        [Argument::ArrayExpression(v)] => match v.elements.first()? {
            ArrayExpressionElement::StringLiteral(s) => Some(s.value.as_str()),
            _ => None,
        },
        _ => None,
    }
}

fn references(path: &str, source: &str) -> Vec<(String, String, bool, CallLines)> {
    let mut result = Vec::new();
    let Ok(kind) = SourceType::from_path(path) else {
        return result;
    };
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, kind).parse();
    if !parsed.errors.is_empty() {
        return result;
    }
    let analysis = SemanticBuilder::new().build(&parsed.program);
    if !analysis.errors.is_empty() {
        return result;
    }
    let semantic = analysis.semantic;
    let lines: Vec<_> = source.match_indices('\n').map(|(i, _)| i).collect();
    for node in semantic.nodes().iter() {
        let AstKind::VariableDeclarator(decl) = node.kind() else {
            continue;
        };
        let (BindingPatternKind::ObjectPattern(bindings), Some(Expression::CallExpression(hook))) =
            (&decl.id.kind, &decl.init)
        else {
            continue;
        };
        let Some(ns) = hook_namespace(&semantic, hook) else {
            continue;
        };
        for prop in &bindings.properties {
            if prop.computed || !prop.key.is_specific_static_name("t") {
                continue;
            }
            let Some(symbol) = prop
                .value
                .get_binding_identifier()
                .and_then(|b| b.symbol_id.get())
            else {
                continue;
            };
            if semantic.symbol_references(symbol).any(|r| r.is_write()) {
                continue;
            }
            for reference in semantic.symbol_references(symbol) {
                let Some(AstKind::CallExpression(call)) =
                    semantic.nodes().parent_kind(reference.node_id())
                else {
                    continue;
                };
                if call.callee.span() != semantic.reference_span(reference) {
                    continue;
                }
                let Some(Argument::StringLiteral(key)) = call.arguments.first() else {
                    continue;
                };
                let Some((ns, plural)) = options(ns, &call.arguments[1..]) else {
                    continue;
                };
                let (ns, key_name) = key
                    .value
                    .split_once(':')
                    .unwrap_or((ns, key.value.as_str()));
                result.push((
                    ns.to_owned(),
                    key_name.to_owned(),
                    plural,
                    CallLines {
                        start: lines.partition_point(|&i| i < call.span.start as usize) + 1,
                        key: lines.partition_point(|&i| i < key.span.start as usize) + 1,
                    },
                ));
            }
        }
    }
    result
}

fn options<'a>(mut ns: &'a str, args: &[Argument<'a>]) -> Option<(&'a str, bool)> {
    let mut plural = false;
    for arg in args {
        match arg {
            Argument::StringLiteral(_) => continue, // default text
            Argument::ObjectExpression(obj) => {
                for prop in &obj.properties {
                    let ObjectPropertyKind::ObjectProperty(p) = prop else {
                        return None;
                    };
                    if p.computed {
                        return None;
                    }
                    match p.key.static_name()?.as_ref() {
                        "ns" => {
                            let Expression::StringLiteral(s) = &p.value else {
                                return None;
                            };
                            ns = s.value.as_str();
                        }
                        "count" => plural = true,
                        "keyPrefix" | "nsSeparator" | "keySeparator" | "ordinal" | "context" => {
                            return None
                        }
                        _ => {}
                    }
                }
            }
            _ => return None,
        }
    }
    Some((ns, plural))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_editor_messages_link_to_the_pinned_translator_that_uses_each_key() {
        let source = r#"import { useTranslation } from 'react-i18next';
function balance() {
    const { t } = useTranslation(['editor', 'other']);
    return t(
        'BalanceBlock.italianDiscountHint', 'Default');
}
function modal() {
    const { t: translate } = useTranslation('editor');
    return translate('ItalianDiscountPreviewModal.back', {count: 2});
}
function other(t) { return t('ItalianDiscountPreviewModal.back'); }
"#;
        assert_eq!(
            references("editor.tsx", source),
            vec![
                (
                    "editor".into(),
                    "BalanceBlock.italianDiscountHint".into(),
                    false,
                    CallLines { start: 4, key: 5 }
                ),
                (
                    "editor".into(),
                    "ItalianDiscountPreviewModal.back".into(),
                    true,
                    CallLines { start: 9, key: 9 }
                ),
            ]
        );
        assert_eq!(messages("{\n  \"BalanceBlock.italianDiscountHint\": \"Hint\",\n  \"ItalianDiscountPreviewModal\": {\n    \"back_one\": \"Back\"\n  }\n}"),
            vec![("BalanceBlock.italianDiscountHint".into(), 2, r#""Hint""#), ("ItalianDiscountPreviewModal.back_one".into(), 4, r#""Back""#)]);
    }
    #[test]
    fn back_opens_each_of_its_six_translations_once() {
        let file = |path: String, patch: &str| FilePatch {
            old_path: path.clone(),
            path,
            patch: patch.into(),
            status: "M".into(),
            file_commit: None,
        };
        let mut files = vec![file("Modal.tsx".into(), "")];
        let mut links = Links::new();
        for locale in ["de", "en-GB", "es", "it", "nl", "pl"] {
            links.insert(
                (files.len(), 0),
                vec![(0, false, CallLines { start: 52, key: 53 })],
            );
            files.push(file(
                format!("locales/{locale}/editor.json"),
                "@@ -8,0 +9 @@\n+  \"ItalianDiscountPreviewModal.back\": \"Back\"\n",
            ));
        }
        let patches: Vec<_> = files
            .iter()
            .map(|f| crate::canvas::patch_text(&f.patch))
            .collect();
        let graph: Graph = serde_json::from_value(serde_json::json!({"nodes": [{
            "id": "back", "title": "Go back", "layer": "Frontend", "file": "Modal.tsx", "sequence": 0, "depth": 0,
            "anchors": [
                {"kind":"call","show":"Back","line":52,"related":[{"label":"German text","file":"locales/de/editor.json","line":9}]},
                {"kind":"step","show":"Fallback label","line":53},
                {"kind":"call","show":"Before this change","line":52,"side":"base"}
            ]}], "edges": []})).unwrap();
        let mut graphs = [Some(graph)];
        attach(&mut graphs, &files, &patches, &links);
        let anchors = &graphs[0].as_ref().unwrap().nodes[0].anchors;
        let targets: Vec<_> = anchors[0]
            .related
            .iter()
            .map(|r| (r.file.as_str(), r.line, r.side.as_str()))
            .collect();
        assert_eq!(
            targets,
            files[1..]
                .iter()
                .map(|f| (f.path.as_str(), Some(9), "head"))
                .collect::<Vec<_>>()
        );
        assert_eq!(anchors[0].related[0].label, "German text");
        assert!(anchors[1].related.is_empty() && anchors[2].related.is_empty());
    }
}
