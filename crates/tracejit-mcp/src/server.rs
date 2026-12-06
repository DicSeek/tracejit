use std::io::{BufRead, Write};

use rand::Rng;
use serde_json::{Value, json};
use tracejit_core::{CompleteRequest, ExecuteRequest, TicketRequest, ToolInfo};
use tracejit_vm::ir;

use crate::Store;

pub fn serve_stdio(
    store: &mut Store,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<(), String> {
    let mut session_id: Option<String> = None;
    loop {
        let mut line = String::new();
        match input.read_line(&mut line) {
            Ok(0) => return Ok(()),
            Ok(_) => {}
            Err(error) => return Err(format!("Cannot read MCP stdio request: {error}")),
        }
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(error) => {
                write_message(
                    output,
                    &json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": error.to_string()}}),
                )?;
                continue;
            }
        };
        let id = request.get("id").cloned();
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if method == "notifications/initialized" || method == "notifications/cancelled" {
            continue;
        }
        let response = match (id, method) {
            (Some(id), "initialize") => {
                session_id = Some(format!(
                    "{}:{:016x}",
                    std::process::id(),
                    rand::rng().random::<u64>()
                ));
                json!({"jsonrpc": "2.0", "id": id, "result": {"protocolVersion": "2025-06-18", "capabilities": {"tools": {"listChanged": false}}, "serverInfo": {"name": "tracejit", "version": env!("CARGO_PKG_VERSION")}, "instructions": "Run deterministic read-only repository preflights. Treat fallback as a fresh host task; a closed recovery is not proof of task success."}})
            }
            (Some(id), "ping") => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            (Some(id), "tools/list") => {
                json!({"jsonrpc": "2.0", "id": id, "result": {"tools": tool_definitions()}})
            }
            (Some(id), "tools/call") => {
                let Some(session_id) = session_id.as_deref() else {
                    write_message(
                        output,
                        &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32002, "message": "initialize must be called before tools/call"}}),
                    )?;
                    continue;
                };
                let name = request
                    .pointer("/params/name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let arguments = request
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let result = match name {
                    "jit_execute" => serde_json::from_value::<ExecuteRequest>(arguments)
                        .map_err(|error| error.to_string())
                        .and_then(|request| {
                            serde_json::to_value(store.execute(session_id, request))
                                .map_err(|error| error.to_string())
                        }),
                    "jit_resume_deopt" => serde_json::from_value::<TicketRequest>(arguments)
                        .map_err(|error| error.to_string())
                        .and_then(|request| {
                            store
                                .resume(session_id, &request.ticket_id)
                                .and_then(|result| {
                                    serde_json::to_value(result).map_err(|error| error.to_string())
                                })
                        }),
                    "jit_complete_deopt" => serde_json::from_value::<CompleteRequest>(arguments)
                        .map_err(|error| error.to_string())
                        .and_then(|request| {
                            store.complete(session_id, request).and_then(|result| {
                                serde_json::to_value(result).map_err(|error| error.to_string())
                            })
                        }),
                    "jit_health" => serde_json::from_value::<HealthRequest>(arguments)
                        .map_err(|error| error.to_string())
                        .and_then(|request| {
                            store.health(&request.skill_id).and_then(|health| {
                                serde_json::to_value(health).map_err(|error| error.to_string())
                            })
                        }),
                    "jit_quarantine" => serde_json::from_value::<QuarantineRequest>(arguments)
                        .map_err(|error| error.to_string())
                        .and_then(|request| {
                            if request.version < 2 {
                                return Err(
                                    "Only evolved skill versions can be quarantined.".into()
                                );
                            }
                            store
                                .quarantine(&request.skill_id, request.version)
                                .and_then(|health| {
                                    serde_json::to_value(health).map_err(|error| error.to_string())
                                })
                        }),
                    _ => Err(format!("Unknown tool: {name}")),
                };
                match result {
                    Ok(value) => json!({"jsonrpc": "2.0", "id": id, "result": tool_result(value)}),
                    Err(message) => {
                        let code = protocol_error_code(&message);
                        let diagnostic = crate::security::redact(&message);
                        let value = json!({"status": "protocol_error", "code": code, "diagnostic": diagnostic});
                        json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": diagnostic}], "structuredContent": value, "isError": true}})
                    }
                }
            }
            (Some(id), _) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}})
            }
            (None, _) => continue,
        };
        write_message(output, &response)?;
    }
}

fn write_message(output: &mut impl Write, value: &Value) -> Result<(), String> {
    serde_json::to_writer(&mut *output, value).map_err(|error| error.to_string())?;
    output
        .write_all(b"\n")
        .and_then(|_| output.flush())
        .map_err(|error| error.to_string())
}

fn object_schema(properties: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
}

fn tool_result(value: Value) -> Value {
    let mut result = json!({
        "content": [{"type": "text", "text": serde_json::to_string_pretty(&value).unwrap_or_default()}],
        "isError": false
    });
    // MCP structuredContent is an object. Health snapshots remain JSON arrays in text content.
    if value.is_object() {
        result["structuredContent"] = value;
    }
    result
}

fn output_schema(success: Value) -> Value {
    let error = object_schema(
        json!({
            "status": {"const": "protocol_error"},
            "code": {"type": "string"},
            "diagnostic": {"type": "string"}
        }),
        &["status", "code", "diagnostic"],
    );
    json!({"type": "object", "anyOf": [success, error]})
}

