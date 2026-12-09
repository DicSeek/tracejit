#![cfg(feature = "experimental")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use tracejit_core::{ExecuteRequest, ExecuteResult, REPO_CI_COMPLIANCE};
use tracejit_ingest::{Capability, ToolEvent, Trace, TraceOutcome};
use tracejit_vm::run_fast;

fn binary() -> PathBuf {
    env!("CARGO_BIN_EXE_tracejit").into()
}

fn cli(data: &Path, arguments: &[&str]) -> Value {
    let output = Command::new(binary())
        .arg("--data-dir")
        .arg(data)
        .args(arguments)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn workspace(root: &Path, name: &str) -> PathBuf {
    let workspace = root.join(name);
    fs::create_dir_all(workspace.join(".github/workflows")).unwrap();
    fs::write(
        workspace.join(".github/workflows/ci.yml"),
        "on: [push, pull_request]\njobs:\n  test:\n    runs-on: ubuntu-latest\n",
    )
    .unwrap();
    workspace
}

fn trace(root: &Path, name: &str, triggers: &[&str]) -> Trace {
    let workspace = workspace(root, name);
    let params =
        json!({"required_workflows": ["ci.yml"], "required_triggers": triggers, "rules": []});
    let request = ExecuteRequest {
        skill_id: REPO_CI_COMPLIANCE.into(),
        workspace_root: workspace.to_string_lossy().into_owned(),
        params: params.clone(),
    };
    let ExecuteResult::FastResult { result, .. } = run_fast(&request) else {
        panic!("fixture must execute")
    };
    Trace {
        schema_version: 1,
        task_family: REPO_CI_COMPLIANCE.into(),
        host: "codex_cli".into(),
        params: json!({"workspace_root": request.workspace_root, "params": params}),
        events: vec![ToolEvent {
            seq: 1,
            tool: "ci_workflows".into(),
            capability: Capability::FileRead,
            input: json!({"glob": ".github/workflows/*.yml"}),
            output: json!({"success": true}),
            success: true,
            dependencies: vec![],
        }],
        final_output: result,
        outcome: TraceOutcome::Success,
    }
}

#[test]
fn activation_health_and_quarantine_cross_independent_cli_processes() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let trace_paths = [("old", &["push"][..]), ("new", &["pull_request"][..])]
        .into_iter()
        .map(|(name, triggers)| {
            let path = root.path().join(format!("{name}.json"));
            fs::write(
                &path,
                serde_json::to_vec(&trace(root.path(), name, triggers)).unwrap(),
            )
            .unwrap();
            path
        })
        .collect::<Vec<_>>();
    let counterexample = root.path().join("empty");
    fs::create_dir_all(&counterexample).unwrap();
    let contract = root.path().join("contract.json");
    fs::write(&contract, serde_json::to_vec(&json!({"skill_id": REPO_CI_COMPLIANCE, "reviewed_fields": ["required_workflows", "required_triggers", "rules"], "declaration": "Reviewed all CI input fields."})).unwrap()).unwrap();
    let counterexamples = root.path().join("counterexamples.json");
    fs::write(&counterexamples, serde_json::to_vec(&json!([{"workspace_root": counterexample, "params": {"required_workflows": [], "required_triggers": [], "rules": []}, "expected_status": "fallback_required", "description": "No workflows"}])).unwrap()).unwrap();
    let evolved = cli(
        &data,
        &[
            "evolve",
            "--historical",
            trace_paths[0].to_str().unwrap(),
            "--new",
            trace_paths[1].to_str().unwrap(),
            "--contract",
            contract.to_str().unwrap(),
            "--counterexamples",
            counterexamples.to_str().unwrap(),
            "--output",
            root.path().join("evolution").to_str().unwrap(),
        ],
    );
    assert_eq!(evolved["report"]["status"], "awaiting_evolution_approval");
    let approval = root.path().join("approval.json");
    fs::write(&approval, serde_json::to_vec(&json!({"schema_version": 1, "candidate_id": evolved["candidate"]["candidate_id"], "reviewer": "integration-test", "decision": "approved", "rationale": "Reviewed persistent CLI activation test evidence."})).unwrap()).unwrap();
    let record = evolved["record"].as_str().unwrap();
    let activation = cli(
        &data,
        &[
            "activate",
            "--record",
            record,
            "--approval",
            approval.to_str().unwrap(),
            "--output",
            root.path().join("activation.json").to_str().unwrap(),
        ],
    );
    assert_eq!(activation["status"], "active");
    let workspace = workspace(root.path(), "execution");
    let params = r#"{"required_workflows":["ci.yml"],"required_triggers":[],"rules":[]}"#;
    let execution = cli(
        &data,
        &[
            "run",
            "--skill",
            REPO_CI_COMPLIANCE,
            "--workspace-root",
            workspace.to_str().unwrap(),
            "--params",
            params,
        ],
    );
    assert_eq!(execution["status"], "fast_result");
    assert_eq!(execution["skill_version"], 2);
    assert_eq!(
        cli(&data, &["health", REPO_CI_COMPLIANCE])[0]["executions"],
        1
    );
    assert_eq!(
        cli(&data, &["quarantine", REPO_CI_COMPLIANCE, "2"])["state"],
        "quarantined"
    );
    let execution = cli(
        &data,
        &[
            "run",
            "--skill",
            REPO_CI_COMPLIANCE,
            "--workspace-root",
            workspace.to_str().unwrap(),
            "--params",
            params,
        ],
    );
    assert_eq!(execution["skill_version"], 1);
    assert_eq!(
        cli(&data, &["health", REPO_CI_COMPLIANCE])[0]["state"],
        "quarantined"
    );
}
