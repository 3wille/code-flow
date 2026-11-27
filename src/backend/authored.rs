use super::{pi, state_dir, Clone, Result, Review};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashSet, fs, io::Write, path::Path, sync::atomic::AtomicBool};

#[derive(Deserialize)]
struct Draft {
    flows: Vec<Group>,
}
#[derive(Deserialize)]
struct Group {
    title: String,
    steps: Vec<Step>,
}
#[derive(Deserialize)]
struct Step {
    purpose: String,
    depth: usize,
    parent: Option<usize>,
    call_label: Option<String>,
    return_label: Option<String>,
    files: Vec<usize>,
    #[serde(default)]
    references: Vec<usize>,
}

/// Turn a review trace in depth-first reading order into Flowgen sequence columns.
/// Descend below the caller, then advance right for the next sibling or resumed level.
fn review_step_grid(
    steps: impl Iterator<Item = (usize, Option<usize>)>,
) -> std::result::Result<Vec<(usize, usize)>, String> {
    let mut grid = Vec::new();
    let mut column = 0;
    let mut ancestors = Vec::new();
    for (index, (depth, parent)) in steps.enumerate() {
        if depth > ancestors.len() {
            return Err(format!(
                "Missing caller before step {} at depth {depth}.",
                index + 1
            ));
        }
        if depth < ancestors.len() {
            column += 1;
        }
        ancestors.truncate(depth);
        if parent != ancestors.last().copied() {
            return Err(format!(
                "Step {} has an invalid caller for depth {depth}.",
                index + 1
            ));
        }
        grid.push((column, depth));
        ancestors.push(index);
    }
    Ok(grid)
}

fn assemble(draft: Draft, paths: &[&str]) -> Result<Vec<Value>> {
    let mut assigned = HashSet::new();
    let mut flows = Vec::new();
    for group in draft.flows {
        let mut steps = Vec::new();
        let grid = review_step_grid(group.steps.iter().map(|s| (s.depth, s.parent)))?;
        for (step, (sequence, depth)) in group.steps.into_iter().zip(grid) {
            if step.purpose.trim().is_empty() || step.files.is_empty() {
                return Err("Pi returned an empty flow step.".into());
            }
            let mut files = Vec::new();
            for id in step.files {
                if !assigned.insert(id) {
                    return Err(format!("Pi assigned file {id} twice."));
                }
                files.push(
                    paths
                        .get(id)
                        .ok_or("Pi returned an unknown changed file.")?,
                );
            }
            let references = step
                .references
                .into_iter()
                .map(|id| paths.get(id).copied().ok_or("Unknown file reference"))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            steps.push(json!({
                "purpose": step.purpose, "sequence": sequence, "depth": depth,
                "parent": step.parent, "call_label": step.call_label, "return_label": step.return_label,
                "files": files, "references": references
            }));
        }
        if group.title.trim().is_empty() || steps.is_empty() {
            return Err("Pi returned an empty flow.".into());
        }
        flows.push(json!({"title":group.title,"steps":steps}));
    }
    if flows.is_empty() && !paths.is_empty() {
        return Err("Pi returned no flows.".into());
    }
    let missing: Vec<_> = paths
        .iter()
        .enumerate()
        .filter(|(id, _)| !assigned.contains(id))
        .map(|(_, path)| path)
        .collect();
    if !missing.is_empty() {
        flows.push(json!({"title":"Unassigned changes","steps":[{"purpose":"Review remaining files","sequence":0,"depth":0,"files":missing}]}));
    }
    Ok(flows)
}

