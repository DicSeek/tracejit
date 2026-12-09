use std::fs;

use serde_json::{Value, json};
use tracejit_mcp::serve_check_stdio;

#[test]
fn check_server_exposes_one_read_only_tool_with_engine_results() {
    let workspace = tempfile::tempdir().unwrap();
    let workflows = workspace.path().join(".github/workflows");
    fs::create_dir_all(&workflows).unwrap();
    fs::write(workflows.join("ci.yml"), "on: [push]\njobs: {}\n").unwrap();
    let requests = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "tracejit_check",
                "arguments": {
                    "workspace_root": workspace.path(),
                    "checks": ["ci.required_triggers"]
                }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "tracejit_check",
                "arguments": {"workspace_root": workspace.path(), "checks": ["ci.unknown"]}
            }
        }),
    ]
    .iter()
    .map(Value::to_string)
    .collect::<Vec<_>>()
    .join("\n");

    let mut output = Vec::new();
    serve_check_stdio(&mut requests.as_bytes(), &mut output).unwrap();
    let output = String::from_utf8(output).unwrap();
    let responses = output
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "tracejit_check");
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);

    let result = &responses[2]["result"];
    assert_eq!(result["isError"], false);
    assert_eq!(result["structuredContent"]["checks_run"], 1);
    assert_eq!(result["structuredContent"]["checks_passed"], 0);
    assert!(
        result["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("FAIL 1/1")
    );
    let error = &responses[3]["result"];
    assert_eq!(error["isError"], true);
    assert_eq!(error["structuredContent"]["status"], "error");
}
