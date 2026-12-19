use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};
use tracejit_vm::cargo::{PreflightOutcome, run};
use tracejit_vm::check::{CheckStatus, check_workspace};

fn write_package(root: &Path, path: &str, name: &str, sections: &str) {
    let directory = root.join(path);
    fs::create_dir_all(directory.join("src")).unwrap();
    fs::write(directory.join("src/lib.rs"), "").unwrap();
    fs::write(
        directory.join("Cargo.toml"),
        format!(
            "[package]\nname = '{name}'\nversion = '1.0.0'\nedition = '2024'\n\
             license = 'GPL-3.0-only'\n{sections}"
        ),
    )
    .unwrap();
}

fn cargo_metadata(root: &Path) -> Output {
    Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--offline",
            "--no-deps",
            "--format-version",
            "1",
        ])
        .current_dir(root)
        .output()
        .unwrap()
}

fn preflight(root: &Path) -> PreflightOutcome {
    let root = root.canonicalize().unwrap();
    run(
        &root,
        root.display().to_string(),
        &json!({"require_lockfile": false}),
    )
    .unwrap()
}

fn assert_matches_cargo(root: &Path, expected: &[&str]) -> Value {
    let output = cargo_metadata(root);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    let ids = metadata["workspace_members"].as_array().unwrap();
    let cargo_members = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|package| ids.contains(&package["id"]))
        .map(|package| package["name"].as_str().unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(cargo_members, expected.iter().copied().collect());

    let PreflightOutcome::Report { report, .. } = preflight(root) else {
        panic!("expected a report for {expected:?}");
    };
    let members = report["members"].as_array().unwrap();
    let report_members = members
        .iter()
        .map(|member| member["name"].as_str().unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(report_members, cargo_members);
    assert_eq!(members.len(), ids.len());
    report
}

#[test]
fn explicit_members_override_excludes_that_are_literal_path_prefixes() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    fs::write(
        root.join("Cargo.toml"),
        r#"
[workspace]
resolver = "3"
members = ["./crates/keep/", "crates/*", "groups/*/member", "recursive/**/member"]
exclude = ["crates", "groups/drop", "groups/[ab]"]
"#,
    )
    .unwrap();
    write_package(
        root,
        "crates/keep",
        "keep",
        "[dependencies]\nchild = { path = 'child' }\n",
    );
    write_package(root, "crates/keep/child", "child", "");
    fs::create_dir(root.join("crates/excluded-without-manifest")).unwrap();
    fs::write(root.join("crates/README.md"), "").unwrap();
    write_package(root, "groups/drop/member", "dropped", "");
    write_package(root, "groups/drop-more/member", "prefix_sibling", "");
    write_package(root, "groups/a/member", "kept_by_literal_exclude", "");
    write_package(root, "groups/a/deeper/member", "not_a_direct_match", "");
    write_package(root, "recursive/member", "recursive_zero", "");
    write_package(root, "recursive/deeper/member", "recursive_one", "");

    assert_matches_cargo(
        root,
        &[
            "keep",
            "child",
            "prefix_sibling",
            "kept_by_literal_exclude",
            "recursive_zero",
            "recursive_one",
        ],
    );
}

#[test]
fn workspace_members_include_the_transitive_path_dependency_closure() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("workspace");
    let absolute = serde_json::to_string(&root.join("lib/absolute")).unwrap();
    write_package(
        &root,
        ".",
        "root",
        &format!(
            r#"
[workspace]
members = ["crates/app"]
exclude = ["vendor"]
[workspace.dependencies]
inherited_alias = {{ path = "lib/inherited", package = "inherited" }}
unused = {{ path = "lib/unused" }}
[dependencies]
from_root = {{ path = "lib/from-root" }}
absolute = {{ path = {absolute} }}
excluded = {{ path = "vendor/nested/excluded" }}
outside = {{ path = "../outside" }}
"#
        ),
    );
    write_package(
        &root,
        "crates/app",
        "app",
        r#"
[dependencies]
inherited_alias = { workspace = true, optional = true }
[dev-dependencies]
child = { path = "../../lib/from-root/../child" }
[target.'cfg(any())'.build-dependencies]
target_dep = { path = "../../lib/target-dep" }
"#,
    );
    write_package(
        &root,
        "lib/from-root",
        "from_root",
        "[dependencies]\nchild = { path = '../child' }\n",
    );
    write_package(
        &root,
        "lib/child",
        "child",
        "[build-dependencies]\nleaf = { path = '../leaf' }\n",
    );
    for (path, package) in [
        ("lib/absolute", "absolute"),
        ("lib/inherited", "inherited"),
        ("lib/leaf", "leaf"),
        ("lib/target-dep", "target_dep"),
        ("lib/unused", "unused"),
    ] {
        write_package(&root, path, package, "");
    }
    write_package(
        &root,
        "vendor/nested/excluded",
        "excluded",
        "[dependencies]\nunused = { path = '../../../lib/unused' }\n",
    );
    write_package(fixture.path(), "outside", "outside", "");

    let report = assert_matches_cargo(
        &root,
        &[
            "root",
            "app",
            "from_root",
            "child",
            "absolute",
            "inherited",
            "leaf",
            "target_dep",
        ],
    );
    let external = report["dependencies"]["external"].as_array().unwrap();
    assert_eq!(external.len(), 2);
    assert_eq!(external[0]["evidence"]["status"], "present");
    assert_eq!(external[0]["package"], "excluded");
    assert_eq!(external[1]["evidence"]["status"], "outside_workspace");
    assert_eq!(external[1]["package"], "outside");
}

