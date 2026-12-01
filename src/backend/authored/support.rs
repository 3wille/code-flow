//! File-level evidence, never execution edges. Only remove a file from Pi's
//! assignment queue when it can inherit an unambiguous representative's flow.
use super::*;
use crate::backend::pinned_sources;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub(super) struct Link {
    pub file: usize,
    pub owner: usize,
    pub why: String,
}

pub(crate) fn locale(path: &str) -> Option<(&str, &str)> {
    let (root, tail) = path
        .rsplit_once("/locales/")
        .or_else(|| path.strip_prefix("locales/").map(|p| ("", p)))?;
    let (language, name) = tail.split_once('/')?;
    (!language.is_empty() && name.ends_with(".json")).then_some((root, name))
}

fn keys(data: &str) -> Option<BTreeMap<String, Value>> {
    fn visit(out: &mut BTreeMap<String, Value>, prefix: &str, value: Value) {
        match value {
            Value::Object(object) => {
                for (key, v) in object {
                    // JSON Pointer escaping keeps nested and literal-dot keys distinct.
                    visit(
                        out,
                        &format!("{prefix}/{}", key.replace('~', "~0").replace('/', "~1")),
                        v,
                    );
                }
            }
            value => {
                out.insert(prefix.to_owned(), value);
            }
        }
    }
    let mut result = BTreeMap::new();
    visit(&mut result, "", serde_json::from_str(data).ok()?);
    Some(result)
}

