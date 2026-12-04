//! Resolve a source location in the checked-out review using TypeScript.
use super::{pinned_sources::valid_oid, run, Clone, Result};
use serde::Deserialize;
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Deserialize)]
pub(crate) struct Definition {
    pub name: String,
    pub path: String,
    pub line: i32,
    pub column: i32,
    #[serde(skip)]
    pub source: String,
}

fn compiler() -> Option<PathBuf> {
    let path = env::var_os("CODE_FLOW_TYPESCRIPT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let windows = cfg!(windows).then(|| env::var_os("LOCALAPPDATA")).flatten();
            let shared = windows
                .map(|path| PathBuf::from(path).join("Code Flow"))
                .unwrap_or_else(|| {
                    env::var_os("XDG_DATA_HOME")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| super::home().join(".local/share"))
                        .join("code-flow")
                });
            shared.join("typescript/node_modules/typescript/lib/typescript.js")
        });
    path.canonicalize().ok().filter(|path| path.is_file())
}

pub(crate) fn lookup(
    root: &Path,
    head: &str,
    path: &str,
    line: usize,
    column: usize,
) -> Result<Option<Definition>> {
    if !valid_oid(head) {
        return Err("Open a pinned review before looking up a definition.".into());
    }
    let compiler = compiler().ok_or(
        "Install TypeScript for Code Flow to use Go to definition. See the project README.",
    )?;
    let repo = Clone::open(root, None)?;
    let _guard = repo.review_lock(false)?;
    if repo.resolve("HEAD")? != head {
        return Err(
            "The review checkout has changed. Refresh this review before opening a definition."
                .into(),
        );
    }
    repo.clean()?;
    resolve(&repo, &compiler, path, line, column)
}

fn resolve(
    repo: &Clone<'_>,
    compiler: &Path,
    path: &str,
    line: usize,
    column: usize,
) -> Result<Option<Definition>> {
    let files = repo.git(&["ls-files", "-z"])?;
    let tracked = |path: &str| {
        files
            .split(|&byte| byte == 0)
            .any(|file| file == path.as_bytes())
    };
    if !tracked(path) {
        return Ok(None);
    }
    let manifests: Vec<_> = files
        .split(|&byte| byte == 0)
        .filter_map(|file| std::str::from_utf8(file).ok())
        .filter(|file| *file == "package.json" || file.ends_with("/package.json"))
        .collect();
    let mut list = tempfile::NamedTempFile::new().map_err(|error| error.to_string())?;
    serde_json::to_writer(&mut list, &manifests).map_err(|error| error.to_string())?;
    list.flush().map_err(|error| error.to_string())?;
    let output = run(
        &repo.root,
        "node",
        &[
            "-e",
            include_str!("definition.js"),
            "--",
            &compiler.to_string_lossy(),
            &list.path().to_string_lossy(),
            path,
            &line.to_string(),
            &column.to_string(),
        ],
        None,
    )?;
    let result: Option<Definition> =
        serde_json::from_slice(&output).map_err(|error| error.to_string())?;
    let Some(mut found) = result.filter(|found| tracked(&found.path)) else {
        return Ok(None);
    };
    let target = repo
        .root
        .join(&found.path)
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if !target.starts_with(&repo.root)
        || !target.is_file()
        || target.metadata().map_err(|error| error.to_string())?.len() > 1024 * 1024
    {
        return Ok(None);
    }
    found.source = fs::read_to_string(target).map_err(|error| error.to_string())?;
    Ok(Some(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires Node and the Code Flow TypeScript compiler"]
    fn resolves_workspace_exports_without_installing_the_review_dependencies() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let repo = Clone {
            root: root.canonicalize().unwrap(),
            cancel: None,
        };
        repo.git(&["init", "-q"]).unwrap();
        fs::create_dir(root.join("shared")).unwrap();
        fs::write(
            root.join("shared/package.json"),
            r#"{"name":"@fixture/shared","exports":{"./format":"./index.ts"}}"#,
        )
        .unwrap();
        fs::write(
            root.join("shared/index.ts"),
            "export { money, formatter } from './format';\n",
        )
        .unwrap();
        fs::write(
            root.join("shared/format.ts"),
            "export function money(value: number) { return value; }\nexport const formatter = { money };\n",
        )
        .unwrap();
        fs::write(
            root.join("main.ts"),
            "import { money as localMoney, formatter } from '@fixture/shared/format';\nconst symbol = '🪙'; localMoney(1);\nformatter.money(2);\n",
        )
        .unwrap();
        repo.git(&["add", "."]).unwrap();
        let column = "const symbol = '🪙'; ".encode_utf16().count() + 1;
        let found = resolve(&repo, &compiler().unwrap(), "main.ts", 2, column)
            .unwrap()
            .unwrap();
        assert_eq!(
            (found.path.as_str(), found.line, found.column),
            ("shared/format.ts", 1, 17)
        );
        assert!(found.source.contains("export function money"));

        let member = resolve(&repo, &compiler().unwrap(), "main.ts", 3, 11)
            .unwrap()
            .unwrap();
        assert_eq!(
            (member.path.as_str(), member.name.as_str()),
            ("shared/format.ts", "money")
        );
    }
}
