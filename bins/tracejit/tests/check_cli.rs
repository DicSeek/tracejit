use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use tracejit_vm::stats::{RunRecord, RunSource, RunStatus};

fn cli(stats: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tracejit"));
    command.env("TRACEJIT_STATS_PATH", stats);
    command
}

fn check_json(root: &Path, stats: &Path) -> (Output, Value) {
    let output = cli(stats)
        .args(["check", "--json", "--workspace-root"])
        .arg(root)
        .output()
        .unwrap();
    let report = serde_json::from_slice(&output.stdout).unwrap();
    (output, report)
}

#[cfg(not(feature = "experimental"))]
#[test]
fn default_help_lists_only_personal_commands() {
    let state = tempfile::tempdir().unwrap();
    let output = cli(&state.path().join("runs.jsonl"))
        .arg("--help")
        .output()
        .unwrap();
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
    assert_eq!(
        commands,
        ["check", "list", "init", "serve", "hook", "stats"]
    );
    assert!(!help.contains("--data-dir"));
}

#[test]
fn check_uses_strict_config_and_distinguishes_failures_from_errors() {
    let workspace = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let stats = state.path().join("runs.jsonl");
    let root = workspace.path();
    let config = root.join(".tracejit.toml");
    let workflow = root.join(".github/workflows/verify.yaml");
    fs::create_dir_all(workflow.parent().unwrap()).unwrap();
    let workflow_text =
        "on: [push]\njobs:\n  build:\n    steps:\n      - run: cargo test --locked\n";
    fs::write(&workflow, workflow_text).unwrap();
    fs::write(
        &config,
        "preset = 'ci'\n[ci]\nrequired_workflows = ['verify.yaml']\nrequired_triggers = ['push']\n",
    )
    .unwrap();
    let (output, report) = check_json(&root.join("."), &stats);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(report["checks_run"], 3);
    assert_eq!(report["checks_passed"], 3);

    fs::write(
        &workflow,
        workflow_text
            .replace("push", "pull_request")
            .replace("--locked", "private_argument"),
    )
    .unwrap();
    let (output, report) = check_json(root, &stats);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(report["checks_passed"], 1);
    assert_eq!(report["results"][0]["id"], "ci.locked_flag");
    assert_eq!(report["results"][0]["passed"], false);
    assert_eq!(report["results"][1]["id"], "ci.required_triggers");
    assert_eq!(report["results"][1]["passed"], false);
    assert!(
        !output
            .stdout
            .windows(b"private_argument".len())
            .any(|bytes| bytes == b"private_argument")
    );

    fs::write(
        &config,
        "preset = 'ci'\n[ci]\nrequired_trigger = ['push']\n",
    )
    .unwrap();
    let (output, report) = check_json(root, &stats);
    assert_eq!(output.status.code(), Some(2));
    assert!(report["error"].as_str().unwrap().contains("unknown field"));

    let text = fs::read_to_string(stats).unwrap();
    let records: Vec<RunRecord> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let expected = [
        (RunStatus::Passed, &[][..]),
        (
            RunStatus::Failed,
            &["ci.locked_flag", "ci.required_triggers"][..],
        ),
        (RunStatus::Error, &[][..]),
    ];
    assert_eq!(records.len(), expected.len());
    for (record, (status, failed_ids)) in records.iter().zip(expected) {
        assert_eq!(Path::new(&record.repository), root.canonicalize().unwrap());
        assert_eq!(record.source, RunSource::Cli);
        assert_eq!(record.mode, "check");
        assert_eq!(record.status, status);
        assert_eq!(record.failed_check_ids, failed_ids);
        assert_eq!(record.reason_code, None);
    }
    for private in [
        "verify.yaml",
        "pull_request",
        "unknown field",
        "private_argument",
    ] {
        assert!(!text.contains(private), "{text}");
    }
}

#[test]
fn check_rejects_config_larger_than_four_mib() {
    let workspace = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let config = fs::File::create(workspace.path().join(".tracejit.toml")).unwrap();
    config.set_len(4 * 1024 * 1024 + 1).unwrap();
    drop(config);

    let (output, report) = check_json(workspace.path(), &state.path().join("runs.jsonl"));
    assert_eq!(output.status.code(), Some(2));
    assert!(report["error"].as_str().unwrap().contains("read limit"));
}

#[test]
fn row_execution_errors_continue_independent_checks_and_return_two() {
    let workspace = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let root = workspace.path();
    fs::create_dir(root.join("LICENSE")).unwrap();
    let workflow = root.join(".github/workflows/ci.yml");
    fs::create_dir_all(workflow.parent().unwrap()).unwrap();
    fs::write(&workflow, "on: [push, pull_request]\njobs: {}\n").unwrap();

    let output = cli(&state.path().join("runs.jsonl"))
        .args(["check", "--json", "--workspace-root"])
        .arg(root)
        .args([
            "--check",
            "license.text_present",
            "--check",
            "ci.required_triggers",
        ])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(report["status"], "error");
    assert_eq!(report["checks_errored"], 1);
    assert_eq!(report["checks_passed"], 1);
    assert_eq!(report["results"][0]["id"], "ci.required_triggers");
    assert_eq!(report["results"][1]["id"], "license.text_present");
    assert_eq!(report["results"][1]["status"], "error");
}

#[test]
fn recorder_failure_preserves_check_status_and_report() {
    let workspace = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let root = workspace.path();
    fs::write(root.join(".tracejit.toml"), "preset = 'ci'\n").unwrap();
    let (expected, mut expected_report) = check_json(root, &state.path().join("runs.jsonl"));
    assert_eq!(expected.status.code(), Some(1));
    assert!(expected.stderr.is_empty());
    expected_report
        .as_object_mut()
        .unwrap()
        .remove("elapsed_ms");

    let blocked = state.path().join("file");
    fs::write(&blocked, "keep this file").unwrap();
    for bad_path in [blocked.join("runs.jsonl"), "relative.jsonl".into()] {
        let (output, mut report) = check_json(root, &bad_path);
        assert_eq!(output.status, expected.status);
        report.as_object_mut().unwrap().remove("elapsed_ms");
        assert_eq!(report, expected_report);
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(stderr.lines().count(), 1, "{stderr}");
        assert!(stderr.starts_with("tracejit: warning: could not record run stats:"));
    }
    assert_eq!(fs::read_to_string(blocked).unwrap(), "keep this file");
}