fn execute_params_schema() -> Value {
    // Give model providers an explicit object schema. The VM enforces the
    // narrower schema, including required fields, for the selected skill.
    let properties = ir::all_skills()
        .into_iter()
        .flat_map(|skill| {
            skill.input_schema["properties"]
                .as_object()
                .expect("built-in skill input schema must declare properties")
                .clone()
        })
        .collect::<serde_json::Map<String, Value>>();
    let mut schema = object_schema(Value::Object(properties), &[]);
    schema["description"] = json!(
        "For rust_workspace_preflight, use require_lockfile, expected_version or expected_license as needed. \
         For repo_ci_compliance, provide required_workflows, required_triggers and rules. \
         Use only fields for the selected skill."
    );
    schema
}

pub fn tool_definitions() -> Vec<ToolInfo> {
    vec![
        ToolInfo {
            name: "jit_execute".into(),
            description: "Execute an audited deterministic read-only repository skill. Returns fast_result, fallback_required, deopt_issued, execution_error, invalid_params, or capability_denied. Business check failures are normal fast results.".into(),
            input_schema: object_schema(json!({"skill_id": {"type": "string", "enum": [tracejit_core::RUST_WORKSPACE_PREFLIGHT, tracejit_core::REPO_CI_COMPLIANCE]}, "workspace_root": {"type": "string", "description": "Absolute path to the repository root"}, "params": execute_params_schema()}), &["skill_id", "workspace_root", "params"]),
            output_schema: Some(output_schema(json!({"type": "object", "required": ["status"], "properties": {"status": {"enum": ["fast_result", "fallback_required", "deopt_issued", "execution_error", "invalid_params", "capability_denied"]}}}))),
        },
        ToolInfo {
            name: "jit_resume_deopt".into(),
            description: "Validate ticket session, scope, TTL, and dependency fingerprints; return idempotent logical checkpoints and remaining goals. Never treat these summaries as an OS snapshot.".into(),
            input_schema: object_schema(json!({"ticket_id": {"type": "string", "pattern": "^[0-9a-f]{32}$"}}), &["ticket_id"]),
            output_schema: Some(output_schema(object_schema(json!({"state": {"type": "string"}, "checkpoint": {"type": ["object", "null"]}, "remaining_goals": {"type": "array"}, "contract": {"type": "object"}, "diagnostic": {"type": ["string", "null"]}}), &["state", "checkpoint", "remaining_goals", "contract", "diagnostic"]))),
        },
        ToolInfo {
            name: "jit_complete_deopt".into(),
            description: "Idempotently settle host recovery after rechecking recorded dependencies. RecoveryClosed is protocol settlement, not proof that the host result is correct.".into(),
            input_schema: object_schema(json!({"ticket_id": {"type": "string", "pattern": "^[0-9a-f]{32}$"}, "outcome": {"type": "string", "enum": ["host_reported_completed", "oracle_validated", "host_reported_failed", "abandoned"]}, "result_summary": {"type": "string", "maxLength": 4096}}), &["ticket_id", "outcome", "result_summary"]),
            output_schema: Some(output_schema(object_schema(json!({"state": {"enum": ["recovery_closed", "invalidated"]}, "host_outcome": {"type": "string"}, "diagnostic": {"type": "string"}}), &["state", "host_outcome", "diagnostic"]))),
        },
        ToolInfo {
            name: "jit_health".into(),
            description: "Read persistent activation, execution counters, Deopt rate, and quarantine state for every evolved version of a skill. Returns a JSON array in text content.".into(),
            input_schema: object_schema(json!({"skill_id": {"type": "string", "enum": [tracejit_core::RUST_WORKSPACE_PREFLIGHT, tracejit_core::REPO_CI_COMPLIANCE]}}), &["skill_id"]),
            output_schema: None,
        },
        ToolInfo {
            name: "jit_quarantine".into(),
            description: "Persistently quarantine an active evolved version. The change is shared with CLI and future MCP processes and cannot be reversed by activation.".into(),
            input_schema: object_schema(json!({"skill_id": {"type": "string", "enum": [tracejit_core::RUST_WORKSPACE_PREFLIGHT, tracejit_core::REPO_CI_COMPLIANCE]}, "version": {"type": "integer", "minimum": 2}}), &["skill_id", "version"]),
            output_schema: Some(output_schema(json!({"type": "object", "required": ["skill_id", "version", "state"], "properties": {"state": {"const": "quarantined"}}}))),
        },
    ]
}

fn protocol_error_code(message: &str) -> &'static str {
    if message == "ticket_expired" || message.contains("state expired") {
        "ticket_expired"
    } else if message.contains("another MCP session") {
        "wrong_session"
    } else if message.contains("different request") {
        "conflicting_request"
    } else if message.contains("not found") {
        "ticket_not_found"
    } else if message.contains("not allowed") {
        "invalid_state"
    } else if message.contains("Invalid") || message.contains("schema") {
        "invalid_params"
    } else {
        "recovery_protocol_error"
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct HealthRequest {
    skill_id: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct QuarantineRequest {
    skill_id: String,
    version: u32,
}
