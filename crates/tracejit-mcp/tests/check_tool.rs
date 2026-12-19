use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use tracejit_mcp::serve_check_stdio_with_recorder;
use tracejit_vm::stats::{RunRecord, RunRecorder, RunSource, RunStatus};

#[test]
fn check_server_exposes_one_read_only_tool_with_engine_results() {
    let workspace = tempfile::tempdir().unwrap();
    let workflows = workspace.path().join(".github/workflows");
    fs::create_dir_all(&workflows).unwrap();
    fs::write(workflows.join("ci.yml"), "on: [push]\njobs: {}\n").unwrap();
    let invalid_config = tempfile::tempdir().unwrap();
    fs::write(
        invalid_config.path().join(".tracejit.toml"),
        "private-config = true",
    )
    .unwrap();
    let state = tempfile::tempdir().unwrap();
    let stats = state.path().join("private-history.jsonl");
    let call = |id, root: &Path, check: &str| {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": "tracejit_check",
                "arguments": {"workspace_root": root, "checks": [check]}
            }
        })
    };
    let missing = workspace.path().join("private-missing-root");
    let requests = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        call(3, workspace.path(), "ci.required_triggers"),
        call(4, workspace.path(), "ci.private-unknown"),
        call(5, workspace.path(), "ci.required_workflows"),
        call(6, invalid_config.path(), "ci.required_workflows"),
        call(7, workspace.path(), "cargo.preflight"),
        call(8, &missing, "ci.required_workflows"),
        call(
            9,
            Path::new("private-relative-root"),
            "ci.required_workflows",
        ),
    ]
    .iter()
    .map(Value::to_string)
    .collect::<Vec<_>>()
    .join("\n");

    let mut output = Vec::new();
    serve_check_stdio_with_recorder(
        &mut requests.as_bytes(),
        &mut output,
        &RunRecorder::at(&stats),
    )
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    assert!(!output.contains("private-history.jsonl"));
    for stats_field in ["failed_check_ids", "schema_version", "repository"] {
        assert!(!output.contains(&format!("\"{stats_field}\":")));
    }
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
    assert_eq!(result["structuredContent"]["checks_failed"], 1);
    assert_eq!(result["structuredContent"]["results"][0]["status"], "fail");
    assert!(
        result["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("1 失败")
    );
    assert_eq!(
        responses[4]["result"]["structuredContent"]["checks_passed"],
        1
    );
    for (index, message) in [
        (3, "invalid check selection"),
        (5, "invalid check configuration"),
        (7, "cannot open workspace root"),
        (8, "workspace_root must be an absolute path"),
    ] {
        let error = &responses[index]["result"];
        assert_eq!(error["isError"], true);
        assert_eq!(error["structuredContent"]["status"], "error");
        assert!(
            error["structuredContent"]["error"]
                .as_str()
                .unwrap()
                .contains(message),
            "{error}"
        );
    }
    let execution_error = &responses[6]["result"];
    assert_eq!(execution_error["isError"], true);
    assert_eq!(execution_error["structuredContent"]["status"], "error");
    assert_eq!(execution_error["structuredContent"]["checks_errored"], 1);
    assert_eq!(
        execution_error["structuredContent"]["results"][0]["status"],
        "error"
    );

    let text = fs::read_to_string(stats).unwrap();
    let records: Vec<RunRecord> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let root = workspace.path().canonicalize().unwrap();
    let invalid_root = invalid_config.path().canonicalize().unwrap();
    let expected = [
        (
            RunStatus::Failed,
            Some(root.as_path()),
            &["ci.required_triggers"][..],
        ),
        (RunStatus::Error, Some(root.as_path()), &[][..]),
        (RunStatus::Passed, Some(root.as_path()), &[][..]),
        (RunStatus::Error, Some(invalid_root.as_path()), &[][..]),
        (RunStatus::Error, Some(root.as_path()), &[][..]),
        (RunStatus::Error, None, &[][..]),
    ];
    assert_eq!(records.len(), expected.len());
    for (record, (status, root, ids)) in records.iter().zip(expected) {
        let repository = Path::new(&record.repository);
        assert!(repository.is_absolute());
        if let Some(root) = root {
            assert_eq!(repository, root);
        }
        assert_eq!(record.source, RunSource::Mcp);
        assert_eq!(record.mode, "check");
        assert_eq!(record.status, status);
        assert_eq!(record.failed_check_ids, ids);
        assert_eq!(record.reason_code, None);
    }
    for private in [
        "private-",
        "ci.yml",
        "pull_request",
        "unable to check",
        "unknown field",
    ] {
        assert!(!text.contains(private), "{text}");
    }
}
