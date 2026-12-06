mod redact;
mod vault;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use redact::{redact_text, redact_value};
pub use vault::{TraceListing, TraceVault};

#[derive(Default)]
pub struct MemoryTraces {
    traces: BTreeMap<String, Trace>,
}

impl MemoryTraces {
    pub fn insert(&mut self, trace: Trace) -> Result<String, String> {
        validate_trace(&trace)?;
        let id = format!("memory_{}", self.traces.len() + 1);
        self.traces.insert(id.clone(), trace);
        Ok(id)
    }

    pub fn get(&self, id: &str) -> Result<&Trace, String> {
        self.traces
            .get(id)
            .ok_or_else(|| "Unknown in-memory trace id.".into())
    }

    pub fn values(&self) -> impl Iterator<Item = &Trace> {
        self.traces.values()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TraceStoreConfig {
    pub ttl: Duration,
}

impl Default for TraceStoreConfig {
    fn default() -> Self {
        Self {
            ttl: Duration::from_secs(900),
        }
    }
}

pub const TRACE_SCHEMA_VERSION: u32 = 1;
pub const GATE_STATUS: &str = "Gate 2 implements encrypted trace ingestion and conservative dependency analysis. Candidates require replay, counterexamples, and human approval before activation.";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DepEvidence {
    ObservedRef {
        source_seq: u32,
        field_path: Option<String>,
    },
    InferredDep {
        source_seq: u32,
        confidence: f32,
        rationale: String,
    },
    UnknownDep {
        reason: String,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum TraceOutcome {
    Success,
    Failure,
    Abandoned,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    FileRead,
    GitRead,
    DirectoryList,
    ModelCall,
    ProcessExec,
    NetworkRead,
    FileWrite,
    Unknown,
}

impl Capability {
    pub fn is_read_only(self) -> bool {
        matches!(
            self,
            Self::FileRead | Self::GitRead | Self::DirectoryList | Self::ModelCall
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolEvent {
    pub seq: u32,
    pub tool: String,
    pub capability: Capability,
    pub input: Value,
    pub output: Value,
    pub success: bool,
    #[serde(default)]
    pub dependencies: Vec<DepEvidence>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Trace {
    pub schema_version: u32,
    pub task_family: String,
    pub host: String,
    pub params: Value,
    pub events: Vec<ToolEvent>,
    pub final_output: Value,
    pub outcome: TraceOutcome,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TraceSummary {
    pub trace_id: String,
    pub task_family: String,
    pub events: usize,
    pub outcome: TraceOutcome,
    pub expires_at_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SlicedStep {
    pub seq: u32,
    pub tool: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SliceReport {
    pub task_family: String,
    pub status: String,
    pub retained: Vec<SlicedStep>,
    pub removable: Vec<SlicedStep>,
    pub rejections: Vec<String>,
    pub notes: Vec<String>,
}

pub fn ingest_file(path: &Path) -> Result<Trace, String> {
    let bytes = fs::read(path).map_err(|error| format!("Cannot read trace: {error}"))?;
    let text = String::from_utf8(bytes).map_err(|_| "Trace must be UTF-8.".to_string())?;
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    let trace = match serde_json::from_str::<Value>(text) {
        Ok(value) if value.get("schema_version").is_some() => serde_json::from_value(value)
            .map_err(|error| format!("Invalid normalized trace: {error}"))?,
        Ok(_) => return Err("Normalized trace requires schema_version.".into()),
        Err(_) => parse_codex_jsonl(text)?,
    };
    validate_trace(&trace)?;
    Ok(redact_trace(trace))
}

pub fn validate_trace(trace: &Trace) -> Result<(), String> {
    if trace.schema_version != TRACE_SCHEMA_VERSION {
        return Err(format!(
            "Unsupported trace schema {}; expected {TRACE_SCHEMA_VERSION}.",
            trace.schema_version
        ));
    }
    if trace.task_family.trim().is_empty() || !trace.params.is_object() {
        return Err("task_family must be non-empty and params must be an object.".into());
    }
    if trace.events.len() > 4096 {
        return Err("A trace may contain at most 4096 events.".into());
    }
    let mut previous = 0;
    for event in &trace.events {
        if event.seq == 0 || event.seq <= previous {
            return Err("Event sequence numbers must be positive and strictly increasing.".into());
        }
        previous = event.seq;
        if event.tool.trim().is_empty() {
            return Err("Tool names must not be empty.".into());
        }
        for dependency in &event.dependencies {
            let source = match dependency {
                DepEvidence::ObservedRef { source_seq, .. }
                | DepEvidence::InferredDep { source_seq, .. } => Some(*source_seq),
                DepEvidence::UnknownDep { .. } => None,
            };
            if let Some(source) = source
                && (source == 0 || source >= event.seq)
            {
                return Err(format!(
                    "Event {} has a dependency that does not precede it.",
                    event.seq
                ));
            }
        }
    }
    Ok(())
}

pub fn slice(trace: &Trace) -> SliceReport {
    let mut retained = Vec::new();
    let mut removable = Vec::new();
    let mut rejections = Vec::new();
    let mut host_calls = 0;
    for event in &trace.events {
        let mut reasons: Vec<String> = Vec::new();
        if !event.success {
            rejections.push(format!(
                "Event {} did not complete successfully.",
                event.seq
            ));
        }
        if !event.capability.is_read_only() {
            rejections.push(format!(
                "Event {} uses unsupported non-read-only capability {:?}.",
                event.seq, event.capability
            ));
        }
        if event.capability == Capability::ModelCall {
            host_calls += 1;
            reasons.push("Model calls remain on the host and are not compiled.".into());
        }
        if event.dependencies.iter().any(|dependency| {
            matches!(
                dependency,
                DepEvidence::UnknownDep { .. } | DepEvidence::InferredDep { .. }
            )
        }) {
            reasons.push("Unknown or inferred dependencies cannot be silently deleted.".into());
        }
        if reasons.is_empty() && event.capability.is_read_only() {
            removable.push(SlicedStep {
                seq: event.seq,
                tool: event.tool.clone(),
                reason: "Candidate deterministic read; native replay is still required.".into(),
            });
        } else {
            retained.push(SlicedStep {
                seq: event.seq,
                tool: event.tool.clone(),
                reason: reasons.join(" "),
            });
        }
    }
    if removable.is_empty() {
        rejections.push("No deterministic read-only steps can be sliced.".into());
    }
    SliceReport {
        task_family: trace.task_family.clone(),
        status: if rejections.is_empty() {
            "candidate".into()
        } else {
            "rejected".into()
        },
        retained,
        removable,
        rejections,
        notes: vec![
            format!("{host_calls} model call(s) remain on the host; no semantic step is compiled."),
            "Only explicit observed references are treated as closed dependencies; inferred and unknown dependencies are retained.".into(),
            "This report is a proposal, not activation or proof of correctness.".into(),
        ],
    }
}

pub fn dependency_audit(trace: &Trace) -> BTreeMap<u32, Vec<DepEvidence>> {
    trace
        .events
        .iter()
        .map(|event| (event.seq, event.dependencies.clone()))
        .collect()
}

fn parse_codex_jsonl(text: &str) -> Result<Trace, String> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut events = Vec::new();
    let mut calls = BTreeMap::<String, (String, Value)>::new();
    let mut final_output = Value::Null;
    let mut task_family = "codex.unclassified".to_string();
    let mut outcome = TraceOutcome::Success;
    for (line_number, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let record: Value = serde_json::from_str(line)
            .map_err(|error| format!("Invalid JSONL on line {}: {error}", line_number + 1))?;
        if let Some(detected) = failure_outcome_for_record(&record) {
            outcome = merge_outcome(outcome, detected);
            if final_output == Value::Null
                && let Some(err_val) = record
                    .pointer("/payload/error")
                    .or_else(|| record.get("error"))
                    .or_else(|| record.pointer("/payload/message"))
                    .or_else(|| record.get("message"))
            {
                final_output = err_val.clone();
            }
        }
        let kind = record
            .pointer("/payload/type")
            .and_then(Value::as_str)
            .or_else(|| record.get("type").and_then(Value::as_str))
            .unwrap_or("");
        match kind {
            "user_message" => {
                if let Some(message) = record.pointer("/payload/message").and_then(Value::as_str)
                    && task_family == "codex.unclassified"
                {
                    task_family = format!("codex.{}", short_task_label(message));
                }
            }
            "function_call" => {
                let call_id = required_string(&record, "/payload/call_id")?;
                let name = required_string(&record, "/payload/name")?;
                let arguments = record
                    .pointer("/payload/arguments")
                    .and_then(Value::as_str)
                    .unwrap_or("{}");
                let input = serde_json::from_str(arguments).map_err(|error| {
                    format!(
                        "Invalid tool arguments on line {}: {error}",
                        line_number + 1
                    )
                })?;
                calls.insert(call_id, (name, input));
            }
            "function_call_output" => {
                let call_id = required_string(&record, "/payload/call_id")?;
                let (name, input) = calls.remove(&call_id).ok_or_else(|| {
                    format!(
                        "Tool output on line {} has no matching call.",
                        line_number + 1
                    )
                })?;
                let output = parse_tool_output(
                    record
                        .pointer("/payload/output")
                        .cloned()
                        .unwrap_or(Value::Null),
                );
                events.push(ToolEvent {
                    seq: events.len() as u32 + 1,
                    capability: capability_for(&name, &input),
                    success: output_success(&output),
                    tool: name,
                    input,
                    output,
                    dependencies: Vec::new(),
                });
            }
            "agent_message" => {
                if let Some(message) = record.pointer("/payload/message") {
                    final_output = message.clone();
                }
            }
            _ => {}
        }
    }
    if !calls.is_empty() && outcome == TraceOutcome::Success {
        return Err("Codex JSONL contains an incomplete tool call without output.".into());
    }
    if events.is_empty() && outcome == TraceOutcome::Success {
        return Err("Codex JSONL contains no completed tool calls.".into());
    }
    if outcome == TraceOutcome::Success
        && events.last().is_some_and(|event| !event.success)
        && final_output == Value::Null
    {
        outcome = TraceOutcome::Failure;
    }
    Ok(Trace {
        schema_version: TRACE_SCHEMA_VERSION,
        task_family,
        host: "codex_cli".into(),
        params: serde_json::json!({}),
        events,
        final_output,
        outcome,
    })
}

fn failure_outcome_for_record(record: &Value) -> Option<TraceOutcome> {
    for status in [
        record.pointer("/payload/status").and_then(Value::as_str),
        record.pointer("/response/status").and_then(Value::as_str),
        record.get("status").and_then(Value::as_str),
    ]
    .into_iter()
    .flatten()
    {
        match status.to_ascii_lowercase().as_str() {
            "cancelled" | "canceled" | "aborted" => return Some(TraceOutcome::Abandoned),
            "failed" | "error" => return Some(TraceOutcome::Failure),
            _ => {}
        }
    }
    let payload_type = record.pointer("/payload/type").and_then(Value::as_str);
    let top_type = record.get("type").and_then(Value::as_str);
    for kind in [payload_type, top_type].into_iter().flatten() {
        match kind.to_ascii_lowercase().as_str() {
            "turn_aborted" | "turn.aborted" | "cancelled" | "canceled" => {
                return Some(TraceOutcome::Abandoned);
            }
            "turn.failed" | "turn_failed" | "response.failed" | "response_failed" | "error"
            | "failed" => return Some(TraceOutcome::Failure),
            _ => {}
        }
    }
    for err in [record.pointer("/payload/error"), record.get("error")]
        .into_iter()
        .flatten()
    {
        if has_truthy_error(err) {
            return Some(TraceOutcome::Failure);
        }
    }
    None
}

fn merge_outcome(current: TraceOutcome, next: TraceOutcome) -> TraceOutcome {
    match (current, next) {
        (TraceOutcome::Failure, _) | (_, TraceOutcome::Failure) => TraceOutcome::Failure,
        (TraceOutcome::Abandoned, _) | (_, TraceOutcome::Abandoned) => TraceOutcome::Abandoned,
        _ => TraceOutcome::Success,
    }
}

fn has_truthy_error(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::String(text) => !text.trim().is_empty(),
        _ => true,
    }
}

fn required_string(record: &Value, pointer: &str) -> Result<String, String> {
    record
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("Missing string field {pointer}."))
}

fn parse_tool_output(output: Value) -> Value {
    match output {
        Value::String(text) => serde_json::from_str(&text).unwrap_or(Value::String(text)),
        other => other,
    }
}

fn output_success(output: &Value) -> bool {
    if output.get("success").and_then(Value::as_bool) == Some(false) {
        return false;
    }
    if output.get("is_error").and_then(Value::as_bool) == Some(true) {
        return false;
    }
    if output.get("error").is_some_and(has_truthy_error) {
        return false;
    }
    if let Some(status) = output.get("status").and_then(Value::as_str)
        && !matches!(
            status.to_ascii_lowercase().as_str(),
            "completed" | "success" | "ok" | "succeeded"
        )
    {
        return false;
    }
    let exit_code = output
        .get("exit_code")
        .or_else(|| output.get("returncode"))
        .or_else(|| output.get("status_code"))
        .and_then(Value::as_i64);
    !exit_code.is_some_and(|code| code != 0)
}

fn capability_for(tool: &str, input: &Value) -> Capability {
    if tool == "jit_execute" {
        return Capability::FileRead;
    }
    if tool == "shell" || tool == "shell_command" || tool == "exec_command" {
        let command = input
            .get("command")
            .or_else(|| input.get("cmd"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let write_words = [
            "set-content",
            "add-content",
            "out-file",
            "remove-item",
            "move-item",
            "copy-item",
            "new-item",
            "mkdir",
            "del ",
            "rm ",
            ">",
            "git commit",
            "git push",
            "curl ",
            "wget ",
        ];
        return if write_words
            .iter()
            .any(|word| command.to_ascii_lowercase().contains(word))
        {
            Capability::FileWrite
        } else {
            Capability::ProcessExec
        };
    }
    if tool.contains("read") || tool.contains("view") || tool.contains("list") {
        Capability::FileRead
    } else if tool.contains("write") || tool.contains("edit") || tool.contains("patch") {
        Capability::FileWrite
    } else {
        Capability::Unknown
    }
}

fn short_task_label(message: &str) -> String {
    message
        .split_whitespace()
        .take(5)
        .collect::<Vec<_>>()
        .join("-")
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '-')
        .collect::<String>()
        .to_ascii_lowercase()
}

pub(crate) fn redact_trace(mut trace: Trace) -> Trace {
    trace.params = redact_value(&trace.params);
    trace.final_output = redact_value(&trace.final_output);
    for event in &mut trace.events {
        event.input = redact_value(&event.input);
        event.output = redact_value(&event.output);
        for dependency in &mut event.dependencies {
            if let DepEvidence::InferredDep { rationale, .. } = dependency {
                *rationale = redact_text(rationale);
            }
        }
    }
    trace
}
