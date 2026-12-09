//! Read-only repository checks shared by the CLI and MCP.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{cargo, ci, git, reader::ReadOnlyFs};

const CONFIG_FILE: &str = ".tracejit.toml";
const LEGACY_CONFIG_FILE: &str = ".tracejit-ci.json";
const CLEAN_WORKTREE: &str = "git.clean_worktree";
const CARGO_CHECKS: &[(&str, &[&str])] = &[
    (
        "cargo.lockfile",
        &["lockfile_present", "lockfile_consistency"],
    ),
    (
        "cargo.preflight",
        &[
            "member_metadata",
            "consistent_versions",
            "path_dependencies",
            "external_dependencies",
        ],
    ),
    ("license.spdx_metadata", &["consistent_licenses"]),
];
const CI_CHECKS: &[(&str, &str)] = &[
    ("ci.required_workflows", "workflow:"),
    ("ci.required_triggers", "trigger:"),
];

pub fn check_ids() -> impl Iterator<Item = &'static str> {
    CARGO_CHECKS
        .iter()
        .map(|(id, _)| *id)
        .chain(CI_CHECKS.iter().map(|(id, _)| *id))
        .chain(std::iter::once(CLEAN_WORKTREE))
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Preset {
    #[default]
    RustPersonal,
    Release,
    Ci,
}

