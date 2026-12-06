use std::fs;
use std::time::Duration;

use serde_json::{Value, json};
use tracejit_ingest::{
    Capability, DepEvidence, ToolEvent, Trace, TraceOutcome, TraceVault, ingest_file, redact_value,
    slice,
};

fn trace(capability: Capability) -> Trace {
    Trace {
        schema_version: 1,
        task_family: "repo_ci_compliance".into(),
        host: "codex_cli".into(),
        params: json!({"workspace_root":".","params":{}}),
        events: vec![ToolEvent {
            seq: 1,
            tool: "read_file".into(),
            capability,
            input: json!({"path":".github/workflows/ci.yml","token":"secret-value"}),
            output: json!({"content":"contents"}),
            success: true,
            dependencies: Vec::new(),
        }],
        final_output: Value::Null,
        outcome: TraceOutcome::Success,
    }
}

#[test]
fn redaction_is_recursive() {
    let value = redact_value(&json!({"outer":{"api_key":"abcd"},"text":"Bearer abc.def"}));
    assert_eq!(value["outer"]["api_key"], "<redacted>");
    assert_eq!(value["text"], "Bearer <redacted>");
}

#[test]
fn slicing_never_deletes_unknown_dependencies_or_writes() {
    let mut input = trace(Capability::FileRead);
    input.events[0].dependencies = vec![DepEvidence::UnknownDep {
        reason: "log is ambiguous".into(),
    }];
    input.events.push(ToolEvent {
        seq: 2,
        tool: "write_file".into(),
        capability: Capability::FileWrite,
        input: json!({}),
        output: json!({}),
        success: true,
        dependencies: Vec::new(),
    });
    let report = slice(&input);
    assert_eq!(report.status, "rejected");
    assert!(report.removable.is_empty());
    assert_eq!(report.retained.len(), 2);
}

#[test]
fn codex_jsonl_shell_is_not_misclassified_as_read_only() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("codex.jsonl");
    let records = [
        json!({"payload":{"type":"user_message","message":"inspect CI"}}),
        json!({"payload":{"type":"function_call","call_id":"1","name":"shell","arguments":"{\"command\":\"Get-Content Cargo.toml\"}"}}),
        json!({"payload":{"type":"function_call_output","call_id":"1","output":"{\"success\":true}"}}),
    ];
    fs::write(
        &path,
        records
            .iter()
            .map(|record| record.to_string())
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    let parsed = ingest_file(&path).unwrap();
    assert_eq!(parsed.events[0].capability, Capability::ProcessExec);
    assert_eq!(slice(&parsed).status, "rejected");
}

#[test]
fn encrypted_storage_authenticates_data_and_expires_old_process_data() {
    let directory = tempfile::tempdir().unwrap();
    let storage = directory.path().join("vault");
    let vault = TraceVault::open_ephemeral(&storage, Duration::from_secs(900)).unwrap();
    let summary = vault.insert(&trace(Capability::FileRead)).unwrap();
    let path = storage.join(format!("{}.json", summary.trace_id));
    let on_disk = fs::read_to_string(&path).unwrap();
    assert!(!on_disk.contains("secret-value"));
    assert_eq!(
        vault.get(&summary.trace_id).unwrap().events[0].input["token"],
        "<redacted>"
    );
    let mut envelope: Value = serde_json::from_str(&on_disk).unwrap();
    envelope["ciphertext"] = Value::String("00".into());
    fs::write(&path, envelope.to_string()).unwrap();
    assert!(
        vault
            .get(&summary.trace_id)
            .unwrap_err()
            .contains("authentication")
    );
    fs::write(&path, on_disk).unwrap();
    let new_process = TraceVault::open_ephemeral(&storage, Duration::from_secs(900)).unwrap();
    assert!(new_process.get(&summary.trace_id).is_err());
    let mut expired: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    expired["expires_at_unix"] = json!(1);
    fs::write(&path, expired.to_string()).unwrap();
    assert!(new_process.list().unwrap().is_empty());
    assert!(!path.exists());
}

