#![cfg(feature = "experimental")]

use std::fs;

use serde_json::{Value, json};
use tempfile::TempDir;
use tracejit_core::{ExecuteRequest, ExecuteResult, REPO_CI_COMPLIANCE, RUST_WORKSPACE_PREFLIGHT};
use tracejit_vm::check::{CheckStatus, check_workspace};
use tracejit_vm::run_fast;

fn write(root: &std::path::Path, path: &str, contents: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn workspace() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "Cargo.toml",
        r#"
[workspace]
members = ["crates/*"]
exclude = ["crates/excluded"]
[workspace.package]
version = "1.2.3"
license = "MIT"
[workspace.dependencies]
serde = "1"
"#,
    );
    write(
        root.path(),
        "crates/app/Cargo.toml",
        r#"
[package]
name = "app"
version.workspace = true
license.workspace = true
[dependencies]
serde.workspace = true
utils = { path = "../utils" }
"#,
    );
    write(
        root.path(),
        "crates/utils/Cargo.toml",
        r#"
[package]
name = "utils"
version.workspace = true
license = "MIT"
"#,
    );
    write(
        root.path(),
        "crates/excluded/Cargo.toml",
        "[package]\nname='excluded'\nversion='9.0.0'\n",
    );
    write(
        root.path(),
        "Cargo.lock",
        r#"
version = 4
[[package]]
name = "app"
version = "1.2.3"
dependencies = ["serde", "utils"]
[[package]]
name = "utils"
version = "1.2.3"
[[package]]
name = "serde"
version = "1.0.228"
source = "registry+https://github.com/rust-lang/crates.io-index"
"#,
    );
    root
}

fn run(root: &std::path::Path, skill: &str, params: Value) -> ExecuteResult {
    run_fast(&ExecuteRequest {
        skill_id: skill.into(),
        workspace_root: root.display().to_string(),
        params,
    })
}

fn fast_report(result: ExecuteResult) -> Value {
    match result {
        ExecuteResult::FastResult { result, .. } => result,
        other => panic!("expected fast_result, got {other:?}"),
    }
}

