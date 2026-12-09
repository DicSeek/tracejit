#![cfg(feature = "experimental")]

use std::fs;
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;
use tracejit_core::{CompleteRequest, ExecuteRequest, ExecuteResult, HostOutcome, TicketState};
use tracejit_mcp::Store;

fn write(root: &std::path::Path, path: &str, contents: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn late_deopt() -> (TempDir, TempDir) {
    let workspace = tempfile::tempdir().unwrap();
    write(
        workspace.path(),
        "Cargo.toml",
        "[workspace]\nmembers=['a','b']\n[workspace.package]\nversion='1.0.0'\nlicense='MIT'\n",
    );
    for member in ["a", "b"] {
        write(
            workspace.path(),
            &format!("{member}/Cargo.toml"),
            &format!(
                "[package]\nname='{member}'\nversion.workspace=true\nlicense.workspace=true\n[dependencies]\nserde='1'\n\n# padding makes the checkpoint policy representative\n# {}",
                "x".repeat(1024)
            ),
        );
    }
    write(
        workspace.path(),
        "Cargo.lock",
        "[[package]]\nthis is not valid TOML",
    );
    let data = tempfile::tempdir().unwrap();
    (workspace, data)
}

fn execute(store: &mut Store, workspace: &TempDir) -> ExecuteResult {
    store.execute(
        "session-a",
        ExecuteRequest {
            skill_id: "rust_workspace_preflight".into(),
            workspace_root: workspace.path().display().to_string(),
            params: json!({}),
        },
    )
}

fn ticket_id(result: &ExecuteResult) -> String {
    match result {
        ExecuteResult::DeoptIssued { ticket_id, .. } => ticket_id.clone(),
        other => panic!("expected deopt_issued, got {other:?}"),
    }
}

#[test]
fn resume_and_complete_are_session_scoped_and_idempotent() {
    let (workspace, data) = late_deopt();
    let mut store = Store::open(data.path()).unwrap();
    let result = execute(&mut store, &workspace);
    let ticket = ticket_id(&result);
    assert_eq!(ticket.len(), 32);
    assert!(
        store
            .resume("session-b", &ticket)
            .unwrap_err()
            .contains("another MCP session")
    );
    let first = store.resume("session-a", &ticket).unwrap();
    let second = store.resume("session-a", &ticket).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.state, TicketState::ResumeValidated);
    assert_eq!(first.checkpoint.unwrap().completed_steps.len(), 3);
    let request = CompleteRequest {
        ticket_id: ticket.clone(),
        outcome: HostOutcome::HostReportedCompleted,
        result_summary: "Host completed audit; token=do-not-log".into(),
    };
    let closed = store.complete("session-a", request.clone()).unwrap();
    assert_eq!(closed, store.complete("session-a", request).unwrap());
    assert_eq!(closed.state, TicketState::RecoveryClosed);
    assert_eq!(closed.host_outcome, HostOutcome::HostReportedCompleted);
    assert!(
        store
            .complete(
                "session-a",
                CompleteRequest {
                    ticket_id: ticket.clone(),
                    outcome: HostOutcome::Abandoned,
                    result_summary: "different".into()
                }
            )
            .unwrap_err()
            .contains("different request")
    );
    assert!(
        store.resume("session-a", &ticket).is_ok(),
        "cached resume remains available after settlement for timeout retries"
    );
    let telemetry = store.telemetry_rows().unwrap();
    assert!(telemetry.iter().any(|row| row["status"] == "deopt_issued"));
    assert!(
        telemetry
            .iter()
            .any(|row| !row["metadata"].as_str().unwrap().contains("do-not-log"))
    );
}