#[test]
fn codex_jsonl_handles_utf8_bom_failures_exit_codes_and_truncation() {
    let directory = tempfile::tempdir().unwrap();

    // 1. UTF-8 BOM + successful trace
    let bom_path = directory.path().join("bom.jsonl");
    let bom_body = format!(
        "\u{FEFF}{}\n{}\n{}\n",
        json!({"payload":{"type":"user_message","message":"read manifest"}}),
        json!({"payload":{"type":"function_call","call_id":"1","name":"read_file","arguments":"{\"path\":\"Cargo.toml\"}"}}),
        json!({"payload":{"type":"function_call_output","call_id":"1","output":"{\"success\":true}"}})
    );
    fs::write(&bom_path, bom_body.as_bytes()).unwrap();
    let parsed_bom = ingest_file(&bom_path).unwrap();
    assert_eq!(parsed_bom.outcome, TraceOutcome::Success);
    assert_eq!(parsed_bom.task_family, "codex.read-manifest");

    // 2. Failure event (turn.failed / error / status=failed)
    let failed_path = directory.path().join("failed.jsonl");
    let failed_body = [
        json!({"payload":{"type":"user_message","message":"check build"}}).to_string(),
        json!({"payload":{"type":"function_call","call_id":"1","name":"shell","arguments":"{\"command\":\"cargo check\"}"}}).to_string(),
        json!({"payload":{"type":"function_call_output","call_id":"1","output":"{\"exit_code\":101,\"error\":\"compile failed\"}"}}).to_string(),
        json!({"type":"turn.failed","error":{"message":"build failed"}}).to_string(),
    ]
    .join("\n");
    fs::write(&failed_path, failed_body).unwrap();
    let parsed_failed = ingest_file(&failed_path).unwrap();
    assert!(!parsed_failed.events[0].success);
    assert_eq!(parsed_failed.outcome, TraceOutcome::Failure);

    // 3. Non-zero exit code / returncode without explicit turn.failed
    let nonzero_path = directory.path().join("nonzero.jsonl");
    let nonzero_body = [
        json!({"payload":{"type":"user_message","message":"run test"}}).to_string(),
        json!({"payload":{"type":"function_call","call_id":"1","name":"shell","arguments":"{\"command\":\"cargo test\"}"}}).to_string(),
        json!({"payload":{"type":"function_call_output","call_id":"1","output":"{\"returncode\":1,\"is_error\":false}"}}).to_string(),
    ]
    .join("\n");
    fs::write(&nonzero_path, nonzero_body).unwrap();
    let parsed_nonzero = ingest_file(&nonzero_path).unwrap();
    assert!(!parsed_nonzero.events[0].success);
    assert_eq!(parsed_nonzero.outcome, TraceOutcome::Failure);

    // 4. Cancelled status maps to non-success (Abandoned)
    let cancelled_path = directory.path().join("cancelled.jsonl");
    let cancelled_body = [
        json!({"payload":{"type":"user_message","message":"run check"}}).to_string(),
        json!({"payload":{"type":"response.failed","status":"cancelled"}}).to_string(),
    ]
    .join("\n");
    fs::write(&cancelled_path, cancelled_body).unwrap();
    let parsed_cancelled = ingest_file(&cancelled_path).unwrap();
    assert_eq!(parsed_cancelled.outcome, TraceOutcome::Abandoned);

    // 5. Truncated / malformed JSONL line must error
    let truncated_path = directory.path().join("truncated.jsonl");
    fs::write(
        &truncated_path,
        "{\"payload\":{\"type\":\"user_message\",\"message\":\"hi\"}}\n{\"payload\":{\"type\":",
    )
    .unwrap();
    assert!(
        ingest_file(&truncated_path)
            .unwrap_err()
            .contains("Invalid JSONL")
    );

    // 6. Incomplete tool call without output must error
    let incomplete_path = directory.path().join("incomplete.jsonl");
    fs::write(
        &incomplete_path,
        [
            json!({"payload":{"type":"user_message","message":"read file"}}).to_string(),
            json!({"payload":{"type":"function_call","call_id":"1","name":"read_file","arguments":"{}"}}).to_string(),
        ]
        .join("\n"),
    )
    .unwrap();
    assert!(
        ingest_file(&incomplete_path)
            .unwrap_err()
            .contains("incomplete tool call")
    );
}
