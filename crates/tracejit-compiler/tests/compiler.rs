use std::collections::BTreeSet;
use std::fs;

use serde_json::{Value, json};
use tracejit_compiler::{GuardCounterexample, ParameterContract, approve, compile};
use tracejit_core::{ExecuteRequest, ExecuteResult, REPO_CI_COMPLIANCE};
use tracejit_ingest::{Capability, ToolEvent, Trace, TraceOutcome};
use tracejit_vm::run_fast;

fn workspace(directory: &std::path::Path, triggers: &str) {
    fs::create_dir_all(directory.join(".github/workflows")).unwrap();
    fs::write(directory.join(".github/workflows/ci.yml"), format!("name: CI\non: [{triggers}]\njobs:\n  test:\n    runs-on: windows-latest\n    steps:\n      - run: cargo test\n")).unwrap();
}

fn trace(directory: &std::path::Path, triggers: &[&str]) -> Trace {
    let params = json!({"required_workflows":["ci.yml"],"required_triggers":triggers,"rules":[{"id":"test","file":".github/workflows/ci.yml","contains":["cargo test"]}]});
    let request = ExecuteRequest {
        skill_id: REPO_CI_COMPLIANCE.into(),
        workspace_root: directory.to_string_lossy().into_owned(),
        params: params.clone(),
    };
    let ExecuteResult::FastResult { result, .. } = run_fast(&request) else {
        panic!("fixture must run")
    };
    Trace {
        schema_version: 1,
        task_family: REPO_CI_COMPLIANCE.into(),
        host: "codex_cli".into(),
        params: json!({"workspace_root":request.workspace_root,"params":params}),
        events: vec![ToolEvent {
            seq: 1,
            tool: "ci_workflows".into(),
            capability: Capability::FileRead,
            input: json!({"glob":".github/workflows/*.yml"}),
            output: json!({"success":true}),
            success: true,
            dependencies: Vec::new(),
        }],
        final_output: result,
        outcome: TraceOutcome::Success,
    }
}

fn contract() -> ParameterContract {
    ParameterContract {
        skill_id: REPO_CI_COMPLIANCE.into(),
        reviewed_fields: ["required_workflows", "required_triggers", "rules"]
            .into_iter()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>(),
        declaration: "All three fields vary by repository and are validated by the native schema."
            .into(),
    }
}

#[test]
fn compiles_replays_and_approves_two_distinct_traces() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let invalid = tempfile::tempdir().unwrap();
    workspace(first.path(), "push, pull_request");
    workspace(second.path(), "push");
    fs::write(invalid.path().join("placeholder"), "no workflows").unwrap();
    let traces = vec![
        trace(first.path(), &["push"]),
        trace(second.path(), &["push", "pull_request"]),
    ];
    let counterexamples = vec![GuardCounterexample {
        workspace_root: invalid.path().to_string_lossy().into_owned(),
        params: traces[0].params["params"].clone(),
        expected_status: "fallback_required".into(),
        description: "No GitHub Actions workflows".into(),
    }];
    let candidate = compile(&traces, contract(), &counterexamples).unwrap();
    assert_eq!(candidate.compile_report.status, "validated");
    assert_eq!(candidate.compile_report.replay.len(), 2);
    assert!(candidate.compile_report.approval_required);
    let candidate_path = first.path().join("out/candidate.json");
    tracejit_compiler::write_candidate(&candidate, &candidate_path).unwrap();
    let approval_path = first.path().join("approval.json");
    fs::write(&approval_path, serde_json::to_vec(&json!({"schema_version":1,"candidate_id":candidate.candidate_id,"reviewer":"test-reviewer","decision":"approved","rationale":"Replay and counterexamples reviewed."})).unwrap()).unwrap();
    let activation = approve(
        &candidate_path,
        &approval_path,
        &first.path().join("activation.json"),
    )
    .unwrap();
    assert_eq!(activation.status, "approved");
}

#[test]
fn rejects_mismatched_output_and_fake_approval() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    workspace(first.path(), "push");
    workspace(second.path(), "push");
    let mut traces = vec![
        trace(first.path(), &["push"]),
        trace(second.path(), &["push", "pull_request"]),
    ];
    traces[1].final_output["compliant"] = Value::Bool(false);
    let candidate = compile(&traces, contract(), &[]).unwrap();
    assert_eq!(candidate.compile_report.status, "rejected");
    let path = first.path().join("candidate.json");
    fs::write(&path, serde_json::to_vec(&candidate).unwrap()).unwrap();
    let approval_path = first.path().join("approval.json");
    fs::write(&approval_path, serde_json::to_vec(&json!({"schema_version":1,"candidate_id":candidate.candidate_id,"reviewer":"someone","decision":"approved","rationale":"looks fine"})).unwrap()).unwrap();
    assert!(approve(&path, &approval_path, &first.path().join("active.json")).is_err());
}
