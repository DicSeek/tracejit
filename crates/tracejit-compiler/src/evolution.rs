use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tracejit_core::{
    DEFAULT_MAX_DEOPT_RATE, ExecuteResult, LifecycleState, LifecycleStore, SkillHealth, SkillIr,
};
use tracejit_ingest::{Capability, Trace};
use tracejit_vm::{ir, run_fast, validate_output};

use crate::{
    Approval, Candidate, GuardCounterexample, ParameterContract, all_trace_capabilities,
    request_for_trace,
};

pub const EVOLUTION_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_MIN_HEALTH_SAMPLES: u64 = 20;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EvolutionPolicy {
    #[serde(default = "schema_version")]
    pub schema_version: u32,
    #[serde(default = "default_max_deopt_rate")]
    pub max_deopt_rate: f64,
    #[serde(default = "default_min_health_samples")]
    pub min_health_samples: u64,
}

impl Default for EvolutionPolicy {
    fn default() -> Self {
        Self {
            schema_version: schema_version(),
            max_deopt_rate: default_max_deopt_rate(),
            min_health_samples: default_min_health_samples(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VariantReport {
    pub sample_id: String,
    pub passed: bool,
    pub status: String,
    pub output_matches: Option<bool>,
    pub schema_valid: Option<bool>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GeneralizationEvaluation {
    pub total: usize,
    pub passed: usize,
    pub generalization_rate: Option<f64>,
    pub over_specialization_rate: Option<f64>,
    pub samples: Vec<VariantReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CapabilityDiff {
    pub read_only_to_read_only: bool,
    pub added: BTreeSet<Capability>,
    pub removed: BTreeSet<Capability>,
    pub filesystem: ManifestChange,
    pub process: PermissionChange,
    pub network: PermissionChange,
    pub writes: PermissionChange,
    pub git_read_only: PermissionChange,
    pub approval_required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ManifestChange {
    pub files: Vec<String>,
    pub globs: Vec<String>,
    pub directories: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PermissionChange {
    pub before: bool,
    pub after: bool,
    pub expanded: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EvolutionReport {
    pub schema_version: u32,
    pub evolution_id: String,
    pub skill_id: String,
    pub base_version: u32,
    pub candidate_version: u32,
    pub recompilation: String,
    pub status: String,
    pub historical_samples: usize,
    pub historical_regression_rate: f64,
    pub new_samples: usize,
    pub new_replay_rate: f64,
    pub capability_diff: CapabilityDiff,
    pub generalization: GeneralizationEvaluation,
    pub policy: EvolutionPolicy,
    pub rejections: Vec<String>,
    pub activation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EvolutionRecord {
    pub candidate: Candidate,
    pub report: EvolutionReport,
    pub historical: Vec<Trace>,
    pub new: Vec<Trace>,
    pub unseen: Vec<Trace>,
    pub counterexamples: Vec<GuardCounterexample>,
}

pub struct EvolutionOutcome {
    pub candidate: Candidate,
    pub report: EvolutionReport,
    pub path: PathBuf,
}

pub fn evolve(
    historical: &[Trace],
    new: &[Trace],
    unseen: &[Trace],
    contract: ParameterContract,
    counterexamples: &[GuardCounterexample],
    policy: EvolutionPolicy,
    output_directory: &Path,
) -> Result<EvolutionOutcome, String> {
    evolve_inner(
        historical,
        new,
        unseen,
        contract,
        counterexamples,
        policy,
        output_directory,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn evolve_with_data_dir(
    historical: &[Trace],
    new: &[Trace],
    unseen: &[Trace],
    contract: ParameterContract,
    counterexamples: &[GuardCounterexample],
    policy: EvolutionPolicy,
    output_directory: &Path,
    data_directory: &Path,
) -> Result<EvolutionOutcome, String> {
    evolve_inner(
        historical,
        new,
        unseen,
        contract,
        counterexamples,
        policy,
        output_directory,
        Some(data_directory),
    )
}

#[allow(clippy::too_many_arguments)]
fn evolve_inner(
    historical: &[Trace],
    new: &[Trace],
    unseen: &[Trace],
    contract: ParameterContract,
    counterexamples: &[GuardCounterexample],
    policy: EvolutionPolicy,
    output_directory: &Path,
    data_directory: Option<&Path>,
) -> Result<EvolutionOutcome, String> {
    let all = historical.iter().chain(new).cloned().collect::<Vec<_>>();
    let mut candidate = crate::compile(&all, contract, counterexamples)?;
    let previous = ir::skill(&candidate.skill.id)
        .ok_or_else(|| "Evolution requires an existing audited native template.".to_string())?;
    let persisted_version = match data_directory {
        Some(directory) => LifecycleStore::open(directory)?.latest_version(&candidate.skill.id)?,
        None => tracejit_core::skill_health_versions(&candidate.skill.id)
            .into_iter()
            .map(|health| health.version)
            .max(),
    };
    let base_version = persisted_version
        .unwrap_or(previous.version)
        .max(previous.version);
    let version = base_version
        .checked_add(1)
        .ok_or_else(|| "Skill version overflow.".to_string())?;
    candidate = candidate.for_evolution(version, &all, counterexamples);
    let report = evaluate(
        &candidate,
        base_version,
        historical,
        new,
        unseen,
        counterexamples,
        &policy,
    )?
    .report;
    candidate.compile_report.status = report.status.clone();
    candidate.compile_report.rejections = report.rejections.clone();
    candidate = candidate.with_candidate_id();
    let record = EvolutionRecord {
        candidate,
        report,
        historical: historical.to_vec(),
        new: new.to_vec(),
        unseen: unseen.to_vec(),
        counterexamples: counterexamples.to_vec(),
    };
    let path = output_directory
        .join(&record.candidate.skill.id)
        .join(format!("v{}.json", record.candidate.skill.version));
    write_json(&path, &record, "evolution record")?;
    Ok(EvolutionOutcome {
        candidate: record.candidate,
        report: record.report,
        path,
    })
}

pub fn approve_evolution(
    record_path: &Path,
    approval_path: &Path,
    output_path: &Path,
) -> Result<crate::Activation, String> {
    let record: EvolutionRecord = read_json(record_path)?;
    approve_evolution_record(&record, approval_path, output_path, false)?;
    tracejit_core::activate_template(
        &record.candidate.skill.id,
        record.candidate.skill.version,
        record.report.policy.max_deopt_rate,
        record.report.policy.min_health_samples,
    )?;
    Ok(crate::Activation {
        status: "active".into(),
        skill_id: record.candidate.skill.id.clone(),
        version: record.candidate.skill.version,
        activation_scope:
            "audited native template registry; full regression and renewed human approval".into(),
        note:
            "Activation is process-local; use activate --data-dir for shared persistent deployment."
                .into(),
    })
}

pub fn activate_evolution(
    record_path: &Path,
    approval_path: &Path,
    output_path: &Path,
    data_directory: &Path,
) -> Result<crate::Activation, String> {
    let record: EvolutionRecord = read_json(record_path)?;
    let mut store = LifecycleStore::open(data_directory)?;
    let previous = ir::skill(&record.candidate.skill.id)
        .ok_or_else(|| "Evolution requires an existing audited native template.".to_string())?;
    let already_deployed = store
        .health(&record.candidate.skill.id, record.candidate.skill.version)?
        .is_some();
    if !already_deployed {
        let expected_base = store
            .latest_version(&record.candidate.skill.id)?
            .unwrap_or(previous.version)
            .max(previous.version);
        if record.report.base_version != expected_base {
            return Err(
                "Evolution admits only the next version of an audited native template.".into(),
            );
        }
    }
    approve_evolution_record(&record, approval_path, output_path, already_deployed)?;
    store
        .activate(
            &record.candidate.skill.id,
            record.candidate.skill.version,
            record.report.policy.max_deopt_rate,
            record.report.policy.min_health_samples,
        )
        .inspect_err(|_| {
            let _ = fs::remove_file(output_path);
        })?;
    Ok(crate::Activation {
        status: "active".into(),
        skill_id: record.candidate.skill.id.clone(),
        version: record.candidate.skill.version,
        activation_scope: "persistent audited native template registry shared by CLI and MCP".into(),
        note: "Activation, execution health and quarantine are persisted in the selected data directory.".into(),
    })
}

fn approve_evolution_record(
    record: &EvolutionRecord,
    approval_path: &Path,
    output_path: &Path,
    already_deployed: bool,
) -> Result<crate::Activation, String> {
    let approval: Approval = read_json(approval_path)?;
    let candidate = &record.candidate;
    let Some(previous) = ir::skill(&candidate.skill.id) else {
        return Err("Evolution admits only the next version of an audited native template.".into());
    };
    if record.report.base_version < previous.version
        || candidate.skill.version != record.report.base_version.saturating_add(1)
    {
        return Err("Evolution admits only the next version of an audited native template.".into());
    }
    crate::validate_candidate(candidate)?;
    if record.report.evolution_id
        != evolution_id(
            candidate,
            &record.historical,
            &record.new,
            &record.unseen,
            &record.counterexamples,
        )
        || record.report.schema_version != EVOLUTION_SCHEMA_VERSION
    {
        return Err("The evolution record does not match its immutable input set.".into());
    }
    if approval.schema_version != 1
        || approval.candidate_id != candidate.candidate_id
        || approval.reviewer.trim().is_empty()
        || approval.rationale.trim().is_empty()
        || approval.decision != "approved"
    {
        return Err("Evolution approval must identify this candidate, a reviewer, a rationale, and an approved decision.".into());
    }
    let expected = evaluate(
        candidate,
        record.report.base_version,
        &record.historical,
        &record.new,
        &record.unseen,
        &record.counterexamples,
        &record.report.policy,
    )?;
    if candidate != &expected.candidate
        || record.report != expected.report
        || candidate.compile_report.status != "awaiting_evolution_approval"
        || !candidate.compile_report.rejections.is_empty()
        || candidate.skill.version != record.report.candidate_version
        || (!already_deployed
            && tracejit_core::template_approved(&candidate.skill.id, candidate.skill.version))
    {
        return Err(
            "Evolution regression or capability gates failed; activation is denied.".into(),
        );
    }
    if output_path.exists() {
        return Err("An evolution version can only be activated once.".into());
    }
    let activation = crate::Activation {
        status: "active".into(),
        skill_id: candidate.skill.id.clone(),
        version: candidate.skill.version,
        activation_scope:
            "audited native template registry; full regression and renewed human approval".into(),
        note:
            "Human approval is recorded; no generated executable code or hot patch was installed."
                .into(),
    };
    write_json(output_path, &activation, "evolution activation")?;
    Ok(activation)
}

pub fn evaluate_unseen(
    skill: &SkillIr,
    traces: &[Trace],
) -> Result<GeneralizationEvaluation, String> {
    let mut seen = BTreeSet::new();
    let mut samples = Vec::new();
    for trace in traces {
        let sample_id = format!(
            "variant_{}",
            Sha256::digest(crate::trace_key(trace).as_bytes())
                .iter()
                .take(12)
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        if !seen.insert(sample_id.clone()) {
            return Err("Unseen generalization samples must have distinct parameters.".into());
        }
        samples.push(evaluate_variant(skill, trace, sample_id));
    }
    let passed = samples.iter().filter(|sample| sample.passed).count();
    Ok(GeneralizationEvaluation {
        total: traces.len(),
        passed,
        generalization_rate: rate(passed, traces.len()),
        over_specialization_rate: rate(traces.len() - passed, traces.len()),
        samples,
    })
}

pub fn health(skill: &str) -> Vec<SkillHealth> {
    tracejit_core::skill_health_versions(skill)
}

pub fn health_persistent(skill: &str, data_directory: &Path) -> Result<Vec<SkillHealth>, String> {
    LifecycleStore::open(data_directory)?.health_versions(skill)
}

pub fn quarantine(skill: &str, version: u32, data_directory: &Path) -> Result<SkillHealth, String> {
    let health = LifecycleStore::open(data_directory)?.quarantine(skill, version)?;
    if health.state != LifecycleState::Quarantined {
        return Err("The skill could not be quarantined.".into());
    }
    Ok(health)
}

fn evaluate(
    candidate: &Candidate,
    base_version: u32,
    historical: &[Trace],
    new: &[Trace],
    unseen: &[Trace],
    counterexamples: &[GuardCounterexample],
    policy: &EvolutionPolicy,
) -> Result<Evaluation, String> {
    let all = historical.iter().chain(new).cloned().collect::<Vec<_>>();
    let mut compiled = crate::compile(&all, candidate.parameter_contract.clone(), counterexamples)?
        .for_evolution(candidate.skill.version, &all, counterexamples);
    crate::validate_candidate(&compiled)?;
    if compiled.candidate_id != candidate.candidate_id {
        return Err("The candidate identity does not match its complete input set.".into());
    }
    let previous = ir::skill(&candidate.skill.id)
        .ok_or_else(|| "Evolution requires an existing audited native template.".to_string())?;
    let historical_passed = compiled
        .compile_report
        .replay
        .iter()
        .take(historical.len())
        .filter(|result| result.status == "passed")
        .count();
    let new_passed = compiled
        .compile_report
        .replay
        .iter()
        .skip(historical.len())
        .filter(|result| result.status == "passed")
        .count();
    let historical_rate = rate(historical_passed, historical.len()).unwrap_or(0.0);
    let new_rate = rate(new_passed, new.len()).unwrap_or(0.0);
    let capability_diff = capability_diff(
        &previous,
        &compiled.skill,
        historical,
        &all_trace_capabilities(new),
    );
    let generalization = evaluate_unseen(&compiled.skill, unseen)?;
    let mut rejections = compiled.compile_report.rejections.clone();
    let trained = historical
        .iter()
        .chain(new)
        .map(crate::trace_key)
        .collect::<BTreeSet<_>>();
    if unseen
        .iter()
        .any(|trace| trained.contains(&crate::trace_key(trace)))
    {
        rejections.push("Unseen variants must not duplicate historical or new samples.".into());
    }
    if capability_diff.approval_required {
        rejections.push(
            "The capability manifest expanded; activation is denied pending an audited native implementation and renewed review.".into(),
        );
    }
    validate_policy(policy, &mut rejections);
    if historical.is_empty() {
        rejections.push("At least one historical regression sample is required.".into());
    }
    if new.is_empty() {
        rejections.push("At least one new sample is required for evolution.".into());
    }
    if historical_rate != 1.0 {
        rejections.push("All historical regression samples must pass.".into());
    }
    if new_rate != 1.0 {
        rejections.push("All new samples must pass.".into());
    }
    compiled.compile_report.status = if rejections.is_empty() {
        "awaiting_evolution_approval".into()
    } else {
        "rejected".into()
    };
    compiled.compile_report.rejections = rejections;
    let mut report = EvolutionReport {
        schema_version: EVOLUTION_SCHEMA_VERSION,
        evolution_id: String::new(),
        skill_id: candidate.skill.id.clone(),
        base_version,
        candidate_version: compiled.skill.version,
        recompilation: "full: every historical and new trace recompiled into a fresh candidate; no prior IR or hot patch retained".into(),
        status: compiled.compile_report.status.clone(),
        historical_samples: historical.len(),
        historical_regression_rate: historical_rate,
        new_samples: new.len(),
        new_replay_rate: new_rate,
        capability_diff,
        generalization,
        policy: policy.clone(),
        rejections: compiled.compile_report.rejections.clone(),
        activation: "inactive".into(),
    };
    report.evolution_id = evolution_id(&compiled, historical, new, unseen, counterexamples);
    Ok(Evaluation {
        report,
        candidate: compiled,
    })
}

struct Evaluation {
    report: EvolutionReport,
    candidate: Candidate,
}

fn evaluate_variant(skill: &SkillIr, trace: &Trace, sample_id: String) -> VariantReport {
    if trace.task_family != skill.id {
        return VariantReport {
            sample_id,
            passed: false,
            status: "wrong_task_family".into(),
            output_matches: None,
            schema_valid: None,
            error: Some("The variant belongs to a different task family.".into()),
        };
    }
    match run_fast(&request_for_trace(trace)) {
        ExecuteResult::FastResult { result, .. } => {
            let schema_valid = validate_output(skill, &result).is_ok();
            let output_matches = trace.final_output == Value::Null || trace.final_output == result;
            let error = if !schema_valid {
                Some("The result violates the candidate output schema.".into())
            } else if !output_matches {
                Some("The result differs from the externally supplied expected output.".into())
            } else {
                None
            };
            VariantReport {
                sample_id,
                passed: schema_valid && output_matches,
                status: "fast_result".into(),
                output_matches: Some(output_matches),
                schema_valid: Some(schema_valid),
                error,
            }
        }
        other => VariantReport {
            sample_id,
            passed: false,
            status: other.status().as_str().into(),
            output_matches: None,
            schema_valid: None,
            error: Some("An unseen variant did not complete as a fast result.".into()),
        },
    }
}

pub fn capability_diff(
    previous: &SkillIr,
    candidate: &SkillIr,
    historical: &[Trace],
    new_capabilities: &BTreeSet<Capability>,
) -> CapabilityDiff {
    let historical_capabilities = all_trace_capabilities(historical);
    let added = new_capabilities
        .difference(&historical_capabilities)
        .copied()
        .collect::<BTreeSet<_>>();
    let removed = historical_capabilities
        .difference(new_capabilities)
        .copied()
        .collect();
    let process = permission_change(
        previous.capabilities.process,
        candidate.capabilities.process,
    );
    let network = permission_change(
        previous.capabilities.network,
        candidate.capabilities.network,
    );
    let writes = permission_change(previous.capabilities.writes, candidate.capabilities.writes);
    let git_read_only = permission_change(
        previous.capabilities.git_read_only,
        candidate.capabilities.git_read_only,
    );
    let approval_required = !added.is_empty()
        || process.expanded
        || network.expanded
        || writes.expanded
        || git_read_only.expanded;
    let added_files = candidate
        .capabilities
        .filesystem
        .files
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    let previous_files = previous
        .capabilities
        .filesystem
        .files
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    let expanded_files = !added_files.is_subset(&previous_files);
    let approval_required = approval_required || expanded_files;
    CapabilityDiff {
        read_only_to_read_only: !previous.capabilities.process
            && !previous.capabilities.network
            && !previous.capabilities.writes
            && !candidate.capabilities.process
            && !candidate.capabilities.network
            && !candidate.capabilities.writes,
        added,
        removed,
        filesystem: ManifestChange {
            files: candidate.capabilities.filesystem.files.clone(),
            globs: candidate.capabilities.filesystem.globs.clone(),
            directories: candidate.capabilities.filesystem.directories.clone(),
        },
        process,
        network,
        writes,
        git_read_only,
        approval_required,
    }
}

fn permission_change(before: bool, after: bool) -> PermissionChange {
    PermissionChange {
        before,
        after,
        expanded: !before && after,
    }
}

fn validate_policy(policy: &EvolutionPolicy, rejections: &mut Vec<String>) {
    if policy.schema_version != EVOLUTION_SCHEMA_VERSION {
        rejections.push("Unsupported evolution policy schema.".into());
    }
    if !policy.max_deopt_rate.is_finite()
        || !(0.0..=1.0).contains(&policy.max_deopt_rate)
        || policy.min_health_samples == 0
    {
        rejections
            .push("The deopt threshold must be in [0, 1] with a positive sample window.".into());
    }
}

fn rate(passed: usize, total: usize) -> Option<f64> {
    (total > 0).then_some(passed as f64 / total as f64)
}

fn evolution_id(
    candidate: &Candidate,
    historical: &[Trace],
    new: &[Trace],
    unseen: &[Trace],
    counterexamples: &[GuardCounterexample],
) -> String {
    format!(
        "evo_{}",
        Sha256::digest(
            serde_json::to_vec(&json!({
                "candidate": candidate,
                "historical": historical,
                "new": new,
                "unseen": unseen,
                "counterexamples": counterexamples,
            }))
            .unwrap_or_default(),
        )
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
    )
}

fn write_json<T: Serialize>(path: &Path, value: &T, label: &str) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("Output must have a parent directory.".into());
    };
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    fs::write(
        path,
        serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("Cannot write {label}: {error}"))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    serde_json::from_slice(&fs::read(path).map_err(|error| error.to_string())?)
        .map_err(|error| format!("Invalid JSON in {}: {error}", path.display()))
}

fn schema_version() -> u32 {
    EVOLUTION_SCHEMA_VERSION
}

fn default_max_deopt_rate() -> f64 {
    DEFAULT_MAX_DEOPT_RATE
}

fn default_min_health_samples() -> u64 {
    DEFAULT_MIN_HEALTH_SAMPLES
}
