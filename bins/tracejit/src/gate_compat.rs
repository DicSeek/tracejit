//! Legacy Gate CLI backed by the native, read-only operators.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use clap::{Args, Parser, Subcommand};
use serde_json::{Value, json};
use tracejit_vm::check::{CiRule, GateCiOptions, gate_check_group, resolve_gate_ci};
use tracejit_vm::stats::{RunSource, RunStatus, record_run};
use tracejit_vm::{cargo, ci, git};

const PREFLIGHT: &str = "rust_workspace_preflight";
const CI: &str = "repo_ci_compliance";
const CLEAN_WORKTREE: &str = "clean_worktree";

#[derive(Parser)]
#[command(name = "tracejit-gate", disable_help_subcommand = true)]
pub(crate) struct Gate {
    /// Deprecated compatibility option.
    #[arg(long = "data-dir", id = "data_dir", value_name = "PATH")]
    _data_dir: Option<PathBuf>,
    /// Include native operator JSON.
    #[arg(long)]
    raw: bool,
    #[command(subcommand)]
    mode: Mode,
}

#[derive(Subcommand)]
enum Mode {
    /// Check Cargo workspace metadata and its lockfile.
    Preflight {
        #[command(flatten)]
        workspace: Workspace,
        #[command(flatten)]
        cargo: CargoArgs,
        /// Expected SPDX license.
        #[arg(long)]
        license: Option<String>,
        /// Require a clean Git worktree.
        #[arg(long)]
        require_clean: bool,
        /// Allow the cargo.workspace applicability guard.
        #[arg(long)]
        allow_non_workspace: bool,
    },
    /// Run preflight and check workflows if CI is configured or discovered.
    Release {
        #[command(flatten)]
        workspace: Workspace,
        #[command(flatten)]
        cargo: CargoArgs,
        /// Expected SPDX license.
        #[arg(long, default_value = "GPL-3.0-only")]
        license: String,
        /// Require consistent, non-empty licenses without fixing the SPDX value.
        #[arg(long)]
        any_license: bool,
        /// Relax the clean-worktree requirement.
        #[arg(long)]
        allow_dirty: bool,
        /// Skip GitHub Actions checks.
        #[arg(long)]
        skip_ci: bool,
        #[command(flatten)]
        ci: CiArgs,
    },
    /// Check GitHub Actions workflows and literal rules.
    Ci {
        #[command(flatten)]
        workspace: Workspace,
        #[command(flatten)]
        ci: CiArgs,
    },
}

#[derive(Args)]
struct Workspace {
    /// Workspace root directory.
    #[arg(long, default_value = ".")]
    workspace: PathBuf,
}

#[derive(Args)]
struct CargoArgs {
    /// Expected crate version.
    #[arg(long)]
    version: Option<String>,
    /// Allow a missing Cargo.lock.
    #[arg(long)]
    no_lockfile: bool,
}

#[derive(Args)]
struct CiArgs {
    /// Required workflow filename. May be repeated.
    #[arg(long)]
    workflow: Vec<String>,
    /// Required workflow trigger. May be repeated.
    #[arg(long)]
    trigger: Vec<String>,
    /// Disable discovery defaults for push and pull_request triggers.
    #[arg(long)]
    no_default_triggers: bool,
    /// Require a literal substring. May be repeated.
    #[arg(long, value_name = "FILE::TEXT")]
    contains: Vec<String>,
    /// Forbid a literal substring. May be repeated.
    #[arg(long, value_name = "FILE::TEXT")]
    not_contains: Vec<String>,
    /// Explicit CI params JSON file, relative to the workspace unless absolute.
    #[arg(long)]
    params_file: Option<PathBuf>,
    /// Ignore default workspace CI configuration.
    #[arg(long)]
    ignore_config: bool,
}

