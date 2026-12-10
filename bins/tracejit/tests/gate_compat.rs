use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};
use tracejit_vm::stats::{RunRecord, RunSource, RunStatus};

const MANIFEST: &str =
    "[workspace]\n[package]\nname = 'fixture'\nversion = '1.2.3'\nlicense = 'MIT'\n";
const LOCKFILE: &str = "version = 4\n[[package]]\nname = 'fixture'\nversion = '1.2.3'\n";
const WORKFLOW: &str = "on: [push]\njobs: {}\n";

fn cli(stats: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tracejit"));
    command.env("TRACEJIT_STATS_PATH", stats);
    command
}

fn write(root: &Path, name: &str, contents: impl AsRef<[u8]>) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn workspace(root: &Path) {
    write(root, "Cargo.toml", MANIFEST);
    write(root, "Cargo.lock", LOCKFILE);
}

fn git_fixture(root: &Path) {
    // An unborn, empty index with fixture inputs ignored. Tests can add untracked changes.
    for dir in [".git/objects", ".git/refs/heads"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    write(root, ".git/HEAD", "ref: refs/heads/main\n");
    write(
        root,
        ".git/config",
        "[core]\nrepositoryformatversion = 0\nbare = false\n",
    );
    write(
        root,
        ".git/info/exclude",
        "/Cargo.toml\n/Cargo.lock\n/.github/\n",
    );
}

fn gate(root: &Path, args: &[&str], code: i32, mode: &str) -> Value {
    let state = tempfile::tempdir().unwrap();
    gate_with_stats(root, args, code, mode, &state.path().join("runs.jsonl"))
}

fn gate_with_stats(root: &Path, args: &[&str], code: i32, mode: &str, stats: &Path) -> Value {
    let output = cli(stats)
        .current_dir(root)
        .arg("gate")
        .args(args)
        .output()
        .unwrap();
    gate_json(output, code, mode)
}

fn gate_json(output: Output, code: i32, mode: &str) -> Value {
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{stdout}\n{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    let body: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(body["ok"], code == 0, "{body}");
    assert_eq!(body["mode"], mode, "{body}");
    assert_eq!(body["exit_code"], code, "{body}");
    assert!(Path::new(body["workspace_root"].as_str().unwrap()).is_absolute());
    match mode {
        "preflight" | "ci" => assert!(body[mode].is_object(), "{body}"),
        "release" => {
            assert!(body["preflight"].is_object(), "{body}");
            assert!(body.get("ci").is_some(), "{body}");
        }
        _ => unreachable!(),
    }
    body
}

fn failed_ids(summary: &Value) -> Vec<&str> {
    summary["failed_checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| check["id"].as_str().unwrap())
        .collect()
}

#[test]
fn help_and_usage() {
    let state = tempfile::tempdir().unwrap();
    let stats = state.path().join("runs.jsonl");
    let output = cli(&stats).arg("--help").output().unwrap();
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    let commands = help
        .split_once("Commands:\n")
        .unwrap()
        .1
        .lines()
        .take_while(|line| !line.is_empty())
        .map(|line| line.split_whitespace().next().unwrap())
        .collect::<Vec<_>>();
    assert!(!commands.contains(&"gate"));
    assert!(commands.contains(&"stats"));
    #[cfg(not(feature = "experimental"))]
    assert_eq!(
        commands,
        ["check", "list", "init", "serve", "hook", "stats"]
    );

    for (args, options) in [
        (
            &["gate", "--help"][..],
            &["preflight", "release", "ci", "--raw", "--data-dir"][..],
        ),
        (
            &["gate", "release", "--help"][..],
            &[
                "--workspace",
                "--license",
                "--version",
                "--no-lockfile",
                "--any-license",
                "--allow-dirty",
                "--skip-ci",
                "--workflow",
                "--trigger",
                "--contains",
                "--not-contains",
                "--no-default-triggers",
                "--params-file",
                "--ignore-config",
            ][..],
        ),
        (
            &["gate", "preflight", "--help"][..],
            &["--require-clean", "--allow-non-workspace"][..],
        ),
    ] {
        let output = cli(&stats).args(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let help = String::from_utf8(output.stdout).unwrap();
        for option in options {
            assert!(help.contains(option), "{help}");
        }
    }
    for args in [
        &["gate"][..],
        &["gate", "unexpected"][..],
        &["gate", "preflight", "--skip-ci"][..],
        &["gate", "ci", "--workflow"][..],
        &["gate", "ci", "--raw"][..],
    ] {
        let output = cli(&stats).args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("Usage:") || stderr.contains("a value is required"));
    }
    assert!(!stats.exists());
}

#[test]
fn shim_accepts_legacy_argv() {
    let directory = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let stats = state.path().join("runs.jsonl");
    let root = directory.path();
    let exe = root.join(format!("tracejit-gate{}", std::env::consts::EXE_SUFFIX));
    fs::copy(env!("CARGO_BIN_EXE_tracejit"), &exe).unwrap();
    workspace(root);
    let output = Command::new(&exe)
        .env("TRACEJIT_STATS_PATH", &stats)
        .current_dir(root)
        .args(["release", "--any-license", "--allow-dirty", "--skip-ci"])
        .output()
        .unwrap();
    gate_json(output, 0, "release");

    let output = Command::new(exe)
        .env("TRACEJIT_STATS_PATH", &stats)
        .current_dir(root)
        .args([
            "--data-dir",
            "unused directory",
            "--raw",
            "preflight",
            "--license",
            "MIT",
        ])
        .output()
        .unwrap();
    let body = gate_json(output, 0, "preflight");
    assert_eq!(body["raw"]["skill_id"], "rust_workspace_preflight");
    assert_eq!(body["preflight"]["expected_license"], "MIT");
    assert!(!root.join("unused directory").exists());

    let runs = read_runs(&fs::read_to_string(stats).unwrap());
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].mode, "release");
    assert_eq!(runs[1].mode, "preflight");
    for run in runs {
        assert_eq!(run.source, RunSource::Gate);
        assert_eq!(run.status, RunStatus::Passed);
    }
}

fn read_runs(text: &str) -> Vec<RunRecord> {
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn gate_records_combined_outcome_with_only_static_check_groups() {
    let directory = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let stats = state.path().join("runs.jsonl");
    let root = directory.path();
    workspace(root);
    write(root, ".github/workflows/private-build.yml", WORKFLOW);
    write(root, "private-script.txt", "actual contents");
    write(
        root,
        ".tracejit.toml",
        r#"
[ci]
required_workflows = ["private-build.yml", "private-missing.yml"]
required_triggers = ["private-trigger"]

[[ci.rules]]
id = "private-rule"
file = "private-script.txt"
contains = ["private needle"]
"#,
    );

    let body = gate_with_stats(root, &["release", "--allow-dirty"], 2, "release", &stats);
    assert_eq!(failed_ids(&body["preflight"]), ["consistent_licenses"]);
    assert!(failed_ids(&body["ci"]).contains(&"rule:private-rule"));
    let text = fs::read_to_string(&stats).unwrap();
    let runs = read_runs(&text);
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(run.source, RunSource::Gate);
    assert_eq!(run.mode, "release");
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(Path::new(&run.repository), root.canonicalize().unwrap());
    assert_eq!(
        run.failed_check_ids,
        [
            "ci.literal_rules",
            "ci.required_triggers",
            "ci.required_workflows",
            "license.spdx_metadata"
        ]
    );
    assert_eq!(run.reason_code, None);
    assert!(!text.contains("private"), "{text}");
    assert!(!text.contains("GPL-3.0-only"), "{text}");

    // CI still fails when Cargo triggers a guard. The aggregate is an error.
    write(root, "Cargo.toml", MANIFEST.replace("[workspace]\n", ""));
    gate_with_stats(root, &["release"], 3, "release", &stats);
    write(root, ".tracejit.toml", "private-invalid-config");
    gate_with_stats(root, &["ci"], 1, "ci", &stats);
    gate_with_stats(
        root,
        &["preflight", "--workspace", "private-missing-root"],
        1,
        "preflight",
        &stats,
    );

    let text = fs::read_to_string(stats).unwrap();
    let runs = read_runs(&text);
    assert_eq!(runs.len(), 4);
    for (run, mode) in runs[1..].iter().zip(["release", "ci", "preflight"]) {
        assert_eq!(run.source, RunSource::Gate);
        assert_eq!(run.mode, mode);
        assert_eq!(run.status, RunStatus::Error);
        assert!(run.failed_check_ids.is_empty());
        assert_eq!(run.reason_code, None);
    }
    assert_eq!(runs[1].repository, run.repository);
    assert_eq!(runs[2].repository, run.repository);
    assert!(Path::new(&runs[3].repository).is_absolute());
    for private in [
        "private",
        "cargo.workspace",
        "cannot open workspace",
        "invalid check configuration",
    ] {
        assert!(!text.contains(private), "{text}");
    }
}

#[test]
fn preflight_accepts_relative_and_default_workspace_and_uses_legacy_defaults() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project with spaces");
    workspace(&root);
    write(&root, ".tracejit.toml", "invalid config");
    write(&root, ".github/workflows/ci.yml", "invalid workflow");
    let body = gate(
        directory.path(),
        &[
            "--data-dir",
            "unused directory",
            "preflight",
            "--workspace",
            "project with spaces",
        ],
        0,
        "preflight",
    );
    assert_eq!(body, gate(&root, &["preflight"], 0, "preflight"));
    assert!(!directory.path().join("unused directory").exists());
    assert_eq!(
        Path::new(body["workspace_root"].as_str().unwrap()),
        root.canonicalize().unwrap()
    );
    assert!(body.get("raw").is_none());
    let summary = &body["preflight"];
    assert_eq!(summary["require_clean"], false);
    assert_eq!(summary["release_ready"], false);
    assert_eq!(summary["worktree_dirty"], Value::Null);
    assert_eq!(summary["member_count"], 1);
    assert_eq!(
        summary["members"],
        json!([{"name": "fixture", "version": "1.2.3", "license": "MIT"}])
    );
    assert_eq!(summary["ignored_checks"], json!(["clean_worktree"]));
    assert_eq!(
        summary["passed_checks"],
        json!([
            "lockfile_present",
            "member_metadata",
            "consistent_versions",
            "consistent_licenses",
            "path_dependencies",
            "external_dependencies",
            "lockfile_consistency",
        ])
    );
    assert_eq!(summary["failed_checks"], json!([]));
    assert!(summary.get("expected_license").is_none());
}

#[test]
fn preflight_distinguishes_business_failures_guards_and_errors() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let invalid = gate(
        root,
        &["preflight", "--workspace", "missing"],
        1,
        "preflight",
    );
    assert_eq!(invalid["preflight"]["status"], "error");
    workspace(root);
    fs::remove_file(root.join("Cargo.lock")).unwrap();

    let body = gate(root, &["preflight"], 2, "preflight");
    assert_eq!(failed_ids(&body["preflight"]), ["lockfile_present"]);
    assert_eq!(
        body["preflight"]["failed_checks"][0]["evidence"],
        json!({"required": true, "present": false})
    );
    gate(root, &["preflight", "--no-lockfile"], 0, "preflight");
    let body = gate(
        root,
        &[
            "preflight",
            "--no-lockfile",
            "--license",
            "GPL-3.0-only",
            "--version",
            "2.0.0",
        ],
        2,
        "preflight",
    );
    assert_eq!(
        failed_ids(&body["preflight"]),
        ["consistent_versions", "consistent_licenses"]
    );
    assert_eq!(body["preflight"]["expected_version"], "2.0.0");
    assert_eq!(
        body["preflight"]["failed_checks"][1]["evidence"]["expected"],
        "GPL-3.0-only"
    );
    assert_eq!(
        body["preflight"]["failed_checks"][1]["diagnostics"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    write(root, "Cargo.toml", MANIFEST.replace("[workspace]\n", ""));
    let body = gate(root, &["--raw", "preflight"], 3, "preflight");
    assert_eq!(body["preflight"]["status"], "fallback_required");
    assert_eq!(body["preflight"]["reason"]["guard_id"], "cargo.workspace");
    assert_eq!(body["preflight"]["reason"]["category"], "applicability");
    assert!(
        body["preflight"]["reason"]["diagnostic"]
            .as_str()
            .unwrap()
            .contains("[workspace]")
    );
    assert_eq!(body["preflight"]["completed_steps"], json!(["git_state"]));
    assert_eq!(body["raw"]["reason"], body["preflight"]["reason"]);
    let body = gate(
        root,
        &["preflight", "--allow-non-workspace"],
        0,
        "preflight",
    );
    assert_eq!(body["preflight"]["status"], "skipped_non_workspace");
    assert_eq!(body["preflight"]["guard_id"], "cargo.workspace");

    write(
        root,
        "Cargo.toml",
        format!("{MANIFEST}\n[[example]]\nname = 'example'\n"),
    );
    let body = gate(
        root,
        &["preflight", "--allow-non-workspace"],
        3,
        "preflight",
    );
    assert_eq!(body["preflight"]["reason"]["guard_id"], "cargo.semantics");
    write(root, "Cargo.toml", [0xff]);
    let body = gate(
        root,
        &["preflight", "--allow-non-workspace"],
        1,
        "preflight",
    );
    assert_eq!(body["preflight"]["status"], "error");
}

#[test]
fn clean_and_license_requirements_apply_independently() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    workspace(root);
    let unavailable = gate(root, &["preflight", "--require-clean"], 1, "preflight");
    assert_eq!(unavailable["preflight"]["status"], "error");
    git_fixture(root);

    let body = gate(root, &["preflight", "--require-clean"], 0, "preflight");
    assert_eq!(body["preflight"]["require_clean"], true);
    assert_eq!(body["preflight"]["worktree_dirty"], false);
    assert_eq!(body["preflight"]["release_ready"], true);
    assert_eq!(body["preflight"]["passed_checks"][7], "clean_worktree");
    let body = gate(root, &["release", "--skip-ci"], 2, "release");
    assert_eq!(body["preflight"]["expected_license"], "GPL-3.0-only");
    assert_eq!(failed_ids(&body["preflight"]), ["consistent_licenses"]);
    gate(
        root,
        &["release", "--license", "MIT", "--version", "1.2.3"],
        0,
        "release",
    );

    write(root, "dirty.txt", "untracked change");
    let body = gate(root, &["release", "--any-license"], 2, "release");
    assert_eq!(body["preflight"]["worktree_dirty"], true);
    assert_eq!(failed_ids(&body["preflight"]), ["clean_worktree"]);
    gate(root, &["preflight"], 0, "preflight");
    gate(
        root,
        &["release", "--any-license", "--allow-dirty"],
        0,
        "release",
    );
    gate(root, &["release", "--allow-dirty"], 2, "release");

    fs::remove_file(root.join("Cargo.lock")).unwrap();
    gate(
        root,
        &["release", "--any-license", "--allow-dirty", "--no-lockfile"],
        0,
        "release",
    );
    write(root, "Cargo.toml", MANIFEST.replace("license = 'MIT'", ""));
    let body = gate(
        root,
        &["release", "--any-license", "--allow-dirty", "--no-lockfile"],
        2,
        "release",
    );
    assert_eq!(failed_ids(&body["preflight"]), ["member_metadata"]);
}

#[test]
fn ci_discovers_direct_workflows_and_uses_legacy_trigger_defaults() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    write(root, "Cargo.toml", [0xff]);
    write(
        root,
        ".github/workflows/nested/ignore.yaml",
        "invalid workflow",
    );
    for args in [
        &["ci"][..],
        &["ci", "--workflow", "missing.yml"][..],
        &["ci", "--contains", "missing.txt::text"][..],
    ] {
        let body = gate(root, args, 2, "ci");
        assert_eq!(body["ci"]["status"], "no_workflows");
        assert_eq!(body["ci"]["workflow_count"], 0);
        assert_eq!(body["ci"]["workflows"], json!([]));
        assert_eq!(failed_ids(&body["ci"])[0], "workflows_present");
    }

    write(root, ".github/workflows/CI.YaML", WORKFLOW);
    let body = gate(root, &["ci"], 2, "ci");
    assert_eq!(
        failed_ids(&body["ci"]),
        ["trigger:.github/workflows/CI.YaML:pull_request"]
    );
    let body = gate(root, &["ci", "--no-default-triggers"], 0, "ci");
    assert_eq!(body["ci"]["passed_checks"], json!(["workflow:CI.YaML"]));
    assert_eq!(body["ci"]["compliant"], true);
    assert!(body.get("preflight").is_none());

    write(root, ".github/workflows/build.YML", WORKFLOW);
    let body = gate(root, &["--raw", "ci"], 0, "ci");
    assert_eq!(
        body["ci"]["passed_checks"],
        json!(["workflow:build.YML", "workflow:CI.YaML"])
    );
    assert_eq!(
        body["ci"]["workflows"],
        json!([
            {"path": ".github/workflows/build.YML", "triggers": ["push"]},
            {"path": ".github/workflows/CI.YaML", "triggers": ["push"]},
        ])
    );
    assert_eq!(body["raw"]["skill_id"], "repo_ci_compliance");
    let body = gate(
        root,
        &["ci", "--workflow", "build.YML", "--workflow", "missing.yml"],
        2,
        "ci",
    );
    assert_eq!(failed_ids(&body["ci"]), ["workflow:missing.yml"]);

    write(root, ".github/workflows/build.YML", "on: [");
    let body = gate(root, &["ci"], 3, "ci");
    assert_eq!(body["ci"]["reason"]["guard_id"], "ci.github_actions");
    assert_eq!(body["ci"]["reason"]["category"], "applicability");
    assert_eq!(body["ci"]["completed_steps"], json!([]));
}

