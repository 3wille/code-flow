//! Extract statements and *bound* direct calls. An import, a member name,
//! registration, or anonymous callback is never itself a runtime edge.
use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_parser::Parser;
use oxc_semantic::{NodeId, SemanticBuilder};
use oxc_span::{GetSpan, SourceType};
use std::{collections::HashMap, path::Path};

#[derive(Debug, Clone)]
pub(super) enum Target {
    Local(usize),
    Import(String, String),
}

#[derive(Debug)]
pub(super) struct Statement {
    pub line: usize,
    pub end: usize,
    pub kind: &'static str,
    pub target: Option<Target>,
}

#[derive(Debug)]
pub(super) struct Function {
    pub name: String,
    pub rows: Vec<Statement>,
}

#[derive(Default)]
pub(super) struct Module {
    pub functions: Vec<Function>,
    pub exports: HashMap<String, Target>,
}

/// Colocation alone is not a link. Check top-level imports in the pinned
/// test, even when its imports are far outside the changed hunks.
pub(crate) fn imports_sibling(path: &str, source: &str, name: &str) -> bool {
    let Ok(kind) = SourceType::from_path(Path::new(path)) else {
        return false;
    };
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, kind).parse();
    parsed.errors.is_empty()
        && parsed.program.body.iter().any(|stmt| {
            let oxc_ast::ast::Statement::ImportDeclaration(d) = stmt else {
                return false;
            };
            d.source.value.as_str().strip_prefix("./").is_some_and(|p| {
                p == name
                    || p.rsplit_once('.').is_some_and(|(stem, ext)| {
                        stem == name
                            && matches!(
                                ext,
                                "js" | "ts" | "jsx" | "tsx" | "mts" | "mjs" | "cjs" | "cts"
                            )
                    })
            })
        })
}

pub(super) fn parse(path: &str, source: &str) -> Option<Module> {
    let allocator = Allocator::default();
    let parsed = Parser::new(
        &allocator,
        source,
        SourceType::from_path(Path::new(path)).ok()?,
    )
    .parse();
    if !parsed.errors.is_empty() {
        return None;
    }
    let analysis = SemanticBuilder::new().build(&parsed.program);
    if !analysis.errors.is_empty() {
        return None;
    }
    let sem = analysis.semantic;
    let nodes = sem.nodes();
    let mut module = Module::default();
    let mut scopes = HashMap::<NodeId, usize>::new();
    let mut bindings = HashMap::new();
    let newlines: Vec<_> = source.match_indices('\n').map(|(i, _)| i as u32).collect();
    let line = |byte| newlines.partition_point(|&i| i < byte) + 1;

    for node in nodes.iter() {
        let parent = nodes.parent_kind(node.id());
        match node.kind() {
            AstKind::ImportSpecifier(s) if !s.import_kind.is_type() => {
                if let Some(AstKind::ImportDeclaration(d)) = parent {
                    if !d.import_kind.is_type() {
                        bindings.insert(
                            s.local.symbol_id.get()?,
                            Target::Import(
                                d.source.value.to_string(),
                                s.imported.name().to_string(),
                            ),
                        );
                    }
                }
            }
            AstKind::ExportNamedDeclaration(e) if !e.export_kind.is_type() => {
                if let Some(source) = &e.source {
                    for s in &e.specifiers {
                        if !s.export_kind.is_type() {
                            module.exports.insert(
                                s.exported.name().to_string(),
                                Target::Import(
                                    source.value.to_string(),
                                    s.local.name().to_string(),
                                ),
                            );
                        }
                    }
                }
            }
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => {
                // Every callback owns its calls and returns. Merely passing
                // that callback does not prove when (or if) it will execute.
                let mut declaration = node.id();
                let binding = match (node.kind(), parent) {
                    (AstKind::Function(f), _) if f.body.is_none() => continue,
                    (AstKind::Function(f), _) if f.is_declaration() => f.id.as_ref(),
                    (_, Some(AstKind::VariableDeclarator(d))) => {
                        declaration = nodes.parent_id(nodes.parent_id(node.id())?)?;
                        d.id.get_binding_identifier()
                    }
                    _ => None,
                };
                let name = binding.map(|b| b.name.to_string()).unwrap_or_else(|| {
                    // Context for display only. A passed callback is a separate
                    // scope even when the containing function has the same name.
                    let context = nodes
                        .ancestor_kinds(node.id())
                        .skip(1)
                        .find_map(|k| match k {
                            AstKind::ObjectProperty(p) => p.key.name().map(|n| n.to_string()),
                            AstKind::VariableDeclarator(d) => {
                                d.id.get_identifier_name().map(|n| n.to_string())
                            }
                            AstKind::Function(f) => f.name().map(|n| n.to_string()),
                            _ => None,
                        })
                        .unwrap_or_else(|| "anonymous".into());
                    format!("{context} callback")
                });
                let index = module.functions.len();
                scopes.insert(node.id(), index);
                module.functions.push(Function {
                    name: name.clone(),
                    rows: vec![],
                });
                if let Some(symbol) = binding.and_then(|b| b.symbol_id.get()) {
                    if !sem.symbols().symbol_is_mutated(symbol)
                        && sem.symbols().get_redeclarations(symbol).is_empty()
                    {
                        bindings.insert(symbol, Target::Local(index));
                        if matches!(
                            nodes.parent_kind(declaration),
                            Some(AstKind::ExportNamedDeclaration(_))
                        ) {
                            module.exports.insert(name, Target::Local(index));
                        }
                    }
                }
            }
            _ => (),
        }
    }
    for node in nodes.iter() {
        let (kind, target, span) = match node.kind() {
            AstKind::CallExpression(c) => {
                let target = c
                    .callee
                    .get_identifier_reference()
                    .and_then(|id| id.reference_id.get())
                    .and_then(|id| sem.symbols().get_reference(id).symbol_id())
                    .and_then(|id| bindings.get(&id))
                    .cloned();
                ("call", target, c.callee.span())
            }
            AstKind::IfStatement(s) => ("if", None, s.test.span()),
            AstKind::SwitchCase(s) => (
                "if",
                None,
                s.test.as_ref().map(GetSpan::span).unwrap_or(s.span),
            ),
            AstKind::ReturnStatement(s) => ("return", None, s.span),
            AstKind::ArrowFunctionExpression(f) if f.expression => ("return", None, f.body.span),
            AstKind::ThrowStatement(s) => ("error", None, s.span),
            AstKind::AssignmentExpression(s) => ("write", None, s.span),
            AstKind::VariableDeclarator(d)
                if d.init.is_some() && !d.init.as_ref()?.is_function() =>
            {
                ("step", None, d.id.span())
            }
            _ => continue,
        };
        let Some(scope) = nodes.ancestors(node.id()).find_map(|n| scopes.get(&n.id())) else {
            continue;
        };
        module.functions[*scope].rows.push(Statement {
            line: line(span.start),
            end: line(span.end.saturating_sub(1)),
            kind,
            target,
        });
    }
    Some(module)
}