impl CiArgs {
    fn into_options(self) -> Result<GateCiOptions, &'static str> {
        let mut rules: Vec<CiRule> = Vec::new();
        let mut files = BTreeMap::new();
        // The legacy parser visits contains arguments first, then not-contains.
        for (contains, pairs) in [(true, self.contains), (false, self.not_contains)] {
            for pair in pairs {
                let (file, text) = pair
                    .split_once("::")
                    .ok_or("invalid literal rule expression, expected '<file>::<substring>'")?;
                let file = file.trim().replace('\\', "/");
                let index = *files.entry(file.clone()).or_insert_with(|| {
                    let index = rules.len();
                    rules.push(CiRule {
                        id: format!("rule_{}", index + 1),
                        file,
                        contains: Vec::new(),
                        not_contains: Vec::new(),
                    });
                    index
                });
                let rule = &mut rules[index];
                if contains {
                    rule.contains.push(text.into());
                } else {
                    rule.not_contains.push(text.into());
                }
            }
        }
        Ok(GateCiOptions {
            workflows: (!self.workflow.is_empty()).then_some(self.workflow),
            triggers: (!self.trigger.is_empty()).then_some(self.trigger),
            no_default_triggers: self.no_default_triggers,
            params_file: self.params_file,
            ignore_config: self.ignore_config,
            additional_rules: rules,
        })
    }
}

pub(crate) fn run_shim() -> Option<ExitCode> {
    let program = std::env::args_os().next()?;
    let name = Path::new(&program).file_name()?.to_str()?;
    (name.eq_ignore_ascii_case("tracejit-gate") || name.eq_ignore_ascii_case("tracejit-gate.exe"))
        .then(|| Gate::parse().run())
}

// Declaration order is the precedence used to combine release outcomes.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Status {
    Pass,
    Fail,
    Guard,
    Error,
}

struct Evaluation {
    status: Status,
    summary: Value,
    raw: Option<Value>,
}

impl Evaluation {
    fn error(skill: &str, error: impl ToString) -> Self {
        Self {
            status: Status::Error,
            summary: json!({"skill_id": skill, "status": "error", "error": error.to_string()}),
            raw: None,
        }
    }
}

impl Gate {
    pub(crate) fn run(self) -> ExitCode {
        let started = Instant::now();
        let (mode, workspace) = match &self.mode {
            Mode::Preflight { workspace, .. } => ("preflight", workspace),
            Mode::Release { workspace, .. } => ("release", workspace),
            Mode::Ci { workspace, .. } => ("ci", workspace),
        };
        let path = &workspace.workspace;
        let root = path.canonicalize().and_then(|root| {
            if root.metadata()?.is_dir() {
                Ok(root)
            } else {
                Err(std::io::ErrorKind::NotADirectory.into())
            }
        });
        let (output, status, failed_ids) = match &root {
            Ok(root) => self.evaluate(root, mode),
            Err(error) => {
                let root = std::path::absolute(path).unwrap_or_else(|_| path.clone());
                let error = format!("cannot open workspace directory: {error}");
                let mut output = json!({"mode": mode, "workspace_root": root.display().to_string(), "error": error});
                if mode == "ci" {
                    output["ci"] = Evaluation::error(CI, error).summary;
                } else {
                    output["preflight"] = Evaluation::error(PREFLIGHT, error).summary;
                    if mode == "release" {
                        output["ci"] = Value::Null;
                    }
                }
                (output, Status::Error, Vec::new())
            }
        };
        let run_status = match status {
            Status::Pass => RunStatus::Passed,
            Status::Fail => RunStatus::Failed,
            Status::Guard | Status::Error => RunStatus::Error,
        };
        record_run(
            None,
            root.as_deref().ok(),
            mode,
            RunSource::Gate,
            run_status,
            started.elapsed().as_millis(),
            failed_ids,
        );
        emit(output, status)
    }