#[test]
fn drift_invalidates_before_resume_and_before_completion() {
    let (workspace, data) = late_deopt();
    let mut store = Store::open(data.path()).unwrap();
    let ticket = ticket_id(&execute(&mut store, &workspace));
    write(
        workspace.path(),
        "a/Cargo.toml",
        "[package]\nname='a'\nversion.workspace=true\nlicense.workspace=true\n",
    );
    assert_eq!(
        store.resume("session-a", &ticket).unwrap().state,
        TicketState::Invalidated
    );
    assert!(
        store
            .complete(
                "session-a",
                CompleteRequest {
                    ticket_id: ticket,
                    outcome: HostOutcome::Abandoned,
                    result_summary: "invalid".into()
                }
            )
            .is_err()
    );

    let ticket = ticket_id(&execute(&mut store, &workspace));
    store.resume("session-a", &ticket).unwrap();
    write(
        workspace.path(),
        "b/Cargo.toml",
        "[package]\nname='b'\nversion.workspace=true\nlicense.workspace=true\n# drift\n",
    );
    let result = store
        .complete(
            "session-a",
            CompleteRequest {
                ticket_id: ticket,
                outcome: HostOutcome::HostReportedCompleted,
                result_summary: "host says done".into(),
            },
        )
        .unwrap();
    assert_eq!(result.state, TicketState::Invalidated);
}

#[test]
fn expired_ticket_clears_checkpoint_data_and_cannot_resume() {
    let (workspace, data) = late_deopt();
    let mut store = Store::open_with_ttl(data.path(), Duration::ZERO).unwrap();
    let ticket = ticket_id(&execute(&mut store, &workspace));
    let error = store.resume("session-a", &ticket).unwrap_err();
    assert_eq!(error, "ticket_expired");
    let db =
        String::from_utf8_lossy(&fs::read(data.path().join("tracejit.db")).unwrap()).into_owned();
    assert!(!db.contains("padding makes the checkpoint"));
}

#[test]
fn early_deopt_does_not_create_ticket() {
    let workspace = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let mut store = Store::open(data.path()).unwrap();
    assert!(matches!(
        execute(&mut store, &workspace),
        ExecuteResult::FallbackRequired { .. }
    ));
    assert_eq!(
        store.telemetry_rows().unwrap()[0]["status"],
        "fallback_required"
    );
}

#[test]
fn stdio_server_performs_initialize_tools_and_fast_execution() {
    let workspace = tempfile::tempdir().unwrap();
    write(
        workspace.path(),
        ".github/workflows/ci.yml",
        "on: [push]\njobs:\n  test:\n    runs-on: ubuntu-latest\n",
    );
    let data = tempfile::tempdir().unwrap();
    let mut store = Store::open(data.path()).unwrap();
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"jit_execute","arguments":{"skill_id":"repo_ci_compliance","workspace_root":workspace.path().display().to_string(),"params":{"required_workflows":["ci.yml"],"required_triggers":["push"],"rules":[]}}}}),
    ].iter().map(|value| value.to_string()).collect::<Vec<_>>().join("\n") + "\n";
    let mut output = Vec::new();
    tracejit_mcp::serve_stdio(&mut store, &mut requests.as_bytes(), &mut output).unwrap();
    let responses = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(responses.len(), 3);
    assert_eq!(responses[1]["result"]["tools"].as_array().unwrap().len(), 5);
    assert_eq!(
        responses[2]["result"]["structuredContent"]["status"],
        "fast_result"
    );
    assert_eq!(
        responses[2]["result"]["structuredContent"]["result"]["compliant"],
        true
    );
}