pub(super) fn links(repo: &Clone<'_>, review: &Review) -> Result<Vec<Link>> {
    let paths: HashMap<_, _> = review
        .files
        .iter()
        .enumerate()
        .map(|(i, f)| (f.path.as_str(), i))
        .collect();
    let mut links = Vec::new();
    let mut specs = BTreeSet::new();
    let mut tests = Vec::new();
    for (id, f) in review.files.iter().enumerate() {
        if locale(&f.path).is_some() && f.old_path == f.path {
            specs.insert(format!("{}:{}", review.head, f.path));
            specs.insert(format!("{}:{}", review.merge, f.path));
        }
        if let Some((owner, name)) = [".spec.", ".test."].iter().find_map(|marker| {
            let (stem, ext) = f.path.rsplit_once(marker)?;
            let target = paths.get(format!("{stem}.{ext}").as_str())?;
            let name = stem.rsplit('/').next()?;
            Some((*target, name))
        }) {
            let spec = if f.status.starts_with('D') {
                format!("{}:{}", review.merge, f.old_path)
            } else {
                format!("{}:{}", review.head, f.path)
            };
            specs.insert(spec.clone());
            tests.push((id, owner, name, spec));
        }
        // A pure, single-module barrel edit. Mixed changes or multiple plausible
        // targets need judgment and stay in the file-explanation request.
        let changes: Vec<_> = f
            .patch
            .lines()
            .filter(|l| !l.starts_with("+++") && !l.starts_with("---"))
            .filter_map(|l| l.strip_prefix(['+', '-']))
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if !changes.is_empty()
            && changes
                .iter()
                .all(|l| l.starts_with("export ") && l.contains(" from "))
        {
            let names: Option<BTreeSet<_>> = changes
                .iter()
                .map(|l| {
                    let spec = l
                        .rsplit_once(" from ")?
                        .1
                        .trim_end_matches(';')
                        .trim_matches(['\'', '"']);
                    spec.strip_prefix("./")
                        .filter(|s| !s.contains('/') && !s.is_empty())
                })
                .collect();
            if let Some(names) = names.filter(|s| s.len() == 1) {
                let name = *names.first().unwrap();
                let prefix = f
                    .path
                    .rsplit_once('/')
                    .map_or(String::new(), |(dir, _)| format!("{dir}/"));
                let targets: Vec<_> = ["ts", "tsx", "js", "jsx"]
                    .iter()
                    .filter_map(|ext| paths.get(format!("{prefix}{name}.{ext}").as_str()))
                    .collect();
                if let [target] = targets.as_slice() {
                    links.push(Link {
                        file: id,
                        owner: **target,
                        why: format!("Changes the public re-export of {name} for this behavior."),
                    });
                }
            }
        }
    }
    let blobs = pinned_sources::read(&repo.root, specs)?;
    for (file, owner, name, spec) in tests {
        if blobs.get(&spec).is_some_and(|s| {
            crate::backend::trace::imports_sibling(&review.files[file].path, s, name)
        }) {
            links.push(Link {
                file,
                owner,
                why: format!("Changes the colocated tests that import {name}."),
            });
        }
    }
    let mut representatives = BTreeMap::new();
    for (id, f) in review.files.iter().enumerate() {
        let Some(group) = locale(&f.path) else {
            continue;
        };
        let read = |revision: &str| {
            blobs
                .get(&format!("{revision}:{}", f.path))
                .and_then(|s| keys(s))
        };
        let (Some(before), Some(after)) = (read(&review.merge), read(&review.head)) else {
            continue;
        };
        let changed: BTreeSet<_> = before
            .keys()
            .chain(after.keys())
            .filter(|k| before.get(*k) != after.get(*k))
            .map(|k| (k.clone(), before.contains_key(k), after.contains_key(k)))
            .collect();
        if changed.is_empty() {
            continue;
        }
        let sample = changed
            .iter()
            .take(3)
            .map(|(s, _, _)| s.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let count = changed.len();
        let owner = *representatives.entry((group, changed)).or_insert(id);
        if owner != id {
            links.push(Link {
                file: id,
                owner,
                why: format!(
                    "Localizes the same {count} changed message keys ({sample}) as {}.",
                    review.files[owner].path
                ),
            });
        }
    }
    let children: HashSet<_> = links.iter().map(|l| l.file).collect();
    let mut counts = HashMap::new();
    for l in &links {
        *counts.entry(l.file).or_insert(0usize) += 1;
    }
    links.retain(|l| counts[&l.file] == 1 && !children.contains(&l.owner));
    Ok(links)
}

#[cfg(test)]
#[test]
fn only_evidenced_support_inherits_a_representative() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Clone {
        root: tmp.path().into(),
        cancel: None,
    };
    repo.git(&["init", "-q"]).unwrap();
    let write = |p: &str, s: &str| {
        let path = repo.root.join(p);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, s).unwrap();
    };
    let commit = || {
        repo.git(&["add", "-A"]).unwrap();
        repo.git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "fixture",
        ])
        .unwrap();
        repo.resolve("HEAD").unwrap()
    };
    for lang in ["de", "it", "pl"] {
        write(&format!("locales/{lang}/messages.json"), "{}");
    }
    write("save.ts", "export const save = () => false;");
    let test = |value| {
        format!(
            "import {{save}} from './save';\n{}expect(save()).toBe({value});\n",
            "// unchanged\n".repeat(10)
        )
    };
    write("save.spec.ts", &test(false));
    let merge = commit();
    write("save.spec.ts", &test(true));
    write("save.ts", "export const save = () => true;");
    write("index.ts", "export {save} from './save';\n");
    write(
        "mixed.ts",
        "export {save} from './save';\nexport {u} from './other/u';\n",
    );
    for (lang, keys) in [
        ("de", r#"{"saved":"Ja"}"#),
        ("it", r#"{"saved":"Si"}"#),
        ("pl", r#"{"other":"Nowy"}"#),
    ] {
        write(&format!("locales/{lang}/messages.json"), keys);
    }
    let head = commit();
    let files =
        crate::backend::comparison_patches(&merge, &head, |a| repo.git(a), |_, _, _| {}).unwrap();
    let review = Review {
        head,
        merge,
        files,
        scope: "fixture".into(),
    };
    let inferred: BTreeMap<_, _> = links(&repo, &review)
        .unwrap()
        .into_iter()
        .map(|l| {
            (
                review.files[l.file].path.as_str(),
                review.files[l.owner].path.as_str(),
            )
        })
        .collect();
    assert_eq!(
        inferred,
        BTreeMap::from([
            ("save.spec.ts", "save.ts"),
            ("index.ts", "save.ts"),
            ("locales/it/messages.json", "locales/de/messages.json")
        ])
    );
}