#[cfg(windows)]
#[test]
fn workspace_members_resolve_windows_short_paths_and_mixed_case() {
    use std::os::windows::process::CommandExt;
    use tracejit_vm::cargo::run_for_check;

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("Mixed Case Workspace");
    write_package(&root, "local", "local", "");
    write_package(fixture.path(), "outside", "outside", "");
    let canonical_root = root.canonicalize().unwrap();
    let outside = serde_json::to_string(&fixture.path().join("outside")).unwrap();

    let assert_members = |workspace_root: &Path, dependency_root: &Path| {
        let local = serde_json::to_string(&dependency_root.join("local")).unwrap();
        write_package(
            &root,
            ".",
            "root",
            &format!(
                "[workspace]\n[dependencies]\nlocal = {{ path = {local} }}\n\
                 outside = {{ path = {outside} }}\n"
            ),
        );
        let PreflightOutcome::Report { report, .. } = run_for_check(
            workspace_root,
            workspace_root.display().to_string(),
            &json!({"require_lockfile": false}),
        )
        .unwrap() else {
            panic!("expected a preflight report for {workspace_root:?}");
        };
        let members = report["members"]
            .as_array()
            .unwrap()
            .iter()
            .map(|member| member["name"].as_str().unwrap())
            .collect::<BTreeSet<_>>();
        assert_eq!(
            members,
            BTreeSet::from(["local", "root"]),
            "workspace root {workspace_root:?}, dependency root {dependency_root:?}"
        );
        let external = report["dependencies"]["external"].as_array().unwrap();
        assert_eq!(external.len(), 1);
        assert_eq!(external[0]["package"], "outside");
        assert_eq!(external[0]["evidence"]["status"], "outside_workspace");
    };

    let mixed_case_root = canonical_root.with_file_name("mIxEd cAsE wOrKsPaCe");
    assert_members(&canonical_root, &mixed_case_root);

    let output = Command::new("cmd.exe")
        .args(["/D", "/E:ON", "/U", "/C"])
        .raw_arg("for %I in (.) do @echo %~sI")
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let (stdout, remainder) = output.stdout.as_chunks::<2>();
    assert!(remainder.is_empty());
    let short_root = stdout
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .collect::<Vec<_>>();
    let short_root = String::from_utf16(&short_root).unwrap();
    let short_root = Path::new(short_root.trim_end_matches(['\r', '\n']));
    assert_eq!(short_root.canonicalize().unwrap(), canonical_root);
    // Skip the drive prefix because canonicalize returns a verbatim path.
    if short_root
        .components()
        .zip(canonical_root.components())
        .skip(1)
        .all(|(short, long)| short.as_os_str().eq_ignore_ascii_case(long.as_os_str()))
    {
        eprintln!("8.3 alias unavailable for {}", root.display());
        return;
    }

    assert_members(&canonical_root, short_root);
    assert_members(short_root, &canonical_root);
}

#[test]
fn root_member_pattern_matches_cargo_for_an_excluded_path_dependency() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    write_package(
        root,
        ".",
        "root",
        r#"
[workspace]
resolver = "3"
members = ["."]
exclude = ["deps"]
[dependencies]
generated = { path = "deps/generated" }
"#,
    );
    write_package(root, "deps/generated", "generated", "");

    assert_matches_cargo(root, &["generated", "root"]);
}

#[test]
fn member_glob_with_a_valid_package_and_a_missing_manifest_fails_closed() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nresolver = '3'\nmembers = ['crates/*']\n",
    )
    .unwrap();
    write_package(root, "crates/a", "a", "");
    fs::write(root.join("crates/README.md"), "").unwrap();
    fs::create_dir(root.join("crates/ghost")).unwrap();

    let output = cargo_metadata(root);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("ghost"));
    let PreflightOutcome::Deopt { reason, .. } = preflight(root) else {
        panic!("expected a fallback for the missing member manifest");
    };
    assert_eq!(reason.guard_id, "cargo.workspace");
    assert!(reason.diagnostic.contains("crates/ghost/Cargo.toml"));
    let result = check_workspace(root, None, Some(&["cargo.preflight".into()]))
        .expect("missing workspace manifests should be reported as execution errors");
    assert_eq!(result.status, CheckStatus::Error);
    assert!(
        result.results.iter().any(|check| {
            check.id == "cargo.preflight"
                && check.status == CheckStatus::Error
                && check
                    .diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.contains("crates/ghost/Cargo.toml"))
        }),
        "{result:?}"
    );
}

#[cfg(feature = "experimental")]
#[test]
fn fingerprint_revalidation_detects_a_new_manifestless_member_directory() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = ['crates/*']\n",
    )
    .unwrap();
    write_package(root, "crates/a", "a", "");

    let PreflightOutcome::Report { checkpoint, .. } = preflight(root) else {
        panic!("expected a report");
    };
    let before = tracejit_vm::fingerprint_dependencies(root, &checkpoint.fingerprint).unwrap();
    assert_eq!(before.read_set, checkpoint.fingerprint.read_set);
    fs::create_dir(root.join("crates/new")).unwrap();
    let after = tracejit_vm::fingerprint_dependencies(root, &checkpoint.fingerprint).unwrap();
    assert_ne!(after.read_set, before.read_set);
}