#[test]
fn ci_scopes_triggers_only_when_toml_opts_in() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    workspace(root);
    write(
        root,
        ".github/workflows/ci.yml",
        "on: [push, pull_request]\njobs: {}\n",
    );
    write(
        root,
        ".github/workflows/fuzz.yml",
        "on:\n  schedule:\n    - cron: '17 19 * * 0'\njobs: {}\n",
    );
    let fuzz_failures = [
        "trigger:.github/workflows/fuzz.yml:push",
        "trigger:.github/workflows/fuzz.yml:pull_request",
    ];
    let body = gate(root, &["ci"], 0, "ci");
    assert_eq!(
        body["ci"]["passed_checks"],
        json!(["workflow:ci.yml", "workflow:fuzz.yml"])
    );
    let body = gate(root, &["ci", "--workflow", "ci.yml"], 2, "ci");
    assert_eq!(failed_ids(&body["ci"]), fuzz_failures);

    let legacy = r#"{"required_workflows":["ci.yml"],"required_triggers":["push","pull_request"]}"#;
    write(root, ".tracejit-ci.json", legacy);
    let body = gate(root, &["ci"], 2, "ci");
    assert_eq!(failed_ids(&body["ci"]), fuzz_failures);

    let state = tempfile::tempdir().unwrap();
    let output = cli(&state.path().join("runs.jsonl"))
        .current_dir(root)
        .args(["init", "--migrate"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    fs::remove_file(root.join(".tracejit-ci.json")).unwrap();
    let body = gate(root, &["ci"], 2, "ci");
    assert_eq!(failed_ids(&body["ci"]), fuzz_failures);

    let config = "[ci]\nrequired_workflows = ['ci.yml']\n";
    let opt_in = "gate_scope_required_workflows = true\n";
    for unscoped in [
        config.to_owned(),
        format!("{config}gate_scope_required_workflows = false\n"),
        format!("[ci]\nrequired_workflows = []\n{opt_in}"),
    ] {
        write(root, ".tracejit.toml", unscoped);
        let body = gate(root, &["ci"], 2, "ci");
        assert_eq!(failed_ids(&body["ci"]), fuzz_failures);
    }

    write(root, ".tracejit.toml", format!("{config}{opt_in}"));
    let body = gate(
        root,
        &[
            "--raw",
            "ci",
            "--contains",
            ".github/workflows/fuzz.yml::schedule",
        ],
        0,
        "ci",
    );
    let summary = &body["ci"];
    assert_eq!(summary["workflow_count"], 2);
    assert_eq!(
        summary["workflows"],
        json!([
            {"path": ".github/workflows/ci.yml", "triggers": ["push", "pull_request"]},
            {"path": ".github/workflows/fuzz.yml", "triggers": ["schedule"]},
        ])
    );
    assert_eq!(body["raw"]["workflows"], summary["workflows"]);
    assert_eq!(
        summary["passed_checks"],
        json!([
            "workflow:ci.yml",
            "trigger:.github/workflows/ci.yml:push",
            "trigger:.github/workflows/ci.yml:pull_request",
            "rule:rule_1",
        ])
    );
    let body = gate(
        root,
        &["release", "--any-license", "--allow-dirty"],
        0,
        "release",
    );
    assert_eq!(body["ci"]["compliant"], true);

    let body = gate(root, &["ci", "--workflow", "fuzz.yml"], 2, "ci");
    assert_eq!(failed_ids(&body["ci"]), fuzz_failures);
    assert_eq!(body["ci"]["passed_checks"], json!(["workflow:fuzz.yml"]));

    write(root, "params.json", legacy);
    for args in [
        &["ci", "--ignore-config", "--workflow", "ci.yml"][..],
        &["ci", "--params-file", "params.json"][..],
    ] {
        let body = gate(root, args, 2, "ci");
        assert_eq!(failed_ids(&body["ci"]), fuzz_failures);
    }

    write(root, ".github/workflows/fuzz.yml", "on: [");
    let body = gate(root, &["ci"], 3, "ci");
    assert_eq!(body["ci"]["reason"]["guard_id"], "ci.github_actions");
}

#[test]
fn ci_config_precedence_and_literal_rule_order() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    write(&root, ".github/workflows/build.yml", WORKFLOW);
    write(
        &root,
        "scripts/task.txt",
        "spaced::literal\n  spaced::token  \nforbidden\n",
    );
    write(&root, "negative.txt", "safe\n");
    write(&root, "z.txt", "absent\n");
    write(
        &root,
        ".tracejit-ci.json",
        r#"{
        "required_workflows": ["build.yml"], "required_triggers": [],
        "rules": [{"id":"legacy", "file":"scripts/task.txt", "contains":["missing legacy text"]}]
    }"#,
    );
    let body = gate(&root, &["ci"], 2, "ci");
    assert_eq!(failed_ids(&body["ci"]), ["rule:legacy"]);
    assert_eq!(
        body["ci"]["failed_checks"][0]["evidence"]["file"],
        "scripts/task.txt"
    );
    assert!(
        body["ci"]["config_source"]
            .as_str()
            .unwrap()
            .ends_with(".tracejit-ci.json")
    );

    write(
        &root,
        ".tracejit.toml",
        "[ci]\nrequired_workflows = ['missing.yml']\n",
    );
    let conflict = gate(&root, &["ci"], 1, "ci");
    assert_eq!(conflict["error"], conflict["ci"]["error"]);
    assert!(
        conflict["ci"]["error"]
            .as_str()
            .unwrap()
            .contains("different CI settings")
    );
    let body = gate(&root, &["ci", "--ignore-config"], 0, "ci");
    assert!(body["ci"].get("config_source").is_none());

    write(
        &root,
        "config/params.json",
        r#"{
        "required_workflows": ["absent.yml"], "required_triggers": ["schedule"],
        "rules": [{"id":"configured", "file":"scripts/task.txt", "contains":["  spaced::token  "]}]
    }"#,
    );
    let body = gate(
        &root,
        &[
            "ci",
            "--params-file",
            "config/params.json",
            "--workflow",
            "build.yml",
            "--no-default-triggers",
        ],
        2,
        "ci",
    );
    assert_eq!(
        failed_ids(&body["ci"]),
        ["trigger:.github/workflows/build.yml:schedule"]
    );
    let body = gate(
        &root,
        &[
            "ci",
            "--params-file",
            "config/params.json",
            "--trigger",
            "push",
        ],
        2,
        "ci",
    );
    assert_eq!(failed_ids(&body["ci"]), ["workflow:absent.yml"]);

    let body = gate(
        directory.path(),
        &[
            "ci",
            "--workspace",
            "workspace",
            "--ignore-config",
            "--params-file",
            "config/params.json",
            "--workflow",
            "build.yml",
            "--trigger",
            "push",
            "--not-contains",
            "negative.txt::forbidden",
            "--contains",
            " scripts\\task.txt ::  spaced::token  ",
            "--contains",
            "z.txt::unavailable",
            "--contains",
            "scripts/task.txt:: spaced::literal ",
            "--contains",
            "scripts/task.txt::missing second",
            "--not-contains",
            "scripts/task.txt::forbidden",
            "--not-contains",
            "scripts/task.txt::spaced::token",
        ],
        2,
        "ci",
    );
    let summary = &body["ci"];
    assert_eq!(
        summary["passed_checks"],
        json!([
            "workflow:build.yml",
            "trigger:.github/workflows/build.yml:push",
            "rule:configured",
            "rule:rule_3"
        ])
    );
    assert_eq!(failed_ids(summary), ["rule:rule_1", "rule:rule_2"]);
    assert_eq!(
        summary["failed_checks"][0]["evidence"],
        json!({"file":"scripts/task.txt", "contains":3, "not_contains":2})
    );
    let diagnostics = summary["failed_checks"][0]["diagnostics"]
        .as_array()
        .unwrap();
    for (diagnostic, expected) in diagnostics.iter().zip([
        " spaced::literal ",
        "missing second",
        "forbidden",
        "spaced::token",
    ]) {
        assert!(
            diagnostic.as_str().unwrap().ends_with(expected),
            "{diagnostics:?}"
        );
    }
    assert_eq!(diagnostics.len(), 4);
    let source = Path::new(summary["config_source"].as_str().unwrap());
    assert_eq!(
        source,
        root.canonicalize().unwrap().join("config/params.json")
    );

    for rule in [
        "missing separator",
        " ::text",
        "file.txt::  ",
        "../file.txt::text",
    ] {
        let body = gate(
            &root,
            &["ci", "--ignore-config", "--contains", rule],
            1,
            "ci",
        );
        assert_eq!(body["ci"]["status"], "error");
        assert!(body.get("raw").is_none());
    }
    for params in ["config/missing.json", "config/invalid.json"] {
        write(
            &root,
            "config/invalid.json",
            r#"{"required_triggers": "push"}"#,
        );
        gate(
            &root,
            &["ci", "--ignore-config", "--params-file", params],
            1,
            "ci",
        );
    }
    fs::remove_file(root.join(".tracejit-ci.json")).unwrap();
    let body = gate(&root, &["ci", "--trigger", "push"], 2, "ci");
    assert_eq!(failed_ids(&body["ci"]), ["workflow:missing.yml"]);
    assert!(
        body["ci"]["config_source"]
            .as_str()
            .unwrap()
            .ends_with(".tracejit.toml")
    );
}