    fn evaluate(self, root: &Path, mode: &str) -> (Value, Status, Vec<&'static str>) {
        let (preflight, ci) = match self.mode {
            Mode::Preflight {
                cargo,
                license,
                require_clean,
                allow_non_workspace,
                ..
            } => (
                Some(preflight(
                    root,
                    cargo,
                    license,
                    require_clean,
                    allow_non_workspace,
                )),
                None,
            ),
            Mode::Ci { ci, .. } => (None, Some(evaluate_ci(root, ci, false))),
            Mode::Release {
                cargo,
                license,
                any_license,
                allow_dirty,
                skip_ci,
                ci,
                ..
            } => (
                Some(preflight(
                    root,
                    cargo,
                    (!any_license).then_some(license),
                    !allow_dirty,
                    false,
                )),
                (!skip_ci).then(|| evaluate_ci(root, ci, true)),
            ),
        };
        let status = preflight
            .iter()
            .chain(&ci)
            .map(|result| result.status)
            .max()
            .unwrap_or(Status::Pass);
        let failed_ids = if status == Status::Fail {
            preflight
                .iter()
                .chain(&ci)
                .filter_map(|result| result.summary["failed_checks"].as_array())
                .flatten()
                .filter_map(|check| gate_check_group(check["id"].as_str()?))
                .collect()
        } else {
            Vec::new()
        };
        let mut output = json!({"mode": mode, "workspace_root": root.display().to_string()});
        if let Some(preflight) = &preflight {
            output["preflight"] = preflight.summary.clone();
        }
        if let Some(ci) = &ci {
            if mode == "ci"
                && let Some(error) = ci.summary.get("error")
            {
                output["error"] = error.clone();
            }
            output["ci"] = ci.summary.clone();
        } else if mode == "release" {
            output["ci"] = Value::Null;
        }
        if self.raw {
            let preflight = preflight.and_then(|result| result.raw);
            let ci = ci.and_then(|result| result.raw);
            if mode == "release" {
                output["raw"] = json!({"preflight": preflight, "ci": ci});
            } else if let Some(raw) = preflight.or(ci) {
                output["raw"] = raw;
            }
        }
        (output, status, failed_ids)
    }
}

fn emit(mut output: Value, status: Status) -> ExitCode {
    let code = match status {
        Status::Pass => 0,
        Status::Error => 1,
        Status::Fail => 2,
        Status::Guard => 3,
    };
    output["ok"] = json!(code == 0);
    output["exit_code"] = json!(code);
    println!("{output}");
    ExitCode::from(code)
}

fn deopt(skill: &str, reason: Value, steps: Vec<String>, allow_non_workspace: bool) -> Evaluation {
    let raw = json!({"reason": reason, "completed_steps": steps});
    let (status, summary) = if reason["category"] != "applicability" {
        (
            Status::Error,
            json!({"skill_id": skill, "status": "error", "reason": reason, "completed_steps": steps}),
        )
    } else if allow_non_workspace && reason["guard_id"] == "cargo.workspace" {
        (
            Status::Pass,
            json!({"skill_id": skill, "status": "skipped_non_workspace", "guard_id": reason["guard_id"], "diagnostic": reason["diagnostic"]}),
        )
    } else {
        (
            Status::Guard,
            json!({"skill_id": skill, "status": "fallback_required", "reason": reason, "completed_steps": steps}),
        )
    };
    Evaluation {
        status,
        summary,
        raw: Some(raw),
    }
}

fn preflight(
    root: &Path,
    args: CargoArgs,
    license: Option<String>,
    require_clean: bool,
    allow_non_workspace: bool,
) -> Evaluation {
    let license = license.filter(|value| !value.is_empty());
    let version = args.version.filter(|value| !value.is_empty());
    let params = json!({"require_lockfile": !args.no_lockfile, "expected_license": license, "expected_version": version});
    let report = match cargo::run_for_check(root, root.display().to_string(), &params) {
        Ok(cargo::PreflightOutcome::Report { report, .. }) => report,
        Ok(cargo::PreflightOutcome::Deopt {
            reason,
            completed_steps,
            ..
        }) => {
            return deopt(
                PREFLIGHT,
                json!(reason),
                completed_steps,
                allow_non_workspace,
            );
        }
        Err(error) => return Evaluation::error(PREFLIGHT, error),
    };
    let (mut passed, mut failed) = match summarize_checks(&report, Some(CLEAN_WORKTREE)) {
        Ok(checks) => checks,
        Err(error) => return Evaluation::error(PREFLIGHT, error),
    };
    let dirty = if require_clean {
        match git::clean_worktree(root) {
            Ok(true) => {
                passed.push(CLEAN_WORKTREE);
                Some(false)
            }
            Ok(false) => {
                failed.push(json!({"id": CLEAN_WORKTREE, "status": "fail", "diagnostics": ["Git worktree has changes; a release preflight requires a clean worktree."], "evidence": {"dirty": true}}));
                Some(true)
            }
            Err(error) => return Evaluation::error(PREFLIGHT, error),
        }
    } else {
        None
    };
    let Some(members) = report["members"].as_array() else {
        return Evaluation::error(PREFLIGHT, "native report omitted members");
    };
    let brief: Vec<_> = members.iter().take(16).map(|member| json!({"name": member["name"], "version": member["version"], "license": member["license"]})).collect();
    let passed_all = failed.is_empty();
    let mut summary = json!({
        "skill_id": PREFLIGHT, "status": "fast_result", "release_ready": passed_all && dirty == Some(false),
        "require_clean": require_clean, "worktree_dirty": dirty, "passed_checks": passed, "failed_checks": failed,
        "member_count": members.len(), "members": brief,
    });
    if !require_clean {
        summary["ignored_checks"] = json!([CLEAN_WORKTREE]);
    }
    if members.len() > brief.len() {
        summary["members_truncated"] = json!(members.len() - brief.len());
    }
    if let Some(license) = license {
        summary["expected_license"] = json!(license);
    }
    if let Some(version) = version {
        summary["expected_version"] = json!(version);
    }
    Evaluation {
        status: if passed_all {
            Status::Pass
        } else {
            Status::Fail
        },
        summary,
        raw: Some(report),
    }
}

