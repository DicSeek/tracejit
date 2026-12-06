use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tracejit_core::{ExecuteRequest, ExecuteResult, SkillIr};
use tracejit_ingest::{Capability, DepEvidence, Trace, TraceOutcome, slice};
use tracejit_vm::{ir, run_fast};

pub mod evolution;

pub const GATE_STATUS: &str = "Gate 2/3 compile only audited native templates. Full historical and new replay, schema validation, capability diff, counterexamples and renewed human approval are mandatory for evolution.";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ParameterContract {
    pub skill_id: String,
    pub reviewed_fields: BTreeSet<String>,
    pub declaration: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GuardCounterexample {
    pub workspace_root: String,
    #[serde(default = "empty_params")]
    pub params: Value,
    pub expected_status: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReplayResult {
    pub task_family: String,
    pub status: String,
    pub result_fingerprint: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CounterexampleResult {
    pub description: String,
    pub expected_status: String,
    pub actual_status: String,
    pub passed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CompileReport {
    pub candidate_id: String,
    pub status: String,
    pub trace_count: usize,
    pub replay: Vec<ReplayResult>,
    pub counterexamples: Vec<CounterexampleResult>,
    pub rejections: Vec<String>,
    pub generalization: GeneralizationReport,
    pub capability_audit: CapabilityAudit,
    pub approval_required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GeneralizationReport {
    pub supported_traces: usize,
    pub parameter_contract_reviewed: bool,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CapabilityAudit {
    pub read_only: bool,
    pub process: bool,
    pub network: bool,
    pub writes: bool,
    pub declared_operations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Candidate {
    pub candidate_id: String,
    pub skill: SkillIr,
    pub parameter_contract: ParameterContract,
    pub compile_report: CompileReport,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Approval {
    pub schema_version: u32,
    pub candidate_id: String,
    pub reviewer: String,
    pub decision: String,
    pub rationale: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Activation {
    pub status: String,
    pub skill_id: String,
    pub version: u32,
    pub activation_scope: String,
    pub note: String,
}

pub fn compile(
    traces: &[Trace],
    contract: ParameterContract,
    counterexamples: &[GuardCounterexample],
) -> Result<Candidate, String> {
    let mut rejections = Vec::new();
    if traces.len() < 2 {
        rejections.push("At least two same-family successful traces are required.".into());
    }
    let Some(first) = traces.first() else {
        return Err("No traces were supplied.".into());
    };
    let Some(skill) = template_for_family(&first.task_family) else {
        return Err(format!(
            "No audited native template exists for task family {}.",
            first.task_family
        ));
    };
    if contract.skill_id != skill.id || contract.reviewed_fields.is_empty() {
        rejections.push(
            "The explicit parameter contract must name the template and reviewed fields.".into(),
        );
    }
    if contract.declaration.trim().is_empty() {
        rejections.push("The parameter contract requires a human-readable declaration.".into());
    }
    let known_fields = skill
        .input_schema
        .get("properties")
        .and_then(Value::as_object)
        .map(|properties| properties.keys().cloned().collect::<BTreeSet<_>>())
        .unwrap_or_default();
    if !contract.reviewed_fields.is_subset(&known_fields) {
        rejections.push("The parameter contract contains unknown fields.".into());
    }
    let mut replay = Vec::new();
    let mut trace_keys = BTreeSet::new();
    for trace in traces {
        let report = slice(trace);
        rejections.extend(report.rejections);
        if trace.task_family != first.task_family {
            rejections.push("All traces must belong to one task family.".into());
        }
        if trace.outcome != TraceOutcome::Success {
            rejections.push(format!("Trace {} is not successful.", trace.task_family));
        }
        if !trace_keys.insert(trace_key(trace)) {
            rejections
                .push("Duplicate replay inputs do not provide parameter generalization.".into());
        }
        if trace.events.iter().any(|event| {
            event.dependencies.iter().any(|dependency| {
                matches!(
                    dependency,
                    DepEvidence::UnknownDep { .. } | DepEvidence::InferredDep { .. }
                )
            })
        }) {
            rejections.push(
                "Unknown or inferred dependencies remain; the candidate is not dependency-closed."
                    .into(),
            );
        }
        let request = request_for_trace(trace);
        let result = run_fast(&request);
        replay.push(replay_result(trace, result));
    }
    let required_fields = skill
        .input_schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    if !required_fields.is_subset(&contract.reviewed_fields) {
        rejections.push(
            "Every required input field must be included in the reviewed parameter contract."
                .into(),
        );
    }
    let mut counterexample_results = Vec::new();
    for counterexample in counterexamples {
        let result = run_fast(&ExecuteRequest {
            skill_id: skill.id.clone(),
            workspace_root: counterexample.workspace_root.clone(),
            params: counterexample.params.clone(),
        });
        let actual_status = result.status().as_str().to_string();
        counterexample_results.push(CounterexampleResult {
            description: counterexample.description.clone(),
            expected_status: counterexample.expected_status.clone(),
            passed: actual_status == counterexample.expected_status,
            actual_status,
        });
    }
    if counterexample_results.is_empty() {
        rejections.push("At least one Guard counterexample must pass.".into());
    }
    if counterexample_results.iter().any(|result| !result.passed) {
        rejections.push("One or more Guard counterexamples failed.".into());
    }
    if replay.iter().any(|result| result.status != "passed") {
        rejections.push("One or more traces did not replay exactly.".into());
    }
    let capability_audit = audit_capabilities(&skill);
    if !capability_audit.read_only {
        rejections.push("The candidate capability manifest is not read-only.".into());
    }
    let status = if rejections.is_empty() {
        "validated"
    } else {
        "rejected"
    };
    let candidate_id = candidate_id(&skill.id, 1, &contract, traces, counterexamples);
    Ok(Candidate {
        candidate_id,
        skill,
        parameter_contract: contract.clone(),
        compile_report: CompileReport {
            candidate_id: String::new(),
            status: status.into(),
            trace_count: traces.len(),
            replay,
            counterexamples: counterexample_results,
            rejections,
            generalization: GeneralizationReport {
                supported_traces: traces.len(),
                parameter_contract_reviewed: !contract.reviewed_fields.is_empty(),
                status: status.into(),
            },
            capability_audit,
            approval_required: true,
        },
    })
}

pub(crate) fn candidate_id(
    skill_id: &str,
    version: u32,
    contract: &ParameterContract,
    traces: &[Trace],
    counterexamples: &[GuardCounterexample],
) -> String {
    format!(
        "cand_{}",
        Sha256::digest(
            serde_json::to_vec(&serde_json::json!({
                "skill_id": skill_id,
                "version": version,
                "contract": contract,
                "traces": traces,
                "counterexamples": counterexamples,
            }))
            .unwrap_or_default(),
        )
        .iter()
        .take(12)
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
    )
}

pub fn write_candidate(candidate: &Candidate, path: &Path) -> Result<(), String> {
    if candidate.compile_report.status != "validated" {
        return Err("A rejected candidate cannot be persisted for approval.".into());
    }
    let Some(parent) = path.parent() else {
        return Err("Candidate output must have a parent directory.".into());
    };
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    fs::write(
        path,
        serde_json::to_vec_pretty(candidate).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("Cannot write candidate: {error}"))
}

pub fn approve(
    candidate_path: &Path,
    approval_path: &Path,
    output_path: &Path,
) -> Result<Activation, String> {
    let candidate: Candidate = read_json(candidate_path)?;
    let approval: Approval = read_json(approval_path)?;
    if approval.schema_version != 1
        || approval.candidate_id != candidate.candidate_id
        || approval.decision != "approved"
        || approval.reviewer.trim().is_empty()
        || approval.rationale.trim().is_empty()
    {
        return Err("Approval must identify this candidate, a reviewer, a rationale, and an approved decision.".into());
    }
    if ir::skill(&candidate.skill.id) != Some(candidate.skill.clone()) {
        return Err("Candidate IR does not match the audited native template.".into());
    }
    if candidate.compile_report.status != "validated"
        || candidate
            .compile_report
            .rejections
            .iter()
            .any(|rejection| !rejection.is_empty())
        || candidate.compile_report.trace_count < 2
        || candidate
            .compile_report
            .replay
            .iter()
            .any(|result| result.status != "passed")
        || candidate
            .compile_report
            .counterexamples
            .iter()
            .any(|result| !result.passed)
        || !candidate.compile_report.capability_audit.read_only
    {
        return Err("Candidate validation is incomplete; activation is denied.".into());
    }
    if candidate.skill.capabilities.process
        || candidate.skill.capabilities.network
        || candidate.skill.capabilities.writes
    {
        return Err("Activation with process, network or write capabilities is denied.".into());
    }
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let activation = Activation {
        status: "approved".into(),
        skill_id: candidate.skill.id.clone(),
        version: candidate.skill.version,
        activation_scope: "audited native template registry".into(),
        note:
            "Human approval is recorded. No generated executable code or hot patch was installed."
                .into(),
    };
    fs::write(
        output_path,
        serde_json::to_vec_pretty(&activation).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("Cannot record approval: {error}"))?;
    approve_template(&candidate.skill.id, candidate.skill.version)?;
    Ok(activation)
}

pub fn approve_template(skill_id: &str, version: u32) -> Result<(), String> {
    if ir::skill(skill_id).is_none() {
        return Err("Only existing audited native templates can be approved.".into());
    }
    tracejit_core::approve_template(skill_id, version)
}

pub fn template_approved(skill_id: &str, version: u32) -> bool {
    tracejit_core::template_approved(skill_id, version)
}

impl Candidate {
    pub(crate) fn with_candidate_id(mut self) -> Self {
        self.compile_report.candidate_id = self.candidate_id.clone();
        self
    }

    pub(crate) fn for_evolution(
        mut self,
        version: u32,
        traces: &[Trace],
        counterexamples: &[GuardCounterexample],
    ) -> Self {
        self.skill.version = version;
        self.compile_report.generalization.status = "full_recompilation".into();
        self.candidate_id = candidate_id(
            &self.skill.id,
            version,
            &self.parameter_contract,
            traces,
            counterexamples,
        );
        self.with_candidate_id()
    }
}

fn template_for_family(family: &str) -> Option<SkillIr> {
    match family {
        "rust_workspace_preflight" => Some(ir::rust_workspace_preflight()),
        "repo_ci_compliance" => Some(ir::repo_ci_compliance()),
        _ => None,
    }
}

pub(crate) fn request_for_trace(trace: &Trace) -> ExecuteRequest {
    let workspace_root = trace
        .params
        .get("workspace_root")
        .and_then(Value::as_str)
        .unwrap_or(".")
        .to_string();
    let params = trace
        .params
        .get("params")
        .cloned()
        .unwrap_or_else(|| trace.params.clone());
    ExecuteRequest {
        skill_id: trace.task_family.clone(),
        workspace_root,
        params,
    }
}

pub(crate) fn replay_result(trace: &Trace, result: ExecuteResult) -> ReplayResult {
    match result {
        ExecuteResult::FastResult { result, .. } => {
            let fingerprint = result_fingerprint(&result);
            if trace.final_output == Value::Null || trace.final_output == result {
                ReplayResult {
                    task_family: trace.task_family.clone(),
                    status: "passed".into(),
                    result_fingerprint: Some(fingerprint),
                    error: None,
                }
            } else {
                ReplayResult {
                    task_family: trace.task_family.clone(),
                    status: "failed".into(),
                    result_fingerprint: Some(fingerprint),
                    error: Some("Recorded final output differs from native replay.".into()),
                }
            }
        }
        other => ReplayResult {
            task_family: trace.task_family.clone(),
            status: "failed".into(),
            result_fingerprint: None,
            error: Some(format!(
                "Native replay returned {}.",
                other.status().as_str()
            )),
        },
    }
}

fn result_fingerprint(result: &Value) -> String {
    let mut normalized = result.clone();
    if let Some(object) = normalized.as_object_mut() {
        object.remove("workspace_root");
    }
    Sha256::digest(serde_json::to_vec(&normalized).unwrap_or_default())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn trace_key(trace: &Trace) -> String {
    serde_json::to_string(&request_for_trace(trace)).unwrap_or_default()
}

fn audit_capabilities(skill: &SkillIr) -> CapabilityAudit {
    CapabilityAudit {
        read_only: !skill.capabilities.process
            && !skill.capabilities.network
            && !skill.capabilities.writes,
        process: skill.capabilities.process,
        network: skill.capabilities.network,
        writes: skill.capabilities.writes,
        declared_operations: skill
            .steps
            .iter()
            .map(|step| format!("{:?}", step.op))
            .collect(),
    }
}

pub(crate) fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    serde_json::from_slice(&fs::read(path).map_err(|error| error.to_string())?)
        .map_err(|error| format!("Invalid JSON in {}: {error}", path.display()))
}

pub(crate) fn validate_candidate(candidate: &Candidate) -> Result<(), String> {
    let Some(mut template) = template_for_family(&candidate.skill.id) else {
        return Err("Only existing audited native templates can be approved.".into());
    };
    template.version = candidate.skill.version;
    if candidate.skill != template
        || candidate.compile_report.candidate_id != candidate.candidate_id
    {
        return Err("Candidate IR or identity does not match the audited native template.".into());
    }
    Ok(())
}

fn empty_params() -> Value {
    serde_json::json!({})
}

pub fn all_trace_capabilities(traces: &[Trace]) -> BTreeSet<Capability> {
    traces
        .iter()
        .flat_map(|trace| trace.events.iter().map(|event| event.capability))
        .collect()
}
