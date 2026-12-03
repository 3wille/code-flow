use super::{pi, state_dir, Clone, Result, Review};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashSet, fs, io::Write, path::Path, sync::atomic::AtomicBool};

mod pipeline;
mod support;
pub use pipeline::generate;
pub(crate) use support::locale;
pub const CACHE_FOLDER: &str = "authored-flows-v14";
const PREVIOUS_CACHES: [&str; 7] = [
    "authored-flows-v13",
    "authored-flows-v11",
    "authored-flows-v10",
    "authored-flows-v9",
    "authored-flows-v8",
    "authored-flows-v7",
    "authored-flows-v6",
];

fn resolve_authored(repo: &Clone<'_>, review: &Review, raw: &Value) -> Result<Vec<Value>> {
    let paths: Vec<_> = review.files.iter().map(|f| f.path.as_str()).collect();
    // Newly authored traces must resolve to real anchored boxes. The canvas
    // can still open saved legacy exports; a file list isn't a successful draft.
    let renames: Vec<_> = review
        .files
        .iter()
        .filter(|f| f.old_path != f.path)
        .map(|f| (&f.path, &f.old_path))
        .collect();
    let mut input = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
    serde_json::to_writer(
        &mut input,
        &json!({"draft":raw["flows"],"manifest":paths,"renames":renames}),
    )
    .map_err(|e| e.to_string())?;
    input.flush().map_err(|e| e.to_string())?;
    let script = concat!(
        include_str!("../../flowgen/automatic.mjs"),
        r#"
import {readFileSync} from 'node:fs'
const [path, merge, head] = process.argv.slice(1)
const {draft, manifest, renames} = JSON.parse(readFileSync(path, 'utf8'))
const source = pinnedGraphSource('.', merge, head, new Map(renames))
try { console.log(JSON.stringify(authoredGroups(draft, manifest, source))) }
catch (e) { console.error('Invalid Flowgen trace: ' + e.message); process.exitCode = 1 }
"#
    );
    let bytes = super::run(
        &repo.root,
        "node",
        &[
            "--input-type=module",
            "-e",
            script,
            input.path().to_str().ok_or("Invalid temporary file path")?,
            &review.merge,
            &review.head,
        ],
        repo.cancel,
    )?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

fn draft_json(text: &str) -> Result<Value> {
    let text = text.trim();
    let body = text
        .strip_prefix("```json")
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(text);
    serde_json::from_str(body.trim()).map_err(|e| format!("Invalid Flowgen JSON: {e}"))
}

fn plan_titles(plan: &Value) -> Result<Vec<String>> {
    let items = plan["titles"]
        .as_array()
        .filter(|items| !items.is_empty())
        .ok_or("Pi’s plan needs at least one flow.")?;
    let mut titles = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let title = item
            .as_str()
            .ok_or_else(|| format!("Pi’s plan title {} is not text.", index + 1))?;
        let title = title
            .split(|c: char| c.is_whitespace() || c.is_control())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if title.is_empty() {
            return Err(format!("Pi’s plan title {} is empty.", index + 1));
        }
        if titles.contains(&title) {
            return Err("Pi’s plan repeats a flow title.".into());
        }
        titles.push(title);
    }
    Ok(titles)
}

#[cfg(test)]
#[test]
fn validates_plan_before_starting_any_flow() {
    assert_eq!(
        plan_titles(&draft_json("```json\n{\"titles\":[\" Open form \",\"Save\"]}\n```").unwrap())
            .unwrap(),
        ["Open form", "Save"]
    );
    for invalid in [
        json!({"titles":[]}),
        json!({"titles":["A","A "]}),
        json!({"titles":["\n"]}),
        json!({"titles":[42]}),
    ] {
        assert!(plan_titles(&invalid).is_err());
    }
    let long = "Verify that fully cancelling a discounted Italian invoice preserves the expected positions and totals in the resulting document";
    assert_eq!(
        plan_titles(&json!({"titles":[format!("{long}\n in the editor")]})).unwrap(),
        [format!("{long} in the editor")]
    );
}