#[test]
fn release_runs_independent_ci_and_combines_gate_outcomes() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    workspace(root);
    for flags in [
        &["--trigger", "schedule"][..],
        &["--no-default-triggers"][..],
    ] {
        let mut args = vec!["release", "--any-license", "--allow-dirty"];
        args.extend_from_slice(flags);
        let body = gate(root, &args, 0, "release");
        assert_eq!(body["ci"]["status"], "skipped_no_workflows");
    }

    write(root, ".github/workflows/ci.yml", WORKFLOW);
    let body = gate(
        root,
        &["release", "--any-license", "--allow-dirty"],
        2,
        "release",
    );
    assert_eq!(
        failed_ids(&body["ci"]),
        ["trigger:.github/workflows/ci.yml:pull_request"]
    );
    let body = gate(
        root,
        &[
            "--raw",
            "release",
            "--any-license",
            "--allow-dirty",
            "--skip-ci",
            "--params-file",
            "missing.json",
            "--contains",
            "bad rule",
        ],
        0,
        "release",
    );
    assert_eq!(body["ci"], Value::Null);
    assert_eq!(body["raw"]["ci"], Value::Null);
    assert_eq!(
        body["raw"]["preflight"]["skill_id"],
        "rust_workspace_preflight"
    );

    write(root, "Cargo.toml", MANIFEST.replace("[workspace]\n", ""));
    let body = gate(root, &["release"], 3, "release");
    assert_eq!(body["preflight"]["reason"]["guard_id"], "cargo.workspace");
    assert_eq!(
        failed_ids(&body["ci"]),
        ["trigger:.github/workflows/ci.yml:pull_request"]
    );
    let body = gate(
        root,
        &["release", "--params-file", "missing.json"],
        1,
        "release",
    );
    assert_eq!(body["preflight"]["status"], "fallback_required");
    assert_eq!(body["ci"]["status"], "error");

    workspace(root);
    write(root, ".github/workflows/ci.yml", "on: [");
    let body = gate(root, &["release", "--allow-dirty"], 3, "release");
    assert_eq!(failed_ids(&body["preflight"]), ["consistent_licenses"]);
    assert_eq!(body["ci"]["status"], "fallback_required");
    let body = gate(
        root,
        &["release", "--allow-dirty", "--skip-ci"],
        2,
        "release",
    );
    assert_eq!(body["ci"], Value::Null);
}