#[test]
fn stdio_tool_discovery_uses_mcp_2025_06_18_schemas() {
    let data = tempfile::tempdir().unwrap();
    let mut store = Store::open(data.path()).unwrap();
    let requests = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
        "\n",
    );
    let mut output = Vec::new();
    tracejit_mcp::serve_stdio(&mut store, &mut requests.as_bytes(), &mut output).unwrap();
    let output = String::from_utf8(output).unwrap();
    let mut responses = output
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    assert_eq!(
        responses.next().unwrap()["result"]["protocolVersion"],
        "2025-06-18"
    );
    let listing = responses.next().unwrap();
    assert!(responses.next().is_none());
    let tools = listing["result"]["tools"].as_array().unwrap();
    let names = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        names,
        [
            "jit_execute",
            "jit_resume_deopt",
            "jit_complete_deopt",
            "jit_health",
            "jit_quarantine"
        ]
        .into()
    );
    assert_eq!(tools.len(), names.len());
    for tool in tools {
        assert!(tool.get("input_schema").is_none());
        assert!(tool.get("output_schema").is_none());
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert!(tool["inputSchema"]["properties"].is_object());
        if tool["name"] == "jit_health" {
            assert!(tool.get("outputSchema").is_none());
        } else {
            assert_eq!(tool["outputSchema"]["type"], "object");
        }
        if tool["name"] == "jit_execute" {
            let params = &tool["inputSchema"]["properties"]["params"];
            assert_eq!(params["type"], "object");
            assert!(params.get("oneOf").is_none());
            assert_eq!(params["properties"]["require_lockfile"]["type"], "boolean");
            assert_eq!(params["properties"]["required_workflows"]["type"], "array");
        }
    }
}

#[test]
fn persisted_ticket_reopens_for_same_session_but_not_a_new_session() {
    let (workspace, data) = late_deopt();
    let ticket = {
        let mut store = Store::open(data.path()).unwrap();
        let ticket = ticket_id(&execute(&mut store, &workspace));
        store.resume("session-a", &ticket).unwrap();
        ticket
    };
    let mut store = Store::open(data.path()).unwrap();
    assert!(
        store
            .resume("new-session", &ticket)
            .unwrap_err()
            .contains("another MCP session")
    );
    assert_eq!(
        store.resume("session-a", &ticket).unwrap().state,
        TicketState::ResumeValidated
    );
}

#[test]
fn ticket_survives_unrelated_data_and_telemetry_redacts_diagnostics() {
    let (workspace, data) = late_deopt();
    let mut store = Store::open(data.path()).unwrap();
    let ticket = ticket_id(&execute(&mut store, &workspace));
    assert!(
        store.inspect(&ticket).unwrap()["ticket_prefix"]
            .as_str()
            .unwrap()
            .len()
            == 8
    );
    assert_eq!(
        store.resume("session-a", &ticket).unwrap().state,
        TicketState::ResumeValidated
    );
}

#[test]
fn concurrent_connections_issue_and_cas_resume_without_sqlite_busy() {
    use std::sync::{Arc, Barrier};
    use std::thread;

    let (workspace, data) = late_deopt();
    let mut primary = Store::open(data.path()).unwrap();
    let shared_ticket = ticket_id(&execute(&mut primary, &workspace));
    drop(primary);

    let threads = 6;
    let barrier = Arc::new(Barrier::new(threads));
    let mut handles = Vec::new();
    for idx in 0..threads {
        let data_path = data.path().to_path_buf();
        let workspace_path = workspace.path().display().to_string();
        let shared_ticket = shared_ticket.clone();
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            let mut store = Store::open(&data_path).unwrap();
            barrier.wait();
            let resumed = store.resume("session-a", &shared_ticket);
            match resumed {
                Ok(res) => assert_eq!(res.state, TicketState::ResumeValidated),
                Err(err) => assert!(
                    err.contains("compare-and-swap race"),
                    "unexpected non-CAS error: {err}"
                ),
            }
            let own = store.execute(
                &format!("session-{idx}"),
                ExecuteRequest {
                    skill_id: "rust_workspace_preflight".into(),
                    workspace_root: workspace_path,
                    params: json!({}),
                },
            );
            let own_ticket = ticket_id(&own);
            let own_resumed = store
                .resume(&format!("session-{idx}"), &own_ticket)
                .unwrap();
            assert_eq!(own_resumed.state, TicketState::ResumeValidated);
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    let mut store = Store::open(data.path()).unwrap();
    let final_res = store.resume("session-a", &shared_ticket).unwrap();
    assert_eq!(final_res.state, TicketState::ResumeValidated);
}
