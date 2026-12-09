use std::collections::BTreeMap;

use crate::{cargo, ci, git, reader, registry};
use std::path::{Path, PathBuf};

use jsonschema::{Draft, Validator};
use serde_json::{Value, json};
use tracejit_core::{
    Checkpoint, DeoptReason, EnvFingerprint, ExecuteRequest, ExecuteResult, ExecutionMetrics,
    RecoveryPolicy, SkillIr,
};

#[derive(Debug)]
pub struct DeoptOutcome {
    pub reason: DeoptReason,
    pub checkpoint: Checkpoint,
    pub metrics: ExecutionMetrics,
}

#[derive(Debug)]
pub enum VmOutcome {
    Completed {
        result: Value,
        metrics: ExecutionMetrics,
    },
    Deopt(Box<DeoptOutcome>),
}

pub fn validate_params(skill: &SkillIr, params: &Value) -> Result<(), Box<ExecuteResult>> {
    let validator = jsonschema::options()
        .with_draft(Draft::Draft202012)
        .build(&skill.input_schema)
        .map_err(|error| {
            Box::new(ExecuteResult::ExecutionError {
                skill_id: skill.id.clone(),
                code: "invalid_ir_schema".into(),
                diagnostic: error.to_string(),
            })
        })?;
    validator.validate(params).map_err(|error| {
        Box::new(ExecuteResult::InvalidParams {
            diagnostic: error.to_string(),
        })
    })
}

pub fn validate_output(skill: &SkillIr, result: &Value) -> Result<(), Box<ExecuteResult>> {
    let validator = output_validator(skill)?;
    validator.validate(result).map_err(|error| {
        Box::new(ExecuteResult::ExecutionError {
            skill_id: skill.id.clone(),
            code: "output_schema_violation".into(),
            diagnostic: error.to_string(),
        })
    })
}

pub fn output_validator(skill: &SkillIr) -> Result<Validator, Box<ExecuteResult>> {
    jsonschema::options()
        .with_draft(Draft::Draft202012)
        .build(&skill.output_schema)
        .map_err(|error| {
            Box::new(ExecuteResult::ExecutionError {
                skill_id: skill.id.clone(),
                code: "invalid_ir_schema".into(),
                diagnostic: error.to_string(),
            })
        })
}