#[test]
fn supports_workspace_inheritance_globs_excludes_and_local_lock_packages() {
    let root = workspace();
    let report = fast_report(run(
        root.path(),
        RUST_WORKSPACE_PREFLIGHT,
        json!({"require_lockfile": true}),
    ));
    assert_eq!(report["workspace"]["member_count"], 2);
    assert!(
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|check| check["id"] != "clean_worktree")
            .all(|check| check["status"] == "pass")
    );
    assert!(
        report["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|member| member["workspace_inherited_version"] == true)
    );
    assert!(
        report["dependencies"]["registry_lock_packages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|package| package["name"] == "serde")
    );
}

#[test]
fn supports_member_example_targets() {
    let root = workspace();
    write(
        root.path(),
        "crates/app/Cargo.toml",
        r#"
[package]
name = "app"
version.workspace = true
license.workspace = true
[dependencies]
serde.workspace = true
utils = { path = "../utils" }

[[example]]
name = "demo"
path = "examples/demo.rs"
"#,
    );

    let report = fast_report(run(root.path(), RUST_WORKSPACE_PREFLIGHT, json!({})));
    assert_eq!(report["workspace"]["member_count"], 2);
}

#[test]
fn business_failures_are_fast_results_not_deopts() {
    let root = workspace();
    write(
        root.path(),
        "crates/utils/Cargo.toml",
        "[package]\nname='utils'\nversion='0.1.0'\n",
    );
    fs::remove_file(root.path().join("Cargo.lock")).unwrap();
    let report = fast_report(run(
        root.path(),
        RUST_WORKSPACE_PREFLIGHT,
        json!({"require_lockfile": true}),
    ));
    assert_eq!(report["release_ready"], false);
    for expected in [
        "member_metadata",
        "consistent_versions",
        "consistent_licenses",
        "lockfile_present",
    ] {
        assert!(
            report["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|check| check["id"] == expected && check["status"] == "fail")
        );
    }
}

#[test]
fn malformed_or_non_workspace_manifest_deopts_without_a_report() {
    let root = tempfile::tempdir().unwrap();
    assert!(matches!(
        run(root.path(), RUST_WORKSPACE_PREFLIGHT, json!({})),
        ExecuteResult::FallbackRequired { .. }
    ));
    write(root.path(), "Cargo.toml", "not [valid");
    let ExecuteResult::FallbackRequired { reason, .. } =
        run(root.path(), RUST_WORKSPACE_PREFLIGHT, json!({}))
    else {
        panic!("expected fallback")
    };
    assert!(reason.diagnostic.contains("cannot be parsed"));
}

#[test]
fn late_unsupported_dependency_deopts_after_reading_members() {
    let root = workspace();
    write(
        root.path(),
        "crates/app/Cargo.toml",
        r#"
[package]
name = "app"
version.workspace = true
license.workspace = true
[dependencies]
bad = { workspace = true, path = "../utils" }
"#,
    );
    let ExecuteResult::FallbackRequired {
        completed_steps,
        reason,
        ..
    } = run(root.path(), RUST_WORKSPACE_PREFLIGHT, json!({}))
    else {
        panic!("expected fallback")
    };
    assert_eq!(reason.guard_id, "cargo.semantics");
    assert_eq!(completed_steps.len(), 1);
}

#[test]
fn invalid_parameters_and_missing_ci_are_classified_separately() {
    let root = workspace();
    assert!(matches!(
        run(
            root.path(),
            RUST_WORKSPACE_PREFLIGHT,
            json!({"require_lockfile": "yes"})
        ),
        ExecuteResult::InvalidParams { .. }
    ));
    assert!(matches!(
        run(
            root.path(),
            REPO_CI_COMPLIANCE,
            json!({"required_workflows": [], "required_triggers": [], "rules": []})
        ),
        ExecuteResult::FallbackRequired { .. }
    ));
}

#[test]
fn ci_detects_workflow_failures_and_parses_yaml_1_1_boolean_on() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        ".github/workflows/ci.yml",
        "on: [push, pull_request]\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: cargo test\n",
    );
    write(
        root.path(),
        ".github/workflows/release.yaml",
        "on:\n  workflow_dispatch:\njobs:\n  release:\n    runs-on: ubuntu-latest\n",
    );
    let report = fast_report(run(
        root.path(),
        REPO_CI_COMPLIANCE,
        json!({
            "required_workflows": ["ci.yml"],
            "required_triggers": ["push", "pull_request"],
            "rules": [{"id": "test_command", "file": ".github/workflows/ci.yml", "contains": ["cargo test"]}]
        }),
    ));
    assert_eq!(report["workflow_count"], 2);
    assert_eq!(report["compliant"], false);
    assert!(
        report["workflows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|workflow| workflow["triggers"]
                .as_array()
                .unwrap()
                .contains(&json!("workflow_dispatch")))
    );
}

#[test]
fn ci_can_return_a_compliant_fast_result() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        ".github/workflows/ci.yml",
        "on:\n  push:\n  pull_request:\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: cargo test\n",
    );
    let report = fast_report(run(
        root.path(),
        REPO_CI_COMPLIANCE,
        json!({"required_workflows": ["ci.yml"], "required_triggers": ["push", "pull_request"], "rules": []}),
    ));
    assert_eq!(report["compliant"], true);
}

#[test]
fn root_package_workspace_is_supported() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "Cargo.toml",
        "[workspace]\nmembers=['.']\n[package]\nname='root'\nversion='1.0.0'\nlicense='MIT'\n",
    );
    write(
        root.path(),
        "Cargo.lock",
        "version = 4\n[[package]]\nname='root'\nversion='1.0.0'\n",
    );
    let report = fast_report(run(root.path(), RUST_WORKSPACE_PREFLIGHT, json!({})));
    assert_eq!(report["workspace"]["member_count"], 1);
}

