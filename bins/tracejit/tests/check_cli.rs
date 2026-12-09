use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_tracejit"))
}

fn check_json(root: &Path) -> (Output, Value) {
    let output = cli()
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
    let output = cli().arg("--help").output().unwrap();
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
    assert_eq!(commands, ["check", "list", "init", "serve", "hook"]);
    assert!(!help.contains("--data-dir"));
}

#[test]
fn check_uses_strict_config_and_distinguishes_failures_from_errors() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let config = root.join(".tracejit.toml");
    let workflow = root.join(".github/workflows/verify.yaml");
    fs::create_dir_all(workflow.parent().unwrap()).unwrap();
    fs::write(&workflow, "on: [push]\njobs: {}\n").unwrap();
    fs::write(
        &config,
        "preset = 'ci'\n[ci]\nrequired_workflows = ['verify.yaml']\nrequired_triggers = ['push']\n",
    )
    .unwrap();
    let (output, report) = check_json(root);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(report["checks_run"], 2);
    assert_eq!(report["checks_passed"], 2);

    fs::write(&workflow, "on: [pull_request]\njobs: {}\n").unwrap();
    let (output, report) = check_json(root);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(report["checks_passed"], 1);
    assert_eq!(report["results"][0]["id"], "ci.required_triggers");
    assert_eq!(report["results"][0]["passed"], false);

    fs::write(
        &config,
        "preset = 'ci'\n[ci]\nrequired_trigger = ['push']\n",
    )
    .unwrap();
    let (output, report) = check_json(root);
    assert_eq!(output.status.code(), Some(2));
    assert!(report["error"].as_str().unwrap().contains("unknown field"));
}

#[test]
fn check_rejects_config_larger_than_four_mib() {
    let workspace = tempfile::tempdir().unwrap();
    let config = fs::File::create(workspace.path().join(".tracejit.toml")).unwrap();
    config.set_len(4 * 1024 * 1024 + 1).unwrap();
    drop(config);

    let (output, report) = check_json(workspace.path());
    assert_eq!(output.status.code(), Some(2));
    assert!(report["error"].as_str().unwrap().contains("read limit"));
}
