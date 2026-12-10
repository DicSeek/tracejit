use std::fs;
use std::path::Path;
use std::process::Command;

use tracejit_vm::check::{CheckError, CheckReport, check_ids, check_workspace, gate_check_group};

const FILE_POLICY: &str = "git.no_large_or_secret_files";
const LOCKFILE: &str = "cargo.lockfile";
const CONFIG: &str = ".tracejit.toml";
const LIMIT: u64 = 4 * 1024 * 1024;
const KEY_STUB: &str = concat!("-----BEGIN ", "OPENSSH PRIVATE KEY-----\nfixture stub\n");
const MANIFEST: &str = "[workspace]\n[package]\nname = 'fixture'\nversion = '0.1.0'\n";
const LOCK_TEXT: &str = "version = 4\n[[package]]\nname = 'fixture'\nversion = '0.1.0'\n";

fn git(root: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command
        .current_dir(root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join("nonexistent-gitconfig"))
        .env("GIT_ATTR_NOSYSTEM", "1")
        .args(args);
    for key in [
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        command.env_remove(key);
    }
    let output = command.output().unwrap();
    assert!(output.status.success(), "{command:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn repository() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "--template="]);
    root
}

fn write(root: &Path, path: &str, contents: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn sized_file(root: &Path, path: &str, bytes: u64) {
    fs::File::create(root.join(path))
        .unwrap()
        .set_len(bytes)
        .unwrap();
}

fn check(root: &Path, id: &str) -> CheckReport {
    let report = check_workspace(root, None, Some(&[id.into()])).unwrap();
    assert_eq!(report.checks_run, 1);
    assert_eq!(report.results[0].id, id);
    report
}

#[test]
fn scans_staged_paths_and_reports_only_path_and_reason() {
    let workspace = repository();
    let root = workspace.path();
    write(root, ".env.example", "DATABASE_URL=placeholder\n");
    write(root, "data.bin", [0xff, 0x00, 0xfe]);
    write(root, "benign.txt", "fixture\n");
    sized_file(root, "at-limit.bin", LIMIT);
    git(
        root,
        &[
            "add",
            "--",
            ".env.example",
            "data.bin",
            "benign.txt",
            "at-limit.bin",
        ],
    );
    write(root, "untracked", KEY_STUB);
    write(root, "submodule/.env", "EXAMPLE=placeholder\n");
    git(
        root,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            "160000,0000000000000000000000000000000000000001,submodule",
        ],
    );
    git(root, &["config", "filter.fixture.clean", "exit 1"]);
    git(root, &["config", "filter.fixture.required", "true"]);
    write(root, ".gitattributes", "benign.txt filter=fixture\n");
    write(root, "benign.txt", "changed worktree content\n");
    assert!(check(root, FILE_POLICY).passed());

    write(root, "key.txt", KEY_STUB);
    write(root, "nested/.env", "TOKEN=fixture placeholder\n");
    sized_file(root, "oversized.bin", LIMIT + 1);
    git(
        root,
        &["add", "--", "oversized.bin", "nested/.env", "key.txt"],
    );
    let report = check(root, FILE_POLICY);
    assert!(!report.passed());
    assert_eq!(
        report.results[0].diagnostics,
        [
            "\"key.txt\": private key header.",
            "\"nested/.env\": tracked .env file.",
            "\"oversized.bin\": file exceeds the 4 MiB limit.",
        ]
    );
    for rendered in [report.text(true), serde_json::to_string(&report).unwrap()] {
        assert!(!rendered.contains("PRIVATE KEY-----"));
        assert!(!rendered.contains("fixture stub"));
        assert!(!rendered.contains("TOKEN="));
    }

    // The staged stub remains in the index while its worktree contents change.
    write(root, "key.txt", "benign worktree contents\n");
    assert_eq!(
        check(root, FILE_POLICY).results[0].diagnostics,
        report.results[0].diagnostics[1..]
    );
}

#[test]
fn fails_on_missing_nonregular_and_staged_symbolic_links() {
    let workspace = repository();
    let root = workspace.path();
    for path in ["missing", "nonregular", "target"] {
        write(root, path, "fixture\n");
    }
    git(root, &["add", "--", "missing", "nonregular", "target"]);
    fs::remove_file(root.join("missing")).unwrap();
    fs::remove_file(root.join("nonregular")).unwrap();
    fs::create_dir(root.join("nonregular")).unwrap();

    // Git can check out symlinks as regular placeholders on Windows.
    write(root, "link", "target");
    let oid = git(root, &["hash-object", "-w", "--", "link"]);
    git(
        root,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("120000,{},link", oid.trim()),
        ],
    );
    let report = check(root, FILE_POLICY);
    assert!(!report.passed());
    assert_eq!(
        report.results[0].diagnostics,
        [
            "\"link\": tracked symbolic link is unsafe.",
            "\"missing\": tracked file is missing or nonregular.",
            "\"nonregular\": tracked file is missing or nonregular.",
        ]
    );
}

