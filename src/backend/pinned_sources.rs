//! Bounded, local-only Git blob reads for matching review operations.
use super::{review_root, run_with_input, Clone, Result};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io::{Seek, Write},
    path::Path,
    sync::Arc,
};

pub(crate) type Sources = HashMap<String, Arc<str>>;

pub(crate) fn valid_oid(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn load(specs: BTreeSet<String>) -> Result<Sources> {
    if specs.is_empty() {
        return Ok(HashMap::new());
    }
    let repo = Clone::open(&review_root(), None)?;
    read(&repo.root, specs)
}

fn batch<'a>(root: &Path, mode: &str, lines: impl Iterator<Item = &'a String>) -> Result<Vec<u8>> {
    let mut input = tempfile::tempfile().map_err(|e| e.to_string())?;
    for line in lines {
        writeln!(input, "{line}").map_err(|e| e.to_string())?;
    }
    input.rewind().map_err(|e| e.to_string())?;
    run_with_input(
        root,
        "git",
        &["--no-replace-objects", "cat-file", mode],
        None,
        Some(input.into()),
    )
}

pub(super) fn read(root: &Path, specs: BTreeSet<String>) -> Result<Sources> {
    // Bound the batch before requesting any contents. Unavailable source
    // simply leaves its box open on the next revision.
    const MAX_BLOB: usize = 1024 * 1024;
    const MAX_BATCH: usize = 32 * MAX_BLOB;
    let specs: Vec<_> = specs
        .into_iter()
        .filter(|s| {
            s.len() <= 8192
                && !s.chars().any(char::is_control)
                && s.split_once(':')
                    .is_some_and(|(oid, path)| valid_oid(oid) && !path.is_empty())
        })
        .take(2048)
        .collect();
    let check = batch(root, "--batch-check", specs.iter())?;
    let info = std::str::from_utf8(&check).map_err(|e| e.to_string())?;
    let mut selected = Vec::new();
    let mut objects = BTreeMap::new();
    let mut total = 0;
    for (spec, header) in specs.into_iter().zip(info.lines()) {
        let mut fields = header.split(' ');
        let oid = fields.next().unwrap_or_default();
        if !valid_oid(oid) || fields.next() != Some("blob") {
            continue;
        }
        let Some(size) = fields.next().and_then(|s| s.parse::<usize>().ok()) else {
            continue;
        };
        // Each requested path gets a line index even when two paths share
        // a blob. Count it here to bound the later indexing work as well.
        if size > MAX_BLOB || size > MAX_BATCH - total {
            continue;
        }
        total += size;
        objects.insert(oid.to_owned(), size);
        selected.push((spec, oid.to_owned()));
    }
    if objects.is_empty() {
        return Ok(HashMap::new());
    }
    let output = batch(root, "--batch", objects.keys())?;
    let mut bytes = output.as_slice();
    let mut contents = HashMap::new();
    for (oid, size) in objects {
        let header = format!("{oid} blob {size}\n");
        bytes = bytes
            .strip_prefix(header.as_bytes())
            .ok_or("Unexpected Git blob header")?;
        let (data, rest) = bytes.split_at_checked(size).ok_or("Incomplete Git blob")?;
        if let Ok(source) = std::str::from_utf8(data) {
            if !source.contains('\0') {
                contents.insert(oid, Arc::<str>::from(source));
            }
        }
        bytes = rest
            .strip_prefix(b"\n")
            .ok_or("Incomplete Git blob response")?;
    }
    Ok(selected
        .into_iter()
        .filter_map(|(spec, oid)| Some((spec, contents.get(&oid)?.clone())))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn batch_reads_immutable_text_and_skips_missing_binary_and_large_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Clone {
            root: dir.path().into(),
            cancel: None,
        };
        repo.git(&["init", "-q"]).unwrap();
        fs::write(dir.path().join("with space.ts"), "original\n").unwrap();
        fs::write(dir.path().join("binary"), b"abc\0def").unwrap();
        fs::write(dir.path().join("large"), vec![b'x'; 1024 * 1024 + 1]).unwrap();
        repo.git(&["add", "."]).unwrap();
        repo.git(&[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=a@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "fixture",
        ])
        .unwrap();
        let head = repo.resolve("HEAD").unwrap();
        fs::write(dir.path().join("with space.ts"), "new working copy\n").unwrap();
        let specs = [
            "with space.ts",
            "missing",
            "large",
            "binary",
            "with space.ts\ninjected",
        ];
        let result = read(
            dir.path(),
            specs.map(|path| format!("{head}:{path}")).into(),
        )
        .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(
            result[&format!("{head}:with space.ts")].as_ref(),
            "original\n"
        );
    }
}