// Executable selection contract for the external shim, whose cutover is separate.
fn locate_tracejit(
    tracejit_bin: Option<&str>,
    which: impl FnOnce(&str) -> Option<PathBuf>,
    is_file: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    const FALLBACK: &str = r"D:\codex\tracejit\target\release\tracejit.exe";
    tracejit_bin
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| is_file(path))
        .or_else(|| which("tracejit"))
        .or_else(|| is_file(Path::new(FALLBACK)).then(|| PathBuf::from(FALLBACK)))
}

#[test]
fn legacy_executable_selection_uses_override_path_and_fixed_fallback() {
    let fallback = PathBuf::from(r"D:\codex\tracejit\target\release\tracejit.exe");
    let env_path = PathBuf::from("explicit/tracejit.exe");
    let path_hit = PathBuf::from("on-path/tracejit.exe");
    assert_eq!(
        locate_tracejit(
            Some(" explicit/tracejit.exe "),
            |_| panic!("override wins"),
            |path| path == env_path
        ),
        Some(env_path)
    );
    assert_eq!(
        locate_tracejit(
            Some("missing.exe"),
            |name| {
                assert_eq!(name, "tracejit");
                Some(path_hit.clone())
            },
            |path| path == fallback
        ),
        Some(path_hit)
    );
    assert_eq!(
        locate_tracejit(Some("  "), |_| None, |path| path == fallback),
        Some(fallback)
    );
    assert_eq!(locate_tracejit(None, |_| None, |_| false), None);
}