impl std::str::FromStr for Preset {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "rust-personal" => Ok(Self::RustPersonal),
            "release" => Ok(Self::Release),
            "ci" => Ok(Self::Ci),
            _ => Err("expected rust-personal, release, or ci"),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CheckConfig {
    preset: Preset,
    license: LicenseConfig,
    cargo: CargoConfig,
    ci: CiConfig,
    checks: ChecksConfig,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LicenseConfig {
    spdx: String,
}

impl Default for LicenseConfig {
    fn default() -> Self {
        Self {
            spdx: "GPL-3.0-only".into(),
        }
    }
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CargoConfig {
    require_lockfile: bool,
}

impl Default for CargoConfig {
    fn default() -> Self {
        Self {
            require_lockfile: true,
        }
    }
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CiConfig {
    required_workflows: Vec<String>,
    required_triggers: Vec<String>,
}

impl Default for CiConfig {
    fn default() -> Self {
        Self {
            required_workflows: Vec::new(),
            required_triggers: vec!["push".into(), "pull_request".into()],
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ChecksConfig {
    disable: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct CheckResult {
    pub id: &'static str,
    pub passed: bool,
    pub diagnostics: Vec<String>,
}

impl CheckResult {
    fn new(id: &'static str) -> Self {
        Self {
            id,
            passed: true,
            diagnostics: Vec::new(),
        }
    }

    fn add_native_check(&mut self, check: &NativeCheck) {
        self.passed &= check.status == NativeStatus::Pass;
        self.diagnostics.extend(check.diagnostics.iter().cloned());
    }

    fn fail(&mut self, diagnostic: impl Into<String>) {
        self.passed = false;
        self.diagnostics.push(diagnostic.into());
    }
}

#[derive(Debug, Serialize)]
pub struct CheckReport {
    pub root: String,
    pub preset: Preset,
    pub checks_run: usize,
    pub checks_passed: usize,
    pub elapsed_ms: u128,
    pub results: Vec<CheckResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub migration_notice: Option<&'static str>,
}

impl CheckReport {
    pub fn passed(&self) -> bool {
        self.checks_passed == self.checks_run
    }

    pub fn text(&self, verbose: bool) -> String {
        let outcome = if self.passed() {
            format!("PASS {}/{}", self.checks_passed, self.checks_run)
        } else {
            format!(
                "FAIL {}/{}",
                self.checks_run - self.checks_passed,
                self.checks_run
            )
        };
        let mut output = format!("tracejit check: {outcome} ({} ms)", self.elapsed_ms);
        for result in &self.results {
            if verbose {
                let status = if result.passed { "PASS" } else { "FAIL" };
                write!(output, "\n  {status} {}", result.id).unwrap();
                for diagnostic in &result.diagnostics {
                    write!(output, "\n    {}", single_line(diagnostic)).unwrap();
                }
            } else if !result.passed {
                let diagnostic = result
                    .diagnostics
                    .first()
                    .map_or_else(|| "Check failed.".into(), |text| single_line(text));
                write!(output, "\n  FAIL {}  {diagnostic}", result.id).unwrap();
            }
        }
        if let Some(notice) = self.migration_notice {
            write!(output, "\n  {notice}").unwrap();
        }
        output
    }
}

fn single_line(text: &str) -> String {
    text.chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

#[derive(Debug, thiserror::Error)]
pub enum CheckError {
    #[error("cannot open workspace root: {0}")]
    InvalidRoot(String),
    #[error("invalid .tracejit.toml: {0}")]
    InvalidConfig(String),
    #[error("invalid check selection: {0}")]
    InvalidSelection(String),
    #[error("unable to check {0}: {1}")]
    Unavailable(&'static str, String),
}

/// Check the configured preset or the supplied IDs against the chosen workspace.
pub fn check_workspace(
    root: &Path,
    preset_override: Option<Preset>,
    requested: Option<&[String]>,
) -> Result<CheckReport, CheckError> {
    let started = Instant::now();
    let root = root
        .canonicalize()
        .map_err(|error| CheckError::InvalidRoot(error.to_string()))?;
    let mut fs =
        ReadOnlyFs::open(&root).map_err(|error| CheckError::InvalidRoot(error.to_string()))?;
    let has_config = fs
        .exists(CONFIG_FILE)
        .map_err(|error| CheckError::InvalidConfig(error.to_string()))?;
    let config: CheckConfig = if has_config {
        let text = fs
            .read_untracked(CONFIG_FILE)
            .map_err(|error| CheckError::InvalidConfig(error.to_string()))?;
        toml::from_str(&text)
            .map_err(|error| CheckError::InvalidConfig(error.message().to_owned()))?
    } else {
        CheckConfig::default()
    };
    validate_config(&config)?;
    let preset = preset_override.unwrap_or(config.preset);
    let selected = select_checks(&config, preset, requested)?;
    let migration_notice = if !has_config
        && fs
            .exists(LEGACY_CONFIG_FILE)
            .map_err(|error| CheckError::InvalidConfig(error.to_string()))?
    {
        Some("Migrate .tracejit-ci.json to .tracejit.toml with the template from tracejit init.")
    } else {
        None
    };

    let root_display = root.display().to_string();
    let mut results = Vec::with_capacity(selected.len());
    run_cargo_checks(&root, &root_display, &config, &selected, &mut results)?;
    run_ci_checks(&root, &root_display, &config, &selected, &mut results)?;
    if selected.contains(CLEAN_WORKTREE) {
        let clean = git::clean_worktree(&root)
            .map_err(|error| CheckError::Unavailable(CLEAN_WORKTREE, error))?;
        let mut result = CheckResult::new(CLEAN_WORKTREE);
        if !clean {
            result.fail("Git worktree has changes.");
        }
        results.push(result);
    }
    results.sort_by_key(|result| result.id);
    Ok(CheckReport {
        root: root_display,
        preset,
        checks_run: results.len(),
        checks_passed: results.iter().filter(|result| result.passed).count(),
        elapsed_ms: started.elapsed().as_millis(),
        results,
        migration_notice,
    })
}

fn validate_config(config: &CheckConfig) -> Result<(), CheckError> {
    if config.license.spdx.trim().is_empty() || config.license.spdx.contains(char::is_control) {
        return Err(CheckError::InvalidConfig(
            "license.spdx must be a non-empty, single-line value".into(),
        ));
    }
    for name in &config.ci.required_workflows {
        if name.contains(['/', '\\', ':'])
            || name.contains(char::is_control)
            || !(name.ends_with(".yml") || name.ends_with(".yaml"))
        {
            return Err(CheckError::InvalidConfig(format!(
                "expected a .yml or .yaml workflow filename, got {name:?}"
            )));
        }
    }
    for trigger in &config.ci.required_triggers {
        if trigger.trim().is_empty() || trigger.contains(char::is_control) {
            return Err(CheckError::InvalidConfig(
                "ci.required_triggers must contain non-empty trigger names".into(),
            ));
        }
    }
    for id in &config.checks.disable {
        if !check_ids().any(|known| known == id) {
            return Err(CheckError::InvalidConfig(format!(
                "unknown check ID {id:?} in checks.disable"
            )));
        }
    }
    Ok(())
}

fn select_checks(
    config: &CheckConfig,
    preset: Preset,
    requested: Option<&[String]>,
) -> Result<BTreeSet<&'static str>, CheckError> {
    let disabled = config
        .checks
        .disable
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if let Some(requested) = requested {
        if requested.is_empty() {
            return Err(CheckError::InvalidSelection(
                "provide at least one check ID".into(),
            ));
        }
        return requested
            .iter()
            .map(|id| {
                if disabled.contains(id.as_str()) {
                    return Err(CheckError::InvalidSelection(format!(
                        "{id:?} is disabled by {CONFIG_FILE}"
                    )));
                }
                check_ids()
                    .find(|known| *known == id)
                    .ok_or_else(|| CheckError::InvalidSelection(format!("unknown check ID {id:?}")))
            })
            .collect();
    }
    let selected: BTreeSet<_> = check_ids()
        .filter(|id| !disabled.contains(id))
        .filter(|id| match preset {
            Preset::RustPersonal => *id != CLEAN_WORKTREE,
            Preset::Release => true,
            Preset::Ci => id.starts_with("ci."),
        })
        .collect();
    if selected.is_empty() {
        return Err(CheckError::InvalidConfig(
            "the selected preset has no enabled checks".into(),
        ));
    }
    Ok(selected)
}

fn run_cargo_checks(
    root: &Path,
    root_display: &str,
    config: &CheckConfig,
    selected: &BTreeSet<&str>,
    results: &mut Vec<CheckResult>,
) -> Result<(), CheckError> {
    let mut groups = CARGO_CHECKS.iter().filter(|(id, _)| selected.contains(id));
    let Some(first) = groups.next() else {
        return Ok(());
    };
    let params = json!({
        "require_lockfile": config.cargo.require_lockfile,
        "expected_license": config.license.spdx,
    });
    let outcome = cargo::run_for_check(root, root_display.into(), &params)
        .map_err(|error| CheckError::Unavailable("Cargo workspace", error))?;
    let report = match outcome {
        cargo::PreflightOutcome::Report { report, .. } => native_report("Cargo workspace", report)?,
        cargo::PreflightOutcome::Deopt { reason, .. } => {
            return Err(CheckError::Unavailable(
                "Cargo workspace",
                reason.diagnostic,
            ));
        }
    };
    for &(id, native_ids) in std::iter::once(first).chain(groups) {
        let mut result = CheckResult::new(id);
        for native_id in native_ids {
            let check = report
                .checks
                .iter()
                .find(|check| check.id == *native_id)
                .ok_or_else(|| {
                    CheckError::Unavailable(id, format!("native report omitted {native_id}"))
                })?;
            result.add_native_check(check);
        }
        results.push(result);
    }
    Ok(())
}

fn run_ci_checks(
    root: &Path,
    root_display: &str,
    config: &CheckConfig,
    selected: &BTreeSet<&str>,
    results: &mut Vec<CheckResult>,
) -> Result<(), CheckError> {
    let mut groups = CI_CHECKS.iter().filter(|(id, _)| selected.contains(id));
    let Some(first) = groups.next() else {
        return Ok(());
    };
    let params = json!({
        "required_workflows": config.ci.required_workflows,
        "required_triggers": config.ci.required_triggers,
    });
    let outcome = ci::run_for_check(root, root_display.into(), &params)
        .map_err(|error| CheckError::Unavailable("GitHub Actions", error))?;
    let report = match outcome {
        ci::CiOutcome::Report { report, .. } => native_report("GitHub Actions", report)?,
        ci::CiOutcome::Deopt { reason, .. } => {
            return Err(CheckError::Unavailable("GitHub Actions", reason.diagnostic));
        }
    };
    let workflow_count = report.workflow_count.ok_or_else(|| {
        CheckError::Unavailable(
            "GitHub Actions",
            "native report omitted workflow_count".into(),
        )
    })?;
    for &(id, prefix) in std::iter::once(first).chain(groups) {
        let mut result = CheckResult::new(id);
        for check in report
            .checks
            .iter()
            .filter(|check| check.id.starts_with(prefix))
        {
            result.add_native_check(check);
        }
        let needs_workflows = prefix == "workflow:" || !config.ci.required_triggers.is_empty();
        if needs_workflows && workflow_count == 0 && result.passed {
            result.fail("No GitHub Actions workflows found under .github/workflows.");
        }
        results.push(result);
    }
    Ok(())
}

#[derive(Deserialize)]
struct NativeReport {
    checks: Vec<NativeCheck>,
    workflow_count: Option<usize>,
}

#[derive(Deserialize)]
struct NativeCheck {
    id: String,
    status: NativeStatus,
    diagnostics: Vec<String>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum NativeStatus {
    Pass,
    Fail,
}

fn native_report(operator: &'static str, report: Value) -> Result<NativeReport, CheckError> {
    serde_json::from_value(report).map_err(|error| {
        CheckError::Unavailable(operator, format!("invalid native report: {error}"))
    })
}