#[cfg(test)]
#[test]
fn should_keep_each_distinct_behavior_in_the_flow_picker() {
    let titles = [
        "Preview a discounted Italian invoice",
        "Explain the discount in the editor balance",
        "Print the discount on the PDF",
        "Send the discount as SdI invoice lines",
        "Cancel a discounted invoice",
    ];
    assert_eq!(plan_titles(&json!({"titles": titles})).unwrap(), titles);
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct FileRole {
    id: usize,
    flow: Option<usize>,
    why: String,
}

fn file_roles(plan: &Value, files: usize, flows: usize) -> Result<Vec<FileRole>> {
    let roles: Vec<FileRole> = serde_json::from_value(plan["files"].clone())
        .map_err(|_| "Pi’s plan needs a file ID, flow index or null, and reason for every file.")?;
    let mut seen = std::collections::HashSet::new();
    for role in &roles {
        if role.id >= files
            || !seen.insert(role.id)
            || role.flow.is_some_and(|flow| flow >= flows)
            || role.why.trim().is_empty()
        {
            return Err(format!(
                "Invalid or duplicate file assignment for ID {}.",
                role.id
            ));
        }
    }
    if seen.len() != files {
        return Err("Pi’s plan does not account for every changed file.".into());
    }
    Ok(roles)
}

fn apply_file_roles(
    groups: &mut Vec<Value>,
    slots: &[usize],
    titles: &[String],
    paths: &[&str],
    roles: &[FileRole],
    classified: bool,
) -> Result<()> {
    // The earliest published diagram owns shared source. A supporting entry
    // may explain a patch but never becomes an execution step or an edge.
    let mut owned = HashSet::new();
    for group in groups.iter_mut() {
        let steps = group["steps"]
            .as_array_mut()
            .ok_or("Invalid saved diagram.")?;
        for step in steps.iter_mut() {
            step["files"]
                .as_array_mut()
                .ok_or("Missing diagram files.")?
                .retain(|p| p.as_str().is_some_and(|s| owned.insert(s.to_owned())));
        }
        steps.retain(|s| !s["files"].as_array().unwrap().is_empty());
    }
    let mut waiting = vec![Vec::new(); titles.len()];
    let mut pending = Vec::new();
    let mut unassigned = Vec::new();
    for role in roles {
        let path = paths[role.id];
        if owned.contains(path) {
            continue;
        }
        let entry = json!({"purpose":role.why.trim(),"files":[path]});
        match role.flow {
            Some(slot) => match slots.iter().position(|&s| s == slot) {
                Some(i) => groups[i]["steps"].as_array_mut().unwrap().push(entry),
                None => waiting[slot].push(entry),
            },
            None if classified => unassigned.push(entry),
            None => pending.push(entry),
        }
    }
    for (title, steps) in titles.iter().zip(waiting) {
        if !steps.is_empty() {
            groups.push(json!({"title":format!("{title} · awaiting diagram"), "steps":steps}));
        }
    }
    for (title, steps) in [
        ("Pending flow assignments", pending),
        ("Unassigned changes", unassigned),
    ] {
        if !steps.is_empty() {
            groups.push(json!({"title":title,"steps":steps}));
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn planned_support_preserves_diagram_ownership_and_accounts_for_remaining_files() {
    let plan = json!({"files":[
        {"id":0,"flow":null,"why":"Implements reopening"},
        {"id":1,"flow":0,"why":"Tests reopening"},
        {"id":2,"flow":null,"why":"Role is unclear"},
        {"id":3,"flow":1,"why":"Shows the editor action"}
    ]});
    assert!(file_roles(&plan, 4, 1).is_err());
    let roles = file_roles(&plan, 4, 2).unwrap();
    let mut groups = vec![json!({"steps":[{"node":"Reopen","files":["implementation"]}]})];
    apply_file_roles(
        &mut groups,
        &[0],
        &["Reopen".into(), "Preview".into()],
        &["implementation", "test", "unknown", "editor"],
        &roles,
        true,
    )
    .unwrap();
    assert_eq!(groups[0]["steps"][0]["node"], "Reopen");
    assert_eq!(
        groups[0]["steps"][1],
        json!({"purpose":"Tests reopening","files":["test"]})
    );
    assert_eq!(groups[1]["title"], "Preview · awaiting diagram");
    assert_eq!(groups[1]["steps"][0]["files"], json!(["editor"]));
    assert!(groups[1].get("graph").is_none());
    assert_eq!(groups[2]["steps"][0]["files"], json!(["unknown"]));
}

pub enum Progress<'a> {
    Status(&'a str),
    Plan(&'a [String], usize),
    /// A durable, reviewable snapshot; every Git patch has an owner even
    /// while some of the diagrams and supporting-file explanations are pending.
    Ready(&'a [u8], usize, usize),
    /// Available if generation stops before a verified diagram is published.
    Fallback(&'a [u8], &'static str),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Overview,
    Diagrams,
}

fn overview_groups(
    titles: &[String],
    descriptions: &[String],
    focus: &[Vec<usize>],
    paths: &[&str],
    roles: &[FileRole],
) -> Vec<Value> {
    let mut groups: Vec<_> = titles
        .iter()
        .enumerate()
        .map(|(i, title)| json!({"title":title,"description":descriptions.get(i),"steps":[]}))
        .collect();
    groups.push(json!({"title":"Unassigned changes","steps":[]}));
    for role in roles {
        groups[role.flow.unwrap_or(titles.len())]["steps"]
            .as_array_mut()
            .unwrap()
            .push(json!({"purpose":role.why.trim(),"files":[paths[role.id]]}));
    }
    for (slot, ids) in focus.iter().enumerate() {
        let shared: Vec<_> = roles
            .iter()
            .filter(|r| r.flow != Some(slot) && ids.contains(&r.id))
            .map(|r| paths[r.id])
            .collect();
        if !shared.is_empty() {
            groups[slot]["steps"]
                .as_array_mut()
                .unwrap()
                .push(json!({"purpose":descriptions[slot], "files":[], "references":shared}));
        }
    }
    groups.retain(|group| !group["steps"].as_array().unwrap().is_empty());
    groups
}

#[cfg(test)]
#[test]
fn overview_is_reviewable_without_a_diagram_and_keeps_unassigned_files() {
    let roles = file_roles(
        &json!({"files":[
            {"id":0,"flow":0,"why":"Adds the entry point"},
            {"id":1,"flow":0,"why":"Exercises the entry point"},
            {"id":2,"flow":null,"why":"Connection unclear"}
        ]}),
        3,
        2,
    )
    .unwrap();
    let groups = overview_groups(
        &["Open invoice".into(), "Cancel invoice".into()],
        &[
            "Reopen a rejected invoice so it can be corrected.".into(),
            "Cancel a rejected invoice.".into(),
        ],
        &[vec![0], vec![0]],
        &["a", "b", "c"],
        &roles,
    );
    assert_eq!(groups.len(), 3);
    assert_eq!(
        groups[0]["steps"][1]["purpose"],
        "Exercises the entry point"
    );
    assert_eq!(
        groups[0]["description"],
        "Reopen a rejected invoice so it can be corrected."
    );
    assert_eq!(groups[1]["steps"][0]["references"], json!(["a"]));
    assert_eq!(groups[2]["steps"][0]["files"], json!(["c"]));
    assert!(groups.iter().all(|group| group.get("graph").is_none()));
}

fn cached_bundle(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

pub fn cached_comparison(merge: &str, head: &str) -> Result<Option<Vec<u8>>> {
    if !super::pinned_sources::valid_oid(merge) || !super::pinned_sources::valid_oid(head) {
        return Err("Invalid saved flow revision.".into());
    }
    for version in std::iter::once(CACHE_FOLDER).chain(PREVIOUS_CACHES) {
        if let Some(bytes) = cached_bundle(
            &state_dir()
                .join(version)
                .join(format!("{merge}-{head}.json")),
        )? {
            return Ok(Some(bytes));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_graph_export_resolves_against_git_even_when_working_source_differs() {
        let temp = tempfile::tempdir().unwrap();
        let repo = Clone {
            root: temp.path().to_owned(),
            cancel: None,
        };
        repo.git(&["init", "-q"]).unwrap();
        let source = repo.root.join("action.ts");
        fs::write(&source, "function act() {\n  send();\n}\n").unwrap();
        repo.git(&["add", "action.ts"]).unwrap();
        repo.git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "fixture",
        ])
        .unwrap();
        let head = repo.resolve("HEAD").unwrap();
        let review = Review {
            head: head.clone(),
            base: head.clone(),
            merge: head,
            scope: String::new(),
            files: vec![crate::canvas::FilePatch {
                path: "action.ts".into(),
                old_path: "action.ts".into(),
                status: "M".into(),
                patch: String::new(),
                file_commit: None,
            }],
        };
        fs::write(source, "// working copy").unwrap();
        let mut draft = json!({"flows":[{"title":"Submit","steps":[{"id":"Submit","file":"action.ts",
            "sequence":0,"depth":0,"anchors":[{"text":"send();","kind":"call","show":"Send request"}]}],
            "edges":[]}]});
        let result = resolve_authored(&repo, &review, &draft).unwrap();
        let anchor = &result[0]["graph"]["nodes"][0]["anchors"][0];
        assert_eq!(anchor["line"], 2);
        assert_eq!(anchor["source"], "  send();");
        assert_eq!(result[0]["steps"][0]["files"], json!(["action.ts"]));
        draft["flows"][0]["steps"][0]["anchors"][0]["text"] = json!("// working copy");
        assert!(resolve_authored(&repo, &review, &draft)
            .unwrap_err()
            .contains("matched 0 lines"));
    }
}