pub fn execute_local(request: &ExecuteRequest) -> Result<(SkillIr, VmOutcome), Box<ExecuteResult>> {
    let skill = registry::approved_skill(&request.skill_id).ok_or_else(|| {
        Box::new(ExecuteResult::InvalidParams {
            diagnostic: format!("Unknown or inactive skill: {}", request.skill_id),
        })
    })?;
    validate_params(&skill, &request.params)?;
    let root = canonical_workspace(&request.workspace_root)
        .map_err(|diagnostic| Box::new(ExecuteResult::InvalidParams { diagnostic }))?;
    let root_display = root.display().to_string();
    let root_display = root_display
        .strip_prefix(r"\\?\")
        .unwrap_or(&root_display)
        .to_string();
    let outcome = match skill.id.as_str() {
        tracejit_core::RUST_WORKSPACE_PREFLIGHT => {
            match cargo::run(&root, root_display, &request.params).map_err(|diagnostic| {
                Box::new(ExecuteResult::ExecutionError {
                    skill_id: skill.id.clone(),
                    code: "native_operator_failed".into(),
                    diagnostic,
                })
            })? {
                cargo::PreflightOutcome::Report {
                    report,
                    checkpoint,
                    completed_steps,
                } => {
                    validate_output(&skill, &report)?;
                    VmOutcome::Completed {
                        result: report,
                        metrics: metrics(
                            &checkpoint,
                            completed_steps.len(),
                            &skill.recovery_policy,
                        ),
                    }
                }
                cargo::PreflightOutcome::Deopt {
                    reason,
                    checkpoint,
                    completed_steps,
                } => VmOutcome::Deopt(Box::new(DeoptOutcome {
                    reason,
                    metrics: metrics(&checkpoint, completed_steps.len(), &skill.recovery_policy),
                    checkpoint,
                })),
            }
        }
        tracejit_core::REPO_CI_COMPLIANCE => match ci::run(&root, root_display, &request.params)
            .map_err(|diagnostic| {
                Box::new(ExecuteResult::ExecutionError {
                    skill_id: skill.id.clone(),
                    code: "native_operator_failed".into(),
                    diagnostic,
                })
            })? {
            ci::CiOutcome::Report { report, checkpoint } => {
                validate_output(&skill, &report)?;
                VmOutcome::Completed {
                    result: report,
                    metrics: metrics(&checkpoint, 2, &skill.recovery_policy),
                }
            }
            ci::CiOutcome::Deopt { reason, checkpoint } => {
                VmOutcome::Deopt(Box::new(DeoptOutcome {
                    reason,
                    metrics: metrics(
                        &checkpoint,
                        checkpoint.completed_steps.len(),
                        &skill.recovery_policy,
                    ),
                    checkpoint,
                }))
            }
        },
        _ => {
            return Err(Box::new(ExecuteResult::CapabilityDenied {
                capability: request.skill_id.clone(),
                diagnostic: "The skill is not enabled.".into(),
            }));
        }
    };
    Ok((skill, outcome))
}

pub fn run_fast(request: &ExecuteRequest) -> ExecuteResult {
    let execution = execute_local(request);
    let version = execution.as_ref().ok().map(|(skill, _)| skill.version);
    let result = match execution {
        Ok((skill, VmOutcome::Completed { result, metrics })) => ExecuteResult::FastResult {
            skill_id: skill.id,
            skill_version: skill.version,
            result,
            metrics,
        },
        Ok((skill, VmOutcome::Deopt(deopt))) => ExecuteResult::FallbackRequired {
            skill_id: skill.id,
            reason: deopt.reason,
            completed_steps: vec![format!(
                "{} native step(s) completed",
                deopt.metrics.completed_steps
            )],
        },
        Err(result) => *result,
    };
    if let Some(version) = version {
        let _ = tracejit_core::record_execution(&request.skill_id, version, result.status());
    }
    result
}

pub fn canonical_workspace(root: &str) -> Result<PathBuf, String> {
    if root.is_empty() {
        return Err("workspace_root must not be empty.".into());
    }
    let root = Path::new(root)
        .canonicalize()
        .map_err(|error| format!("workspace_root cannot be canonicalized: {error}"))?;
    if !root.is_dir() {
        return Err("workspace_root must be a directory.".into());
    }
    Ok(root)
}

pub fn checkpoint_worth_issuing(checkpoint: &Checkpoint, policy: &RecoveryPolicy) -> bool {
    checkpoint.completed_steps.len() >= policy.min_completed_steps
        && checkpoint.read_bytes >= policy.min_read_bytes
        && checkpoint
            .fingerprint
            .read_set
            .keys()
            .filter(|path| !path.starts_with("glob:"))
            .count()
            >= policy.min_read_files
        && !checkpoint.remaining_goals.is_empty()
}

fn metrics(
    checkpoint: &Checkpoint,
    completed_steps: usize,
    policy: &RecoveryPolicy,
) -> ExecutionMetrics {
    ExecutionMetrics {
        completed_steps,
        files_read: checkpoint
            .fingerprint
            .read_set
            .keys()
            .filter(|path| !path.starts_with("glob:"))
            .count(),
        bytes_read: checkpoint.read_bytes,
        checkpoint_worth_issuing: checkpoint_worth_issuing(checkpoint, policy),
    }
}

pub fn recovery_guidance(skill: &SkillIr) -> Value {
    json!({
        "skill_id": skill.id,
        "minimum_completed_steps": skill.recovery_policy.min_completed_steps,
        "minimum_read_bytes": skill.recovery_policy.min_read_bytes,
        "minimum_read_files": skill.recovery_policy.min_read_files,
        "protocol_fixed_calls": 2,
    })
}

pub fn fingerprint_dependencies(
    root: &Path,
    expected: &EnvFingerprint,
) -> Result<EnvFingerprint, String> {
    let git = git::inspect(root)?;
    let mut fs = reader::ReadOnlyFs::open(root).map_err(|error| error.to_string())?;
    let expected_read_set = expected.read_set.clone();
    let mut read_set = BTreeMap::new();
    for path in expected_read_set.keys() {
        if let Some(pattern) = path.strip_prefix("glob:") {
            let paths =
                if let Some(pattern) = pattern.strip_prefix(reader::DIRECTORY_GLOB_PREFIX) {
                    fs.glob_directories(pattern, false)
                } else {
                    fs.glob_untracked(&[pattern.into()])
                }
                .map_err(|error| format!("Cannot revalidate {pattern}: {error}"))?;
            let contents = paths.into_iter().collect::<Vec<_>>().join("\n");
            read_set.insert(path.clone(), reader::sha256(contents.as_bytes()));
        } else {
            let contents = fs
                .read_with_limit(path, 4 * 1024 * 1024, false)
                .map_err(|error| format!("Cannot revalidate {path}: {error}"))?;
            read_set.insert(path.clone(), reader::sha256(contents.as_bytes()));
        }
    }
    Ok(EnvFingerprint {
        git_head: git.head,
        worktree_digest: git.tracked_change_digest,
        read_set,
        glob_digests: BTreeMap::new(),
    })
}