#[cfg(unix)]
#[test]
fn refuses_symlink_replacements_at_a_tracked_leaf_or_ancestor() {
    use std::os::unix::fs::symlink;

    let workspace = repository();
    let root = workspace.path();
    write(root, "leaf", "fixture\n");
    write(root, "parent/data", "fixture\n");
    git(root, &["add", "--", "leaf", "parent/data"]);
    fs::rename(root.join("leaf"), root.join("target")).unwrap();
    fs::rename(root.join("parent"), root.join("other")).unwrap();
    symlink("target", root.join("leaf")).unwrap();
    symlink("other", root.join("parent")).unwrap();
    assert_eq!(
        check(root, FILE_POLICY).results[0].diagnostics,
        [
            "\"leaf\": unsafe tracked path or symbolic link.",
            "\"parent/data\": unsafe tracked path or symbolic link.",
        ]
    );
}

#[test]
fn registers_the_check_for_standard_selection_and_disable() {
    assert!(check_ids().any(|id| id == FILE_POLICY));
    assert_eq!(gate_check_group(FILE_POLICY), None);
    let workspace = repository();
    let root = workspace.path();
    let disabled = check_ids()
        .filter(|&id| id != FILE_POLICY)
        .collect::<Vec<_>>();
    write(root, CONFIG, format!("[checks]\ndisable = {disabled:?}\n"));
    let report = check_workspace(root, None, None).unwrap();
    assert_eq!(report.checks_run, 1);
    assert_eq!(report.results[0].id, FILE_POLICY);
    write(
        root,
        CONFIG,
        format!("[checks]\ndisable = [{FILE_POLICY:?}]\n"),
    );
    assert!(matches!(
        check_workspace(root, None, Some(&[FILE_POLICY.into()])),
        Err(CheckError::InvalidSelection(message)) if message.contains("disabled")
    ));
}

#[test]
fn required_lockfile_must_be_staged_even_if_ignored() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    write(root, "Cargo.toml", MANIFEST);
    write(root, "Cargo.lock", LOCK_TEXT);
    assert!(check(root, LOCKFILE).passed());
    git(root, &["init", "--template="]);
    let diagnostic = "Cargo.lock must be tracked as a regular file in the Git index.";
    assert_eq!(check(root, LOCKFILE).results[0].diagnostics, [diagnostic]);
    git(root, &["add", "--", "Cargo.toml"]);
    write(root, ".gitignore", "/Cargo.lock\n");
    git(root, &["check-ignore", "--quiet", "--", "Cargo.lock"]);
    assert_eq!(check(root, LOCKFILE).results[0].diagnostics, [diagnostic]);
    git(
        root,
        &["add", "--force", "--intent-to-add", "--", "Cargo.lock"],
    );
    assert_eq!(check(root, LOCKFILE).results[0].diagnostics, [diagnostic]);

    write(root, CONFIG, "[cargo]\nrequire_lockfile = false\n");
    assert!(check(root, LOCKFILE).passed());
    fs::remove_file(root.join("Cargo.lock")).unwrap();
    assert!(check(root, LOCKFILE).passed());
    fs::remove_file(root.join(CONFIG)).unwrap();
    assert_eq!(
        check(root, LOCKFILE).results[0].diagnostics,
        ["Cargo.lock is required but missing."]
    );

    write(root, "Cargo.lock", LOCK_TEXT);
    git(root, &["add", "--force", "--", "Cargo.lock"]);
    assert!(check(root, LOCKFILE).passed());
    write(
        root,
        "Cargo.lock",
        LOCK_TEXT.replace("fixture", "extra-package"),
    );
    let report = check(root, LOCKFILE);
    assert!(!report.passed());
    assert!(
        report.results[0]
            .diagnostics
            .iter()
            .any(|reason| reason.contains("no matching workspace member"))
    );
}

#[test]
fn uses_the_linked_worktree_index_even_with_a_configured_index_override() {
    let workspace = repository();
    let root = workspace.path();
    write(root, "Cargo.toml", MANIFEST);
    git(root, &["add", "--", "Cargo.toml"]);
    git(
        root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-m",
            "fixture",
        ],
    );
    let linked_parent = tempfile::tempdir().unwrap();
    let linked = linked_parent.path().join("linked worktree");
    git(
        root,
        &["worktree", "add", "--detach", linked.to_str().unwrap()],
    );
    git(
        root,
        &["config", "gitoxide.core.indexFile", "nonexistent-index"],
    );
    write(root, "Cargo.lock", LOCK_TEXT);
    write(&linked, "Cargo.lock", LOCK_TEXT);
    git(root, &["add", "--", "Cargo.lock"]);
    assert!(check(root, LOCKFILE).passed());
    assert!(!check(&linked, LOCKFILE).passed());
    git(&linked, &["add", "--", "Cargo.lock"]);
    let report =
        check_workspace(&linked, None, Some(&[LOCKFILE.into(), FILE_POLICY.into()])).unwrap();
    assert!(report.passed());
    assert_eq!(report.checks_run, 2);
}
