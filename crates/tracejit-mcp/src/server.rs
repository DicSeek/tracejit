use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Value, json};
use tracejit_vm::check::check_and_record;
use tracejit_vm::stats::{RunRecorder, RunSource};

#[cfg(feature = "experimental")]
mod experimental;
#[cfg(feature = "experimental")]
pub use experimental::{serve_stdio, tool_definitions};

pub fn serve_check_stdio(input: &mut impl BufRead, output: &mut impl Write) -> Result<(), String> {
    serve_check(input, output, None)
}

/// Serve the default check tool with a caller-supplied local stats recorder.
pub fn serve_check_stdio_with_recorder(
    input: &mut impl BufRead,
    output: &mut impl Write,
    recorder: &RunRecorder,
) -> Result<(), String> {
    serve_check(input, output, Some(recorder))
}

fn serve_check(
    input: &mut impl BufRead,
    output: &mut impl Write,
    recorder: Option<&RunRecorder>,
) -> Result<(), String> {
    serve(
        input,
        output,
        "Run read-only repository checks.",
        || (),
        || {
            json!([{
                "name": "tracejit_check",
                "description": "Run deterministic, read-only checks on a local repository.",
                "inputSchema": object_schema(json!({
                    "workspace_root": {"type": "string", "description": "Absolute repository path"},
                    "checks": {"type": "array", "items": {"type": "string"}, "minItems": 1}
                }), &["workspace_root"]),
                "annotations": {"readOnlyHint": true, "openWorldHint": false}
            }])
        },
        |(), name, arguments| check_tool_result(name, arguments, recorder),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckRequest {
    workspace_root: PathBuf,
    checks: Option<Vec<String>>,
}

fn check_tool_result(name: &str, arguments: Value, recorder: Option<&RunRecorder>) -> Value {
    let result = (|| {
        if name != "tracejit_check" {
            return Err(format!("Unknown tool: {name}"));
        }
        let request: CheckRequest =
            serde_json::from_value(arguments).map_err(|error| error.to_string())?;
        if !request.workspace_root.is_absolute() {
            return Err("workspace_root must be an absolute path".into());
        }
        check_and_record(
            &request.workspace_root,
            None,
            request.checks.as_deref(),
            "check",
            RunSource::Mcp,
            recorder,
        )
        .map_err(|error| error.to_string())
    })();
    match result {
        Ok(report) => {
            let is_error = report.has_errors();
            json!({
                "content": [{"type": "text", "text": report.text(false)}],
                "structuredContent": report,
                "isError": is_error
            })
        }
        Err(error) => json!({
            "content": [{"type": "text", "text": error}],
            "structuredContent": {"status": "error", "error": error},
            "isError": true
        }),
    }
}

fn serve<S>(
    input: &mut impl BufRead,
    output: &mut impl Write,
    instructions: &str,
    new_session: impl Fn() -> S,
    tools: impl Fn() -> Value,
    mut call_tool: impl FnMut(&S, &str, Value) -> Value,
) -> Result<(), String> {
    let mut session = None;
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
                session = Some(new_session());
                json!({"jsonrpc": "2.0", "id": id, "result": {"protocolVersion": "2025-06-18", "capabilities": {"tools": {"listChanged": false}}, "serverInfo": {"name": "tracejit", "version": env!("CARGO_PKG_VERSION")}, "instructions": instructions}})
            }
            (Some(id), "ping") => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            (Some(id), "tools/list") => {
                json!({"jsonrpc": "2.0", "id": id, "result": {"tools": tools()}})
            }
            (Some(id), "tools/call") => {
                let Some(session) = session.as_ref() else {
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
                let result = call_tool(session, name, arguments);
                json!({"jsonrpc": "2.0", "id": id, "result": result})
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