pub fn generate(root: &Path, review: &Review, cancel: &AtomicBool) -> Result<Vec<u8>> {
    let repo = Clone::open(root, Some(cancel))?;
    let _guard = repo.review_lock(true)?;
    let dir = state_dir().join("authored-flows-v3");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let cache = dir.join(format!("{}-{}.json", review.merge, review.head));
    match fs::read(&cache) {
        Ok(bytes) => return Ok(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.to_string()),
    }
    if repo.resolve("HEAD")? != review.head {
        return Err("Checkout changed. Reopen the review.".into());
    }
    repo.clean()?;
    let paths: Vec<_> = review.files.iter().map(|f| f.path.as_str()).collect();
    let excerpt = (150_000 / paths.len().max(1)).min(12000);
    let files: Vec<_> = review.files.iter().enumerate().map(|(id, f)| json!({
        "id":id,"path":f.path,"status":f.status,"patch_excerpt":f.patch.chars().take(excerpt).collect::<String>()
    })).collect();
    let snapshot = json!({"merge":review.merge,"head":review.head,"files":files});
    let (text, runtime) = pi::author(
        &repo,
        &snapshot,
        include_str!("../../flowgen/author.md"),
        cancel,
    ).map_err(|error| {
        if error.contains("invalid_api_key") || error.contains("(401)") {
            return "Pi authentication failed. Update the credential for your configured Pi provider, or clear Use Pi for a rules-only review.".to_owned();
        }
        error
    })?;
    let trimmed = text.trim();
    let body = trimmed
        .strip_prefix("```json")
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(trimmed);
    let draft = serde_json::from_str(body.trim())
        .map_err(|e| format!("Invalid Flowgen response from Pi: {e}"))?;
    let flows = assemble(draft, &paths)?;
    let bytes = serde_json::to_vec_pretty(&json!({"format":"flowgen-pr-review-v1","merge":review.merge,"head":review.head,"author":runtime,"flows":flows})).map_err(|e|e.to_string())?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    tmp.write_all(&bytes).map_err(|e| e.to_string())?;
    tmp.persist(cache).map_err(|e| e.to_string())?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lays_out_nested_calls_then_resumes_the_caller_level() {
        let steps = [
            (0, None),
            (1, Some(0)),
            (2, Some(1)),
            (1, Some(0)),
            (0, None),
        ];
        assert_eq!(
            review_step_grid(steps.into_iter()).unwrap(),
            [(0, 0), (0, 1), (0, 2), (1, 1), (2, 0)]
        );
        assert!(review_step_grid([(0, None), (2, Some(0))].into_iter()).is_err());
        assert!(review_step_grid([(0, None), (0, None), (1, Some(0))].into_iter()).is_err());
    }
    #[test]
    fn preserves_branch_guard_and_return_in_authored_export() {
        let draft = serde_json::from_value(json!({"flows":[{"title":"Connect","steps":[
            {"purpose":"connect","depth":0,"files":[0]},
            {"purpose":"reuse","depth":1,"parent":0,"files":[1],"call_label":"matching VAT","return_label":"connected account"},
            {"purpose":"replace","depth":1,"parent":0,"files":[2],"call_label":"changed VAT"}
        ]}]})).unwrap();
        let export = assemble(draft, &["connect", "reuse", "replace"]).unwrap();
        let steps = &export[0]["steps"];
        assert_eq!(steps[1]["call_label"], "matching VAT");
        assert_eq!(steps[1]["return_label"], "connected account");
        assert_eq!(steps[2]["call_label"], "changed VAT");
        assert!(steps[2]["return_label"].is_null());
    }
    #[test]
    fn keeps_one_patch_per_path_with_shared_references_and_missing_files() {
        let draft = |ids: &[usize]| {
            serde_json::from_value(json!({"flows":[{"title":"Account","steps":[{"purpose":"Connect","depth":0,"files":ids,"references":[1]}]}]})).unwrap()
        };
        let paths = ["a", "b"];
        let groups = assemble(draft(&[0]), &paths).unwrap();
        assert_eq!(groups[0]["steps"][0]["references"], json!(["b"]));
        assert_eq!(groups[1]["steps"][0]["files"], json!(["b"]));
        assert!(assemble(draft(&[0, 0]), &paths).is_err());
        assert!(assemble(draft(&[2]), &paths).is_err());
    }
}
