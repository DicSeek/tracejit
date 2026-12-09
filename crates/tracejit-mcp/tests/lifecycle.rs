#![cfg(feature = "experimental")]

use std::fs;

use serde_json::{Value, json};
use tempfile::TempDir;
use tracejit_core::{
    ExecuteRequest, ExecuteResult, LifecycleState, LifecycleStore, REPO_CI_COMPLIANCE, ResultStatus,
};
use tracejit_mcp::Store;

static REGISTRY: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn workspace(name: &str) -> (TempDir, ExecuteRequest) {
    let workspace = tempfile::tempdir().unwrap();
    fs::create_dir_all(workspace.path().join(".github/workflows")).unwrap();
    fs::write(
        workspace.path().join(".github/workflows/ci.yml"),
        "on: [push, pull_request]\njobs:\n  test:\n    runs-on: ubuntu-latest\n",
    )
    .unwrap();
    let request = ExecuteRequest {
        skill_id: name.into(),
        workspace_root: workspace.path().to_string_lossy().into_owned(),
        params: json!({"required_workflows": ["ci.yml"], "required_triggers": [], "rules": []}),
    };
    (workspace, request)
}

fn activate(data: &std::path::Path) {
    LifecycleStore::open(data)
        .unwrap()
        .activate(REPO_CI_COMPLIANCE, 2, 0.5, 1)
        .unwrap();
}

#[test]
fn activation_and_automatic_quarantine_survive_store_reopens() {
    let _registry = REGISTRY.lock().unwrap_or_else(|error| error.into_inner());
    let data = tempfile::tempdir().unwrap();
    activate(data.path());
    let (_workspace, request) = workspace(REPO_CI_COMPLIANCE);
    let mut store = Store::open(data.path()).unwrap();
    let ExecuteResult::FastResult { skill_version, .. } =
        store.execute("session-a", request.clone())
    else {
        panic!("persistent activation must be visible to MCP")
    };
    assert_eq!(skill_version, 2);
    drop(store);
    let mut store = Store::open(data.path()).unwrap();
    assert_eq!(store.health(REPO_CI_COMPLIANCE).unwrap()[0].executions, 1);
    let empty = tempfile::tempdir().unwrap();
    let mut fallback = request.clone();
    fallback.workspace_root = empty.path().to_string_lossy().into_owned();
    fallback.params = json!({"required_workflows": [], "required_triggers": [], "rules": []});
    assert_eq!(
        store.execute("session-a", fallback).status().as_str(),
        "fallback_required"
    );
    assert_eq!(
        store.health(REPO_CI_COMPLIANCE).unwrap()[0].state,
        LifecycleState::Quarantined
    );
    drop(store);
    let mut store = Store::open(data.path()).unwrap();
    let ExecuteResult::FastResult { skill_version, .. } = store.execute("session-a", request)
    else {
        panic!("seed must remain available after persistent quarantine")
    };
    assert_eq!(skill_version, 1);
}

#[test]
fn mcp_health_and_quarantine_share_the_same_persistent_registry() {
    let _registry = REGISTRY.lock().unwrap_or_else(|error| error.into_inner());
    let data = tempfile::tempdir().unwrap();
    activate(data.path());
    let (workspace, request) = workspace(REPO_CI_COMPLIANCE);
    let mut store = Store::open(data.path()).unwrap();
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"jit_health","arguments":{"skill_id":REPO_CI_COMPLIANCE}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"jit_quarantine","arguments":{"skill_id":REPO_CI_COMPLIANCE,"version":2}}}),
    ].iter().map(|value| value.to_string()).collect::<Vec<_>>().join("\n") + "\n";
    let mut output = Vec::new();
    tracejit_mcp::serve_stdio(&mut store, &mut requests.as_bytes(), &mut output).unwrap();
    let responses = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(responses[1]["result"]["tools"].as_array().unwrap().len(), 5);
    let health = &responses[2]["result"];
    assert_eq!(health["isError"], false);
    assert!(health.get("structuredContent").is_none());
    let versions: Value =
        serde_json::from_str(health["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(versions[0]["state"], "active");
    assert_eq!(
        responses[3]["result"]["structuredContent"]["state"],
        "quarantined"
    );
    drop(store);
    let mut store = Store::open(data.path()).unwrap();
    assert_eq!(
        store.health(REPO_CI_COMPLIANCE).unwrap()[0].state,
        LifecycleState::Quarantined
    );
    let ExecuteResult::FastResult { skill_version, .. } = store.execute("session-a", request)
    else {
        panic!("quarantine must fall back to the seed")
    };
    assert_eq!(skill_version, 1);
    drop(workspace);
}

#[test]
fn duplicate_activation_and_reactivation_after_quarantine_are_rejected() {
    let _registry = REGISTRY.lock().unwrap_or_else(|error| error.into_inner());
    let data = tempfile::tempdir().unwrap();
    activate(data.path());
    let mut store = LifecycleStore::open(data.path()).unwrap();
    assert!(store.activate(REPO_CI_COMPLIANCE, 2, 0.5, 1).is_err());
    store
        .record_execution(REPO_CI_COMPLIANCE, 2, ResultStatus::FallbackRequired)
        .unwrap();
    assert!(store.activate(REPO_CI_COMPLIANCE, 2, 0.5, 1).is_err());
    assert_eq!(
        store.health(REPO_CI_COMPLIANCE, 2).unwrap().unwrap().state,
        LifecycleState::Quarantined
    );
}
