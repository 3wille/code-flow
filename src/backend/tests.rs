use super::*;
use serde_json::json;
use tempfile::TempDir;

/// Install a local Node RPC double in an isolated PATH, including Pi's npm
/// entry point on Windows. No user configuration or model is involved.
pub(super) fn install_test_pi(bin: &Path, contents: &str) {
    fs::create_dir_all(bin).unwrap();
    #[cfg(unix)]
    let script = bin.join("pi");
    #[cfg(windows)]
    let script = {
        let package = bin.join("node_modules/@earendil-works/pi-coding-agent");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("package.json"), r#"{"bin":{"pi":"pi.cjs"}}"#).unwrap();
        fs::write(bin.join("pi.cmd"), "@exit /b 1\r\n").unwrap();
        package.join("pi.cjs")
    };
    fs::write(&script, contents.replace("\r\n", "\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(script, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// All Git operations use disposable directories and local-only repositories.
struct Fixture {
    temp: TempDir,
    source: PathBuf,
    remote: PathBuf,
    clone: PathBuf,
    initial: String,
}

fn git(root: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    #[cfg(windows)]
    hide_console(&mut command);
    for (name, _) in env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let result = command
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "git {args:?} in {} ({}): {}{}",
        root.display(),
        result.status,
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8_lossy(&result.stdout).trim_end().into()
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let clone = temp.path().join("dedicated-review");
        let remote = temp.path().join("remote.git");
        git(
            temp.path(),
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        fs::write(source.join("base"), "initial\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-qm", "Initial"]);
        let initial = git(&source, &["rev-parse", "HEAD"]);
        git(
            temp.path(),
            &[
                "clone",
                "-q",
                "--bare",
                source.to_str().unwrap(),
                remote.to_str().unwrap(),
            ],
        );
        git(
            &source,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(
            temp.path(),
            &[
                "clone",
                "-q",
                remote.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        Self {
            temp,
            source,
            remote,
            clone,
            initial,
        }
    }
    fn commit(&self, message: &str) -> String {
        git(&self.source, &["add", "--all"]);
        git(&self.source, &["commit", "-qm", message]);
        git(&self.source, &["rev-parse", "HEAD"])
    }
}

#[test]
fn a_failed_middle_diagram_preserves_complete_diff_and_resumes_only_missing_work() {
    const CHILD: &str = "CODE_FLOW_RESUME_TEST_CHILD";
    if let Some(root) = env::var_os(CHILD) {
        let root = PathBuf::from(root);
        let repo = Clone::open(&root, None).unwrap();
        let (head, merge) = (
            repo.resolve("HEAD").unwrap(),
            repo.resolve("HEAD^").unwrap(),
        );
        let review = Review {
            base: merge.clone(),
            files: comparison_patches(&merge, &head, |a| repo.git(a), |_, _, _| {}).unwrap(),
            head,
            merge,
            scope: "test".into(),
        };
        let state = PathBuf::from(env::var_os("XDG_STATE_HOME").unwrap());
        let snapshots = std::cell::RefCell::new(Vec::new());
        let fallback = std::cell::RefCell::new(None);
        let generate = || {
            authored::generate(
                &root,
                &review,
                &AtomicBool::new(false),
                &|p| {
                    if let authored::Progress::Fallback(bytes, _) = p {
                        crate::canvas::Canvas::validate_review(bytes, &review).unwrap();
                        fallback.replace(Some(serde_json::from_slice::<Value>(bytes).unwrap()));
                    } else if let authored::Progress::Ready(bytes, _, _) = p {
                        crate::canvas::Canvas::validate_review(bytes, &review).unwrap(); // every patch, exactly once
                        snapshots
                            .borrow_mut()
                            .push(serde_json::from_slice::<Value>(bytes).unwrap());
                    }
                },
                &pi::Selection::default(),
                authored::Mode::Diagrams,
            )
        };
        fs::write(state.join("fail-all"), []).unwrap();
        assert!(generate().unwrap_err().contains("0/3 diagrams ready"));
        let overview = fallback.take().unwrap();
        assert_eq!(overview["flows"].as_array().unwrap().len(), 3);
        assert!(overview["flows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f.get("graph").is_none()));
        assert!(snapshots.borrow().is_empty());
        fs::remove_file(state.join("fail-all")).unwrap();
        assert!(generate().unwrap_err().contains("2/3 diagrams ready"));
        let saved = snapshots.take();
        assert_eq!(saved.first().unwrap()["flows"][0]["title"], "Accept");
        assert_eq!(saved.last().unwrap()["flows"][1]["title"], "Finish");
        fs::write(state.join("retry"), []).unwrap();
        fs::write(state.join("requests"), []).unwrap();
        let finished = generate().unwrap();
        let bundle: Value = serde_json::from_slice(&finished).unwrap();
        for i in [0, 1] {
            // Stable slot, source anchors and links; no renumbering approvals.
            assert_eq!(
                bundle["flows"][i]["graph"],
                saved.last().unwrap()["flows"][i]["graph"]
            );
            assert_eq!(
                snapshots.borrow()[0]["flows"][i]["graph"],
                bundle["flows"][i]["graph"]
            );
        }
        assert_eq!(bundle["flows"][2]["title"], "Change");
        assert_eq!(generate().unwrap(), finished);
        assert_eq!(
            fs::read_to_string(state.join("requests")).unwrap(),
            "explain:1\n"
        );
        return;
    }
    let fixture = Fixture::new();
    for file in ["a.ts", "b.ts", "c.ts"] {
        fs::write(
            fixture.source.join(file),
            "export function run() {\n  return 1;\n}\n",
        )
        .unwrap();
    }
    fixture.commit("Three independent behaviors");
    let bin = fixture.temp.path().join("bin");
    install_test_pi(&bin, include_str!("../../tests/fixtures/trace-pi.cjs"));
    let path = env::join_paths(
        std::iter::once(bin).chain(env::split_paths(&env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = Command::new(env::current_exe().unwrap()).args(["--exact",
        "backend::tests::a_failed_middle_diagram_preserves_complete_diff_and_resumes_only_missing_work","--nocapture"])
        .env(CHILD,&fixture.source).env("PATH",path).env("HOME",fixture.temp.path())
        .env("XDG_STATE_HOME",fixture.temp.path()).env("PI_CODING_AGENT_DIR",fixture.temp.path().join("settings")).output().unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn branch_comparison_preserves_literal_paths_renames_and_file_commits() {
    let f = Fixture::new();
    git(&f.source, &["switch", "-qc", "topic"]);
    let name = if cfg!(windows) {
        "literal[abc] with space.txt"
    } else {
        "literal[abc] with space\nline.txt"
    };
    let special = if cfg!(windows) {
        "[special]"
    } else {
        ":[special]"
    };
    fs::rename(f.source.join("base"), f.source.join(name)).unwrap();
    let touch = f.commit("Rename to unusual path");
    fs::write(f.source.join(special), b"\0\x01\x02").unwrap();
    let head = f.commit("Add binary with literal pathspec");
    git(&f.source, &["push", "-q", "origin", "topic"]);
    let (_, default) = branches(&f.clone, true).unwrap();
    assert_eq!(default, "origin/main");
    let review = build(
        &f.clone,
        "origin/topic",
        "origin/main",
        None,
        &AtomicBool::new(false),
        |_, _, _| {},
    )
    .unwrap();
    assert_eq!(review.merge, f.initial);
    assert_eq!(review.head, head);
    assert_eq!(review.files.len(), 2);
    let rename = review.files.iter().find(|x| x.path == name).unwrap();
    assert_eq!(rename.old_path, "base");
    assert!(rename.status.starts_with('R'));
    assert!(rename.patch.contains("rename from base"));
    assert_eq!(rename.file_commit.as_deref(), Some(touch.as_str()));
    let binary = review.files.iter().find(|x| x.path == special).unwrap();
    assert!(binary.patch.contains("Binary files"));
    assert_eq!(git(&f.clone, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&f.clone, &["branch", "--show-current"]), "");
    assert_eq!(git(&f.source, &["branch", "--show-current"]), "topic");
    git(&f.clone, &["checkout", "--detach", &f.initial]);
    let replay = historical_patches(
        &f.clone,
        &review.merge,
        &review.head,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(replay.len(), review.files.len());
    for (old, original) in replay.iter().zip(&review.files) {
        assert_eq!(old.path, original.path);
        assert_eq!(old.patch, original.patch);
        assert_eq!(old.file_commit, original.file_commit);
    }
    assert_eq!(git(&f.clone, &["rev-parse", "HEAD"]), f.initial);
}

#[test]
fn unsafe_checkouts_invalid_refs_dirty_files_and_busy_operations_are_refused() {
    let f = Fixture::new();
    let repo = Clone::open(&f.clone, None).unwrap();
    for name in ["", "--option", "\0", "no-such-ref"] {
        assert!(repo.resolve(name).is_err());
    }
    fs::write(f.clone.join("untracked"), "user change").unwrap();
    assert!(build(
        &f.clone,
        "main",
        "main",
        None,
        &AtomicBool::new(false),
        |_, _, _| {}
    )
    .unwrap_err()
    .contains("local changes"));
    fs::remove_file(f.clone.join("untracked")).unwrap();
    fs::create_dir(f.clone.join(".git/rebase-merge")).unwrap();
    assert!(repo.clean().unwrap_err().contains("rebase-merge"));
    fs::remove_dir(f.clone.join(".git/rebase-merge")).unwrap();
    let tree = f.temp.path().join("linked");
    git(
        &f.clone,
        &[
            "worktree",
            "add",
            "--detach",
            tree.to_str().unwrap(),
            "HEAD",
        ],
    );
    assert!(Clone::open(&tree, None)
        .err()
        .unwrap()
        .contains("separate clone"));
    fs::create_dir(f.clone.join("sub")).unwrap();
    assert!(Clone::open(&f.clone.join("sub"), None)
        .err()
        .unwrap()
        .contains("root"));
    let _chat_lock = repo.review_lock(false).unwrap();
    assert!(repo
        .review_lock(true)
        .unwrap_err()
        .contains("another Code Flow"));
    let cancel = AtomicBool::new(true);
    assert!(build(&f.clone, "main", "main", None, &cancel, |_, _, _| {})
        .unwrap_err()
        .contains("cancelled"));
}

#[test]
fn pinned_review_includes_every_changed_file_and_its_complete_git_patch() {
    let f = Fixture::new();
    let original = (0..60).map(|i| format!("line {i}\n")).collect::<String>();
    fs::write(f.source.join("modified"), &original).unwrap();
    fs::write(f.source.join("before"), "rename this file\n").unwrap();
    let base = f.commit("Comparison base");
    fs::write(
        f.source.join("modified"),
        original
            .replace("line 2\n", "first replacement\n")
            .replace("line 55\n", "second replacement\n"),
    )
    .unwrap();
    fs::rename(f.source.join("before"), f.source.join("after")).unwrap();
    fs::remove_file(f.source.join("base")).unwrap();
    fs::write(f.source.join("added"), "new file\n").unwrap();
    fs::write(f.source.join("binary"), [0, 1, 2, 255]).unwrap();
    let head = f.commit("PR changes");
    let files = comparison_patches(
        &base,
        &head,
        |args| run(&f.source, "git", args, None),
        |_, _, _| {},
    )
    .unwrap();
    let mut actual: Vec<_> = files
        .iter()
        .map(|file| (file.status.as_str(), file.path.as_str()))
        .collect();
    actual.sort_unstable();
    assert_eq!(
        actual,
        [
            ("A", "added"),
            ("A", "binary"),
            ("D", "base"),
            ("M", "modified"),
            ("R100", "after")
        ]
    );
    let full = run(
        &f.source,
        "git",
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--find-renames",
            "--unified=3",
            &base,
            &head,
            "--",
        ],
        None,
    )
    .unwrap();
    assert_eq!(
        files
            .iter()
            .map(|file| file.patch.as_str())
            .collect::<String>()
            .as_bytes(),
        full
    );
}

#[test]
fn pull_request_uses_pinned_base_even_when_clone_is_stale_and_branch_moves() {
    let f = Fixture::new();
    fs::write(f.source.join("shared"), "new base change").unwrap();
    let pinned = f.commit("Base change missing from stale clone");
    git(&f.source, &["push", "-q", "origin", "main"]);
    git(&f.source, &["switch", "-qc", "feature"]);
    fs::write(f.source.join("pr-file"), "only PR change").unwrap();
    let head = f.commit("Feature only");
    git(
        &f.source,
        &["push", "-q", "origin", "HEAD:refs/pull/7/head"],
    );
    // Before the GUI fetches, the named base moves onto the PR commit itself.
    git(&f.remote, &["update-ref", "refs/heads/main", &head]);
    assert_eq!(git(&f.clone, &["rev-parse", "origin/main"]), f.initial);
    let repo = Clone::open(&f.clone, None).unwrap();
    let metadata = json!({"number":7,"baseRefName":"main","headRefOid":head});
    let github = json!({"baseRefName":"main","baseRefOid":pinned,"headRefOid":head});
    let (selected, base, _) = pr_snapshot(&repo, 7, &metadata, &github, |_| {}).unwrap();
    assert_eq!(base, pinned);
    assert_eq!(selected, head);
    let review = build(
        &f.clone,
        &selected,
        &base,
        None,
        &AtomicBool::new(false),
        |_, _, _| {},
    )
    .unwrap();
    assert_eq!(
        review
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        ["pr-file"]
    );
    let mut retargeted = github.clone();
    retargeted["baseRefName"] = json!("release");
    assert!(pr_snapshot(&repo, 7, &metadata, &retargeted, |_| {})
        .unwrap_err()
        .contains("PR changed"));
    let mut changed = github;
    changed["headRefOid"] = json!(f.initial);
    assert!(pr_snapshot(&repo, 7, &metadata, &changed, |_| {})
        .unwrap_err()
        .contains("PR changed"));
}

#[test]
fn overview_text_is_bounded_and_checks_preserve_unknowns() {
    assert_eq!(
        checks_summary(
            &json!([{"status":"IN_PROGRESS"},{"state":"unexpected"},{"conclusion":"SKIPPED"},{"conclusion":"CANCELLED"},{"conclusion":"SUCCESS"}])
        ),
        "Checks: 1 failed · 1 pending · 1 skipped · 1 unknown"
    );
    assert_eq!(checks_summary(&json!([])), "Checks: none reported");
    assert_eq!(purpose_excerpt("<!-- generated -->\r\n \r\n## Purpose\n\nLink [label](https://example.invalid) and _text_"),"Link label and text");
    assert!(purpose_excerpt(&"example ".repeat(65)).chars().count() <= 360);
}

#[test]
fn default_state_stays_in_place_and_pr_numbers_are_isolated_across_custom_repositories() {
    let base = PathBuf::from("/tmp/code-flow-state");
    assert_eq!(
        repository_state_dir(base.clone(), "plancraft/plancraft"),
        base
    );
    let first = repository_state_dir(base.clone(), "team/first");
    let second = repository_state_dir(base.clone(), "team/second");
    assert!(first.starts_with(base.join("repos")));
    assert_ne!(first, second);
    assert_eq!(first, repository_state_dir(base, "team/first"));
}

#[cfg(unix)]
#[test]
fn zed_receives_absolute_source_coordinates_and_reports_launch_errors_to_the_window() {
    if let Some(root) = env::var_os("CODE_FLOW_ZED_TEST_CHILD") {
        let root = PathBuf::from(root);
        open_in_zed(&root, "open me.rs", Some(0), Some(7)).unwrap();
        let msg = open_in_zed(&root, "failure", None, None).unwrap_err();
        assert!(msg.contains("first diagnostic"));
        assert!(msg.contains("9"));
        let msg = open_in_zed(&root, "../outside", None, None).unwrap_err();
        assert!(msg.contains("not available"));
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("checkout");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("open me.rs"), "").unwrap();
    fs::write(root.join("failure"), "").unwrap();
    fs::write(temp.path().join("outside"), "").unwrap();
    let fake = temp.path().join("zed");
    fs::write(
        &fake,
        r#"#!/bin/sh
case "$2" in
    "$1/open me.rs:1:7") exit 0 ;;
    "$1/failure") echo "first diagnostic" >&2; exit 9 ;;
    *) exit 8 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let path = env::join_paths(
        std::iter::once(temp.path().to_path_buf())
            .chain(env::split_paths(&env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output=Command::new(env::current_exe().unwrap()).args(["--exact","backend::tests::zed_receives_absolute_source_coordinates_and_reports_launch_errors_to_the_window","--nocapture"])
        .env("CODE_FLOW_ZED_TEST_CHILD",root).env("PATH",path).output().unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