#[test]
fn implicit_root_package_without_license_fails_spdx_metadata_check() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "src/lib.rs", "");
    for exclude in ["", "exclude = ['.']\n"] {
        write(
            root.path(),
            "Cargo.toml",
            &format!(
                "[workspace]\nmembers = []\n{exclude}[package]\nname = 'root'\nversion = '1.0.0'\n"
            ),
        );
        let report =
            check_workspace(root.path(), None, Some(&["license.spdx_metadata".into()])).unwrap();
        assert_eq!(report.results.len(), 1);
        let check = &report.results[0];
        assert_eq!(check.id, "license.spdx_metadata");
        assert!(!check.passed, "{exclude:?}");
        assert!(
            check
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.contains("root has license"))
        );
    }
}

#[test]
fn unresolved_workspace_member_patterns_deopt() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "crates/a/Cargo.toml",
        "[package]\nname = 'a'\nversion = '1.0.0'\nlicense = 'MIT'\n",
    );
    write(root.path(), "crates/a/src/lib.rs", "");
    for pattern in ["crates/missing", "crates/missing-*"] {
        write(
            root.path(),
            "Cargo.toml",
            &format!("[workspace]\nmembers = [\"crates/a\", \"{pattern}\"]\n"),
        );
        let result = run(root.path(), RUST_WORKSPACE_PREFLIGHT, json!({}));
        let ExecuteResult::FallbackRequired { reason, .. } = result else {
            panic!("expected fallback for {pattern:?}, got {result:?}");
        };
        assert_eq!(reason.guard_id, "cargo.workspace");
        assert!(reason.diagnostic.contains(pattern));

        let report = check_workspace(root.path(), None, Some(&["cargo.preflight".into()]))
            .expect("workspace input errors should be represented in the report");
        assert_eq!(report.status, CheckStatus::Error);
        assert!(
            report.results.iter().any(|result| {
                result.id == "cargo.preflight"
                    && result.status == CheckStatus::Error
                    && result
                        .diagnostics
                        .iter()
                        .any(|diagnostic| diagnostic.contains(pattern))
            }),
            "{report:?}"
        );
    }
}

#[test]
fn empty_virtual_workspace_deopts() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "Cargo.toml", "[workspace]\nmembers = []\n");
    let ExecuteResult::FallbackRequired { reason, .. } =
        run(root.path(), RUST_WORKSPACE_PREFLIGHT, json!({}))
    else {
        panic!("expected fallback for an empty virtual workspace");
    };
    assert_eq!(reason.guard_id, "cargo.workspace");
    assert!(reason.diagnostic.contains("expands to no packages"));
}

#[test]
fn path_traversal_and_symlinked_workflow_are_not_read() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        ".github/workflows/ci.yml",
        "on: [push]\njobs:\n  test:\n    runs-on: ubuntu-latest\n",
    );
    write(root.path(), "outside.txt", "not a workspace file");
    let result = run(
        root.path(),
        REPO_CI_COMPLIANCE,
        json!({"required_workflows": [], "required_triggers": [], "rules": [{"id": "escape", "file": "../outside.txt", "contains": ["not"]}]}),
    );
    assert!(matches!(result, ExecuteResult::FallbackRequired { .. }));

    #[cfg(unix)]
    {
        fs::remove_file(root.path().join(".github/workflows/ci.yml")).unwrap();
        std::os::unix::fs::symlink(
            root.path().join("outside.txt"),
            root.path().join(".github/workflows/ci.yml"),
        )
        .unwrap();
        assert!(matches!(
            run(
                root.path(),
                REPO_CI_COMPLIANCE,
                json!({"required_workflows": [], "required_triggers": [], "rules": []})
            ),
            ExecuteResult::ExecutionError { code, .. } if code == "native_operator_failed"
        ));
    }
}