fn evaluate_ci(root: &Path, args: CiArgs, release: bool) -> Evaluation {
    let options = match args.into_options() {
        Ok(options) => options,
        Err(error) => return Evaluation::error(CI, error),
    };
    let config = match resolve_gate_ci(root, &options) {
        Ok(config) => config,
        Err(error) => return Evaluation::error(CI, error),
    };
    // Legacy release intent excludes a trigger override or --no-default-triggers alone.
    if release && !config.has_ci_intent {
        return Evaluation {
            status: Status::Pass,
            summary: json!({"skill_id": CI, "status": "skipped_no_workflows"}),
            raw: None,
        };
    }
    let params = json!({"required_workflows": config.required_workflows, "required_triggers": config.required_triggers, "rules": config.rules});
    let report = match ci::run_for_gate_with_scope(
        root,
        root.display().to_string(),
        &params,
        config.scope_required_workflows,
    ) {
        Ok(ci::CiOutcome::Report { report, .. }) => report,
        Ok(ci::CiOutcome::Deopt { reason, checkpoint }) => {
            let steps = checkpoint
                .completed_steps
                .into_iter()
                .map(|step| step.id)
                .collect();
            return deopt(CI, json!(reason), steps, false);
        }
        Err(error) => return Evaluation::error(CI, error),
    };
    let (passed, mut failed) = match summarize_checks(&report, None) {
        Ok(checks) => checks,
        Err(error) => return Evaluation::error(CI, error),
    };
    let no_workflows = report["workflow_count"] == 0;
    if no_workflows {
        failed.insert(0, json!({"id": "workflows_present", "status": "fail", "diagnostics": ["No GitHub Actions workflows found under .github/workflows"]}));
    }
    let compliant = report["compliant"] == true && failed.is_empty();
    let mut summary = json!({
        "skill_id": CI, "status": if no_workflows { "no_workflows" } else { "fast_result" }, "compliant": compliant,
        "workflow_count": report["workflow_count"], "workflows": report["workflows"], "passed_checks": passed, "failed_checks": failed,
    });
    if let Some(path) = config.config_source {
        summary["config_source"] = json!(path.display().to_string());
    }
    Evaluation {
        status: if compliant {
            Status::Pass
        } else {
            Status::Fail
        },
        summary,
        raw: Some(report),
    }
}

fn summarize_checks<'a>(
    report: &'a Value,
    skip_id: Option<&str>,
) -> Result<(Vec<&'a str>, Vec<Value>), &'static str> {
    let mut passed = Vec::new();
    let mut failed = Vec::new();
    for check in report["checks"]
        .as_array()
        .ok_or("native report omitted checks")?
    {
        let id = check["id"].as_str().ok_or("native check omitted its ID")?;
        if skip_id == Some(id) {
            continue;
        }
        match check["status"].as_str() {
            Some("pass") => passed.push(id),
            Some("fail") => {
                let mut summary = json!({"id": id, "status": "fail"});
                if let Some(diagnostics) = check["diagnostics"]
                    .as_array()
                    .filter(|items| !items.is_empty())
                {
                    summary["diagnostics"] = json!(&diagnostics[..diagnostics.len().min(5)]);
                }
                if check["evidence"]
                    .as_object()
                    .is_some_and(|evidence| !evidence.is_empty())
                {
                    summary["evidence"] = check["evidence"].clone();
                }
                failed.push(summary);
            }
            _ => return Err("native check reported an unexpected status"),
        }
    }
    Ok((passed, failed))
}
