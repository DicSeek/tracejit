//! Read-only repository checks shared by the CLI and MCP.

mod dep_drift;
mod license_text_present;
mod locked_flag;
mod msrv_consistency;
mod no_large_or_secret_files;
mod path_dep_publishable;
mod readme_links;
mod release_metadata_complete;
mod rust_leftovers;
mod workspace_inherit;

use std::collections::BTreeSet;
use std::fmt::{self, Write as _};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::time::Instant;

use cap_std::{ambient_authority, fs::Dir, fs_utf8::Dir as Utf8Dir};
use globset::{Glob, GlobMatcher};
use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

use crate::reader::{ReadError, ReadOnlyFs};
use crate::stats::{RunRecorder, RunSource, RunStatus, record_run};
use crate::{cargo, ci, git};

pub const CONFIG_FILE: &str = ".tracejit.toml";
pub const LEGACY_CONFIG_FILE: &str = ".tracejit-ci.json";
const MIGRATION_NOTICE: &str =
    "Migrate .tracejit-ci.json to .tracejit.toml with tracejit init --migrate.";
const LOCKFILE: &str = "cargo.lockfile";
const LOCKFILE_PATH: &str = "Cargo.lock";
const CLEAN_WORKTREE: &str = "git.clean_worktree";
const REQUIRED_WORKFLOWS: &str = "ci.required_workflows";
const REQUIRED_TRIGGERS: &str = "ci.required_triggers";
const LITERAL_RULES: &str = "ci.literal_rules";
const WORKFLOW_DIR: &str = ".github/workflows";
const CARGO_CHECKS: &[(&str, &[&str])] = &[
    (LOCKFILE, &["lockfile_present", "lockfile_consistency"]),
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
    (REQUIRED_WORKFLOWS, "workflow:"),
    (REQUIRED_TRIGGERS, "trigger:"),
    (LITERAL_RULES, "rule:"),
];

pub fn check_ids() -> impl Iterator<Item = &'static str> {
    CARGO_CHECKS
        .iter()
        .map(|(id, _)| *id)
        .chain([
            license_text_present::ID,
            workspace_inherit::ID,
            msrv_consistency::ID,
            dep_drift::ID,
            path_dep_publishable::ID,
            release_metadata_complete::ID,
            readme_links::ID,
            rust_leftovers::ID,
        ])
        .chain(CI_CHECKS.iter().map(|(id, _)| *id))
        .chain([
            locked_flag::ID,
            CLEAN_WORKTREE,
            no_large_or_secret_files::ID,
        ])
}

/// Map a native Gate check to its static group without retaining dynamic suffixes.
pub fn gate_check_group(native_id: &str) -> Option<&'static str> {
    match native_id {
        "clean_worktree" => Some(CLEAN_WORKTREE),
        "workflows_present" => Some(REQUIRED_WORKFLOWS),
        _ => CARGO_CHECKS
            .iter()
            .find_map(|&(group, ids)| ids.contains(&native_id).then_some(group))
            .or_else(|| {
                CI_CHECKS
                    .iter()
                    .find_map(|&(group, prefix)| native_id.starts_with(prefix).then_some(group))
            }),
    }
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

#[derive(Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct CheckConfig {
    pub preset: Preset,
    pub license: LicenseConfig,
    pub cargo: CargoConfig,
    pub ci: CiConfig,
    pub checks: ChecksConfig,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct LicenseConfig {
    pub spdx: String,
}

impl Default for LicenseConfig {
    fn default() -> Self {
        Self {
            spdx: "GPL-3.0-only".into(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct CargoConfig {
    pub require_lockfile: bool,
    pub msrv_consistency: bool,
    pub require_consistent_versions: bool,
}

impl Default for CargoConfig {
    fn default() -> Self {
        Self {
            require_lockfile: true,
            msrv_consistency: true,
            require_consistent_versions: true,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct CiConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required_workflows: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required_triggers: Option<Vec<String>>,
    /// Limit Gate trigger checks to the effective required workflows when the list is nonempty.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gate_scope_required_workflows: bool,
    pub require_locked_flag: bool,
    pub rules: Vec<CiRule>,
}

impl Default for CiConfig {
    fn default() -> Self {
        Self {
            required_workflows: None,
            required_triggers: None,
            gate_scope_required_workflows: false,
            require_locked_flag: true,
            rules: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CiRule {
    pub id: String,
    pub file: String,
    #[serde(default)]
    pub contains: Vec<String>,
    #[serde(default)]
    pub not_contains: Vec<String>,
}

#[derive(Debug, Default)]
pub struct GateCiOptions {
    pub params_file: Option<PathBuf>,
    pub ignore_config: bool,
    pub workflows: Option<Vec<String>>,
    pub triggers: Option<Vec<String>>,
    pub no_default_triggers: bool,
    pub additional_rules: Vec<CiRule>,
}

#[derive(Debug)]
pub struct ResolvedCiConfig {
    pub required_workflows: Vec<String>,
    pub required_triggers: Vec<String>,
    pub scope_required_workflows: bool,
    pub rules: Vec<CiRule>,
    pub config_source: Option<PathBuf>,
    /// Gate release checks file presence, workflow selection or discovery, and rules for CI intent.
    pub has_ci_intent: bool,
}

#[derive(Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ChecksConfig {
    pub disable: Vec<String>,
    pub exceptions: Vec<CheckException>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CheckException {
    pub check: String,
    /// Workspace-relative diagnostic path or glob, for example `tests/fixtures/**`.
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct CheckResult {
    pub id: &'static str,
    pub status: CheckStatus,
    /// True only when the check completed and found no issue.
    pub passed: bool,
    /// Whether this result blocks the command or push.
    pub blocking: bool,
    pub diagnostics: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Pass,
    Fail,
    Warning,
    Skipped,
    Error,
}

impl CheckResult {
    fn new(id: &'static str) -> Self {
        Self {
            id,
            status: CheckStatus::Pass,
            passed: true,
            blocking: false,
            diagnostics: Vec::new(),
        }
    }

    fn add_native_check(&mut self, check: &NativeCheck) {
        if check.status == NativeStatus::Fail {
            self.passed = false;
            self.status = CheckStatus::Fail;
            self.blocking = true;
        }
        self.diagnostics.extend(check.diagnostics.iter().cloned());
    }

    fn fail(&mut self, diagnostic: impl Into<String>) {
        self.passed = false;
        self.status = CheckStatus::Fail;
        self.blocking = true;
        self.diagnostics.push(diagnostic.into());
    }

    fn warn(&mut self, diagnostic: impl Into<String>) {
        if self.status == CheckStatus::Pass {
            self.status = CheckStatus::Warning;
        }
        self.passed = false;
        self.diagnostics.push(diagnostic.into());
    }
}

#[derive(Debug, Serialize)]
pub struct CheckReport {
    pub status: CheckStatus,
    pub root: String,
    pub preset: Preset,
    pub checks_run: usize,
    pub checks_passed: usize,
    pub checks_failed: usize,
    pub checks_warned: usize,
    pub checks_skipped: usize,
    pub checks_errored: usize,
    pub elapsed_ms: u128,
    pub results: Vec<CheckResult>,
    pub used_exceptions: Vec<UsedException>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub migration_notice: Option<&'static str>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct UsedException {
    pub check: String,
    pub path: String,
    pub reason: String,
    pub findings: usize,
}

impl CheckReport {
    pub fn passed(&self) -> bool {
        self.results
            .iter()
            .all(|result| result.status == CheckStatus::Pass)
    }

    pub fn has_blocking(&self) -> bool {
        self.results.iter().any(|result| result.blocking)
    }

    pub fn has_errors(&self) -> bool {
        self.checks_errored > 0
    }

    pub fn text(&self, verbose: bool) -> String {
        let mut output = format!(
            "TraceJIT · {} 通过 · {} 失败 · {} 警告 · {} 跳过 · {} 执行错误 · {} ms",
            self.checks_passed,
            self.checks_failed,
            self.checks_warned,
            self.checks_skipped,
            self.checks_errored,
            self.elapsed_ms
        );
        match self.status {
            CheckStatus::Fail => output.push_str("\n结果：存在阻断项"),
            CheckStatus::Error => output.push_str("\n结果：检查执行错误"),
            CheckStatus::Warning => output.push_str("\n结果：有未阻断警告"),
            CheckStatus::Pass | CheckStatus::Skipped => {}
        }
        for result in &self.results {
            if verbose
                || matches!(
                    result.status,
                    CheckStatus::Fail | CheckStatus::Warning | CheckStatus::Error
                )
            {
                let status = match result.status {
                    CheckStatus::Pass => "通过",
                    CheckStatus::Fail => "失败",
                    CheckStatus::Warning => "警告",
                    CheckStatus::Skipped => "跳过",
                    CheckStatus::Error => "执行错误",
                };
                write!(output, "\n\n{status}  {}", result.id).unwrap();
                for diagnostic in &result.diagnostics {
                    write!(output, "\n  {}", single_line(diagnostic)).unwrap();
                }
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
    #[error("invalid check configuration: {0}")]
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
    check_workspace_once(root, preset_override, requested, Instant::now()).1
}

/// Check a workspace once and record its outcome. `None` uses the per-user
/// recorder. The report or error is returned unchanged if recording fails.
pub fn check_and_record(
    root: &Path,
    preset_override: Option<Preset>,
    requested: Option<&[String]>,
    mode: &'static str,
    source: RunSource,
    recorder: Option<&RunRecorder>,
) -> Result<CheckReport, CheckError> {
    let started = Instant::now();
    let (root, result) = check_workspace_once(root, preset_override, requested, started);
    let (status, elapsed_ms) = match &result {
        Ok(report) if report.has_errors() => (RunStatus::Error, report.elapsed_ms),
        Ok(report) if !report.has_blocking() => (RunStatus::Passed, report.elapsed_ms),
        Ok(report) => (RunStatus::Failed, report.elapsed_ms),
        Err(_) => (RunStatus::Error, started.elapsed().as_millis()),
    };
    let failed = result
        .iter()
        .flat_map(|report| &report.results)
        .filter(|check| check.status == CheckStatus::Fail)
        .map(|check| check.id);
    record_run(
        recorder,
        root.as_deref(),
        mode,
        source,
        status,
        elapsed_ms,
        failed,
    );
    result
}

fn check_workspace_once(
    root: &Path,
    preset_override: Option<Preset>,
    requested: Option<&[String]>,
    started: Instant,
) -> (Option<PathBuf>, Result<CheckReport, CheckError>) {
    match open_workspace(root) {
        Ok((root, mut fs)) => {
            let result = check_open_workspace(&root, &mut fs, preset_override, requested, started);
            (Some(root), result)
        }
        Err(error) => (None, Err(error)),
    }
}

fn check_open_workspace(
    root: &Path,
    fs: &mut ReadOnlyFs,
    preset_override: Option<Preset>,
    requested: Option<&[String]>,
    started: Instant,
) -> Result<CheckReport, CheckError> {
    let LoadedConfig {
        config,
        migration_notice,
        ..
    } = load_workspace_config(fs)?;
    let preset = preset_override.unwrap_or(config.preset);
    let selected = select_checks(&config, preset, requested)?;

    let root_display = root.display().to_string();
    let mut results = Vec::with_capacity(selected.len());
    let msrv = match run_cargo_checks(root, &root_display, fs, &config, &selected, &mut results) {
        Ok(msrv) => msrv,
        Err(error) => {
            results.push(error_result(error));
            None
        }
    };
    let scan_files = selected.contains(no_large_or_secret_files::ID);
    let lockfile_exists = if selected.contains(LOCKFILE) && config.cargo.require_lockfile {
        match fs.exists(LOCKFILE_PATH) {
            Ok(exists) => exists,
            Err(error) => {
                results.push(error_result(CheckError::Unavailable(
                    LOCKFILE,
                    error.to_string(),
                )));
                false
            }
        }
    } else {
        false
    };
    if scan_files || lockfile_exists {
        let id = if scan_files {
            no_large_or_secret_files::ID
        } else {
            LOCKFILE
        };
        let index = match git::worktree_index(root) {
            Ok(index) => index,
            Err(error) => {
                results.push(error_result(CheckError::Unavailable(id, error)));
                None
            }
        };
        if lockfile_exists
            && index
                .as_ref()
                .is_some_and(|index| !git::tracks_regular_file(index, LOCKFILE_PATH))
            && let Some(result) = results.iter_mut().find(|result| result.id == LOCKFILE)
        {
            result.fail("Cargo.lock must be tracked as a regular file in the Git index.");
        }
        if scan_files {
            results.push(no_large_or_secret_files::run(fs, index.as_ref()));
        }
    }
    if selected.contains(license_text_present::ID) {
        match license_text_present::run(fs, &config.license.spdx) {
            Ok(result) => results.push(result),
            Err(error) => results.push(error_result(error)),
        }
    }
    if selected.contains(readme_links::ID) {
        match readme_links::run(fs) {
            Ok(result) => results.push(result),
            Err(error) => results.push(error_result(error)),
        }
    }
    if selected.contains(rust_leftovers::ID) {
        match rust_leftovers::run(root, fs) {
            Ok(result) => results.push(result),
            Err(error) => results.push(error_result(error)),
        }
    }
    if let Err(error) = run_ci_checks(
        root,
        &root_display,
        fs,
        &config.ci,
        &selected,
        msrv,
        &mut results,
    ) {
        let fallback = if selected.contains(msrv_consistency::ID) {
            msrv_consistency::ID
        } else if selected.contains(locked_flag::ID) {
            locked_flag::ID
        } else {
            CI_CHECKS
                .iter()
                .find_map(|(id, _)| selected.contains(id).then_some(*id))
                .unwrap_or("ci.required_workflows")
        };
        results.push(error_result_for(error, fallback));
    }
    if selected.contains(CLEAN_WORKTREE) {
        match git::clean_worktree(root) {
            Ok(clean) => {
                let mut result = CheckResult::new(CLEAN_WORKTREE);
                if !clean {
                    result.fail("Git worktree has changes.");
                }
                results.push(result);
            }
            Err(error) => {
                results.push(error_result(CheckError::Unavailable(CLEAN_WORKTREE, error)))
            }
        }
    }
    let used_exceptions = apply_exceptions(&mut results, &config.checks.exceptions)?;
    results.sort_by_key(|result| result.id);
    Ok(CheckReport {
        status: if results
            .iter()
            .any(|result| result.status == CheckStatus::Error)
        {
            CheckStatus::Error
        } else if results
            .iter()
            .any(|result| result.status == CheckStatus::Fail)
        {
            CheckStatus::Fail
        } else if results
            .iter()
            .any(|result| result.status == CheckStatus::Warning)
        {
            CheckStatus::Warning
        } else if results
            .iter()
            .any(|result| result.status == CheckStatus::Skipped)
        {
            CheckStatus::Skipped
        } else {
            CheckStatus::Pass
        },
        root: root_display,
        preset,
        checks_run: results.len(),
        checks_passed: results
            .iter()
            .filter(|result| result.status == CheckStatus::Pass)
            .count(),
        checks_failed: results
            .iter()
            .filter(|result| result.status == CheckStatus::Fail)
            .count(),
        checks_warned: results
            .iter()
            .filter(|result| result.status == CheckStatus::Warning)
            .count(),
        checks_skipped: results
            .iter()
            .filter(|result| result.status == CheckStatus::Skipped)
            .count(),
        checks_errored: results
            .iter()
            .filter(|result| result.status == CheckStatus::Error)
            .count(),
        elapsed_ms: started.elapsed().as_millis(),
        results,
        used_exceptions,
        migration_notice,
    })
}

/// Resolve CI parameters for Gate, including the source and release intent.
pub fn resolve_gate_ci(
    root: &Path,
    options: &GateCiOptions,
) -> Result<ResolvedCiConfig, CheckError> {
    let (root, mut fs) = open_workspace(root)?;
    let (ci, config_source, from_toml) = if let Some(path) = &options.params_file {
        let source = root.join(path);
        (load_params_file(&source)?, Some(source), false)
    } else {
        let loaded = if options.ignore_config {
            LoadedConfig::default()
        } else {
            load_workspace_config(&mut fs)?
        };
        (
            loaded.config.ci,
            loaded.source.map(|file| root.join(file)),
            loaded.source == Some(CONFIG_FILE),
        )
    };
    let required_workflows = match options.workflows.clone().or(ci.required_workflows) {
        Some(workflows) => workflows,
        None if from_toml || config_source.is_none() => discover_workflows(&root, &fs)?,
        None => Vec::new(),
    };
    let default_discovery_triggers = config_source.is_none()
        && !options.no_default_triggers
        && matches!(required_workflows.as_slice(), [name] if name.eq_ignore_ascii_case("ci.yml") || name.eq_ignore_ascii_case("ci.yaml"));
    let required_triggers = match options.triggers.clone().or(ci.required_triggers) {
        Some(triggers) => triggers,
        None if from_toml || default_discovery_triggers => default_triggers(),
        None => Vec::new(),
    };
    let mut rules = ci.rules;
    rules.extend(options.additional_rules.iter().cloned());
    validate_ci_fields(&required_workflows, &required_triggers, &rules)?;

    let has_ci_intent = config_source.is_some()
        || options.workflows.is_some()
        || !required_workflows.is_empty()
        || !rules.is_empty();
    Ok(ResolvedCiConfig {
        required_workflows,
        required_triggers,
        scope_required_workflows: ci.gate_scope_required_workflows,
        rules,
        config_source,
        has_ci_intent,
    })
}

fn open_workspace(root: &Path) -> Result<(PathBuf, ReadOnlyFs), CheckError> {
    let root = root
        .canonicalize()
        .map_err(|error| CheckError::InvalidRoot(error.to_string()))?;
    let fs = ReadOnlyFs::open(&root).map_err(|error| CheckError::InvalidRoot(error.to_string()))?;
    Ok((root, fs))
}

pub struct MigrationInput {
    pub existing: Option<CheckConfig>,
    pub legacy_ci: Option<CiConfig>,
}

/// Read and validate both migration inputs independently, preserving absent CI arrays.
pub fn load_migration_input(fs: &mut ReadOnlyFs) -> Result<MigrationInput, CheckError> {
    let input = read_config_files(fs)?;
    if let Some(config) = &input.existing {
        validate_config(config)?;
    }
    if let Some(ci) = &input.legacy_ci {
        validate_ci_config(ci)?;
    }
    Ok(input)
}

/// Read a TOML config within the workspace and apply the check configuration schema.
pub fn read_check_config(fs: &mut ReadOnlyFs, path: &str) -> Result<CheckConfig, CheckError> {
    let config = read_toml_config(fs, path)?;
    validate_config(&config)?;
    Ok(config)
}

fn read_toml_config(fs: &mut ReadOnlyFs, path: &str) -> Result<CheckConfig, CheckError> {
    let text = fs.read_untracked(path).map_err(invalid_config)?;
    toml::from_str(&text).map_err(invalid_toml)
}

fn read_config_files(fs: &mut ReadOnlyFs) -> Result<MigrationInput, CheckError> {
    let existing = fs
        .exists(CONFIG_FILE)
        .map_err(invalid_config)?
        .then(|| read_toml_config(fs, CONFIG_FILE))
        .transpose()?;
    let legacy_ci = fs
        .exists(LEGACY_CONFIG_FILE)
        .map_err(invalid_config)?
        .then(|| load_legacy_ci(fs, LEGACY_CONFIG_FILE))
        .transpose()?;
    Ok(MigrationInput {
        existing,
        legacy_ci,
    })
}

#[derive(Default)]
struct LoadedConfig {
    config: CheckConfig,
    source: Option<&'static str>,
    migration_notice: Option<&'static str>,
}

fn load_workspace_config(fs: &mut ReadOnlyFs) -> Result<LoadedConfig, CheckError> {
    let MigrationInput {
        existing,
        legacy_ci,
    } = read_config_files(fs)?;
    let mut loaded = LoadedConfig::default();
    if let Some(config) = existing {
        loaded.config = config;
        loaded.source = Some(CONFIG_FILE);
    }
    if let Some(legacy_ci) = legacy_ci {
        if loaded.source.is_none() {
            loaded.config.ci = legacy_ci;
            loaded.source = Some(LEGACY_CONFIG_FILE);
        } else if loaded.config.ci != legacy_ci {
            return Err(invalid_config(format!(
                "{CONFIG_FILE} and {LEGACY_CONFIG_FILE} contain different CI settings. \
                 Reconcile the [ci] section with the legacy file before removing the legacy file. \
                 {MIGRATION_NOTICE}"
            )));
        }
        loaded.migration_notice = Some(MIGRATION_NOTICE);
    }
    validate_config(&loaded.config)?;
    Ok(loaded)
}

fn load_params_file(path: &Path) -> Result<CiConfig, CheckError> {
    let filename = path.file_name().and_then(|name| name.to_str());
    let (Some(parent), Some(filename)) = (path.parent(), filename) else {
        return Err(invalid_config(format!(
            "invalid CI params path {}",
            path.display()
        )));
    };
    // Use the explicit file's parent as the read boundary, including for absolute paths.
    let mut fs = ReadOnlyFs::open(parent).map_err(invalid_config)?;
    let config = load_legacy_ci(&mut fs, filename)?;
    validate_ci_config(&config)?;
    Ok(config)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyCiConfig {
    #[serde(default, deserialize_with = "present_string_array")]
    required_workflows: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present_string_array")]
    required_triggers: Option<Vec<String>>,
    #[serde(default)]
    rules: Vec<JsonObject<CiRule>>,
}

fn present_string_array<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error> {
    Vec::<String>::deserialize(deserializer).map(Some)
}

// Serde's derived struct deserializer also accepts positional sequences.
struct JsonObject<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for JsonObject<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = JsonObject<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(JsonObject)
            }
        }

        deserializer.deserialize_map(ObjectVisitor(PhantomData))
    }
}

fn load_legacy_ci(fs: &mut ReadOnlyFs, path: &str) -> Result<CiConfig, CheckError> {
    let text = fs.read_untracked(path).map_err(invalid_config)?;
    let JsonObject(legacy): JsonObject<LegacyCiConfig> =
        serde_json::from_str(&text).map_err(|error| {
            invalid_config(format!(
                "{path} is malformed or does not match the CI JSON schema at line {}, column {}",
                error.line(),
                error.column(),
            ))
        })?;
    Ok(CiConfig {
        required_workflows: legacy.required_workflows,
        required_triggers: legacy.required_triggers,
        rules: legacy
            .rules
            .into_iter()
            .map(|JsonObject(rule)| rule)
            .collect(),
        ..CiConfig::default()
    })
}

fn invalid_config(error: impl fmt::Display) -> CheckError {
    CheckError::InvalidConfig(error.to_string())
}

fn error_result(error: CheckError) -> CheckResult {
    let (id, diagnostic) = match error {
        CheckError::Unavailable(id, diagnostic) => (id, diagnostic),
        other => ("check.execution", other.to_string()),
    };
    let mut result = CheckResult::new(id);
    result.status = CheckStatus::Error;
    result.passed = false;
    result.blocking = true;
    result.diagnostics.push(diagnostic);
    result
}

fn error_result_for(error: CheckError, fallback_id: &'static str) -> CheckResult {
    match error {
        CheckError::Unavailable("Cargo workspace" | "GitHub Actions", diagnostic) => {
            error_result(CheckError::Unavailable(fallback_id, diagnostic))
        }
        error => error_result(error),
    }
}

fn invalid_toml(error: toml::de::Error) -> CheckError {
    // Parser errors can quote field values, including literal rule needles.
    let message = error.message();
    let detail = if message.starts_with("unknown field") {
        "unknown field"
    } else if message.starts_with("invalid type") {
        "invalid field type"
    } else if message.starts_with("missing field") {
        "missing required field"
    } else {
        "malformed TOML or invalid configuration field"
    };
    let location = error
        .span()
        .map_or_else(String::new, |span| format!(" at byte {}", span.start));
    invalid_config(format!("{CONFIG_FILE}: {detail}{location}"))
}

fn validate_config(config: &CheckConfig) -> Result<(), CheckError> {
    if config.license.spdx.trim().is_empty() || config.license.spdx.contains(char::is_control) {
        return Err(CheckError::InvalidConfig(
            "license.spdx must be a non-empty, single-line value".into(),
        ));
    }
    for (index, id) in config.checks.disable.iter().enumerate() {
        if !check_ids().any(|known| known == id) {
            return Err(CheckError::InvalidConfig(format!(
                "unknown check ID at checks.disable[{index}]"
            )));
        }
    }
    for (index, exception) in config.checks.exceptions.iter().enumerate() {
        if exception.check != no_large_or_secret_files::ID {
            return Err(CheckError::InvalidConfig(format!(
                "checks.exceptions[{index}].check currently supports only {}",
                no_large_or_secret_files::ID
            )));
        }
        if exception.reason.trim().is_empty() || exception.reason.contains(char::is_control) {
            return Err(CheckError::InvalidConfig(format!(
                "checks.exceptions[{index}].reason must be non-empty and single-line"
            )));
        }
        if exception.path.is_empty()
            || exception.path.starts_with('/')
            || exception.path.contains(['\\', ':'])
            || exception
                .path
                .split('/')
                .any(|part| part == ".." || part == "." || part.is_empty())
        {
            return Err(CheckError::InvalidConfig(format!(
                "checks.exceptions[{index}].path must be a safe workspace-relative path or glob"
            )));
        }
        Glob::new(&exception.path).map_err(|_| {
            CheckError::InvalidConfig(format!(
                "checks.exceptions[{index}].path is not a valid glob"
            ))
        })?;
    }
    validate_ci_config(&config.ci)
}

fn apply_exceptions(
    results: &mut [CheckResult],
    exceptions: &[CheckException],
) -> Result<Vec<UsedException>, CheckError> {
    let mut used = Vec::new();
    for exception in exceptions {
        let matcher: GlobMatcher = Glob::new(&exception.path)
            .map_err(|_| CheckError::InvalidConfig("invalid exception glob".into()))?
            .compile_matcher();
        let Some(result) = results
            .iter_mut()
            .find(|result| result.id == exception.check)
        else {
            continue;
        };
        let mut remaining = Vec::with_capacity(result.diagnostics.len());
        let mut findings = 0;
        for diagnostic in result.diagnostics.drain(..) {
            if exception_path(&diagnostic).is_some_and(|path| matcher.is_match(path)) {
                findings += 1;
            } else {
                remaining.push(diagnostic);
            }
        }
        result.diagnostics = remaining;
        if findings > 0 {
            used.push(UsedException {
                check: exception.check.clone(),
                path: exception.path.clone(),
                reason: exception.reason.clone(),
                findings,
            });
        }
        if result.diagnostics.is_empty() && result.status == CheckStatus::Fail {
            result.status = CheckStatus::Skipped;
            result.blocking = false;
        }
    }
    Ok(used)
}

fn exception_path(diagnostic: &str) -> Option<&str> {
    let start = diagnostic.find('"')? + 1;
    let tail = &diagnostic[start..];
    let end = tail.find('"').or_else(|| tail.find(": "))?;
    let path = &tail[..end];
    let reason = tail[end..].to_ascii_lowercase();
    let eligible = [
        "tracked .env file",
        "private key header",
        "file exceeds the 4 mib limit",
    ]
    .iter()
    .any(|reason_text| reason.contains(reason_text));
    (eligible && !path.is_empty() && !path.contains(char::is_control)).then_some(path)
}

fn validate_ci_config(config: &CiConfig) -> Result<(), CheckError> {
    validate_ci_fields(
        config.required_workflows.as_deref().unwrap_or_default(),
        config.required_triggers.as_deref().unwrap_or_default(),
        &config.rules,
    )
}

fn validate_ci_fields(
    required_workflows: &[String],
    required_triggers: &[String],
    rules: &[CiRule],
) -> Result<(), CheckError> {
    for (index, name) in required_workflows.iter().enumerate() {
        if name.contains(['/', '\\', ':'])
            || name.contains(char::is_control)
            || !ci::has_workflow_extension(name)
        {
            return Err(CheckError::InvalidConfig(format!(
                "ci.required_workflows[{index}] must be a .yml or .yaml workflow filename"
            )));
        }
    }
    for trigger in required_triggers {
        if trigger.trim().is_empty() || trigger.contains(char::is_control) {
            return Err(CheckError::InvalidConfig(
                "ci.required_triggers must contain non-empty trigger names".into(),
            ));
        }
    }
    validate_ci_rules(rules)
}

fn validate_ci_rules(rules: &[CiRule]) -> Result<(), CheckError> {
    let mut ids = BTreeSet::new();
    for (index, rule) in rules.iter().enumerate() {
        if rule.id.is_empty()
            || !rule
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        {
            return Err(CheckError::InvalidConfig(format!(
                "ci.rules ID at index {index} must be non-empty and use only ASCII letters, digits, '_', '-', or '.'"
            )));
        }
        if !ids.insert(rule.id.as_str()) {
            return Err(CheckError::InvalidConfig(format!(
                "duplicate ci.rules ID at index {index}"
            )));
        }
        if rule.file.contains(['\\', ':'])
            || rule.file.contains(char::is_control)
            || rule
                .file
                .split('/')
                .any(|component| matches!(component, "" | "." | ".."))
        {
            return Err(CheckError::InvalidConfig(format!(
                "ci.rules[{index}].file has a noncanonical file path"
            )));
        }
        if rule.contains.is_empty() && rule.not_contains.is_empty() {
            return Err(CheckError::InvalidConfig(format!(
                "ci.rules[{index}] requires at least one contains or not_contains needle"
            )));
        }
        for (field, needles) in [
            ("contains", &rule.contains),
            ("not_contains", &rule.not_contains),
        ] {
            if needles
                .iter()
                .any(|needle| needle.trim().is_empty() || needle.contains(char::is_control))
            {
                return Err(CheckError::InvalidConfig(format!(
                    "ci.rules[{index}] requires non-blank {field} needles without control characters"
                )));
            }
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
        .filter(|id| ![readme_links::ID, rust_leftovers::ID].contains(id))
        // Presets run literal checks when configured. Explicit selection can also check an empty set.
        .filter(|id| *id != LITERAL_RULES || !config.ci.rules.is_empty())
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
    fs: &mut ReadOnlyFs,
    config: &CheckConfig,
    selected: &BTreeSet<&str>,
    results: &mut Vec<CheckResult>,
) -> Result<Option<msrv_consistency::Msrv>, CheckError> {
    let mut groups = CARGO_CHECKS
        .iter()
        .filter(|(id, _)| selected.contains(id))
        .peekable();
    let check_inheritance = selected.contains(workspace_inherit::ID);
    let check_drift = selected.contains(dep_drift::ID);
    let check_publishable = selected.contains(path_dep_publishable::ID);
    let check_metadata = selected.contains(release_metadata_complete::ID);
    let check_msrv = selected.contains(msrv_consistency::ID);
    let inspect_msrv = check_msrv && config.cargo.msrv_consistency;
    if check_msrv && !inspect_msrv {
        results.push(CheckResult::new(msrv_consistency::ID));
    }
    let inspect_index =
        check_inheritance || check_drift || check_publishable || check_metadata || inspect_msrv;
    if groups.peek().is_none() && !inspect_index {
        return Ok(None);
    }
    let params = json!({
        "require_lockfile": config.cargo.require_lockfile,
        "expected_license": config.license.spdx,
    });
    let mut inheritance = None;
    let mut drift = None;
    let mut publishable = None;
    let mut metadata = None;
    let mut msrv = Ok(None);
    let mut inspect = |index: cargo::WorkspaceIndex<'_>| {
        if inspect_msrv {
            msrv = msrv_consistency::Msrv::from_packages(&index).map(Some);
        }
        if check_drift {
            drift = Some(dep_drift::run(&index));
        }
        if check_publishable {
            publishable = Some(path_dep_publishable::run(&index));
        }
        if check_metadata {
            metadata = Some(release_metadata_complete::run(&index, fs));
        }
        if check_inheritance {
            inheritance = Some(workspace_inherit::run(index));
        }
    };
    let outcome = match cargo::run_for_standard_checks(
        root,
        root_display.into(),
        &params,
        inspect_index.then_some(&mut inspect),
    ) {
        Ok(outcome) => outcome,
        Err(error) => {
            let id = if check_msrv {
                msrv_consistency::ID
            } else if check_inheritance {
                workspace_inherit::ID
            } else if check_drift {
                dep_drift::ID
            } else if check_publishable {
                path_dep_publishable::ID
            } else if check_metadata {
                release_metadata_complete::ID
            } else {
                groups.peek().map_or("cargo.preflight", |(id, _)| *id)
            };
            results.push(error_result(CheckError::Unavailable(id, error)));
            return Ok(None);
        }
    };
    let report = match outcome {
        cargo::PreflightOutcome::Report { report, .. } => {
            match native_report("Cargo workspace", report) {
                Ok(report) => report,
                Err(error) => {
                    let id = if check_msrv {
                        msrv_consistency::ID
                    } else if check_inheritance {
                        workspace_inherit::ID
                    } else if check_drift {
                        dep_drift::ID
                    } else if check_publishable {
                        path_dep_publishable::ID
                    } else if check_metadata {
                        release_metadata_complete::ID
                    } else {
                        groups.peek().map_or("cargo.preflight", |(id, _)| *id)
                    };
                    results.push(error_result(CheckError::Unavailable(id, error.to_string())));
                    return Ok(None);
                }
            }
        }
        cargo::PreflightOutcome::Deopt { reason, .. } => {
            let id = if check_msrv {
                msrv_consistency::ID
            } else if check_inheritance {
                workspace_inherit::ID
            } else if check_drift {
                dep_drift::ID
            } else if check_publishable {
                path_dep_publishable::ID
            } else if check_metadata {
                release_metadata_complete::ID
            } else {
                groups.peek().map_or("cargo.preflight", |(id, _)| *id)
            };
            results.push(error_result(CheckError::Unavailable(id, reason.diagnostic)));
            return Ok(None);
        }
    };
    if let Some(result) = inheritance {
        match result {
            Ok(result) => results.push(result),
            Err(error) => results.push(error_result_for(error, workspace_inherit::ID)),
        }
    }
    if let Some(result) = drift {
        match result {
            Ok(result) => results.push(result),
            Err(error) => results.push(error_result_for(
                CheckError::Unavailable(dep_drift::ID, error),
                dep_drift::ID,
            )),
        }
    }
    if let Some(result) = publishable {
        match result {
            Ok(result) => results.push(result),
            Err(error) => results.push(error_result_for(error, path_dep_publishable::ID)),
        }
    }
    if let Some(result) = metadata {
        match result {
            Ok(result) => results.push(result),
            Err(error) => results.push(error_result_for(error, release_metadata_complete::ID)),
        }
    }
    for &(id, native_ids) in groups {
        let mut result = CheckResult::new(id);
        for native_id in native_ids {
            if *native_id == "consistent_versions" && !config.cargo.require_consistent_versions {
                continue;
            }
            let check = report.checks.iter().find(|check| check.id == *native_id);
            if let Some(check) = check {
                result.add_native_check(check);
            } else {
                result.status = CheckStatus::Error;
                result.passed = false;
                result.blocking = true;
                result
                    .diagnostics
                    .push(format!("native report omitted {native_id}"));
            }
        }
        results.push(result);
    }
    match msrv {
        Ok(msrv) => Ok(msrv),
        Err(error) => {
            results.push(error_result(CheckError::Unavailable(
                msrv_consistency::ID,
                error.to_string(),
            )));
            Ok(None)
        }
    }
}

fn run_ci_checks(
    root: &Path,
    root_display: &str,
    fs: &mut ReadOnlyFs,
    config: &CiConfig,
    selected: &BTreeSet<&str>,
    mut msrv: Option<msrv_consistency::Msrv>,
    results: &mut Vec<CheckResult>,
) -> Result<(), CheckError> {
    let mut groups = CI_CHECKS
        .iter()
        .filter(|(id, _)| selected.contains(id))
        .peekable();
    let check_locked = selected.contains(locked_flag::ID);
    if groups.peek().is_none() && !check_locked && msrv.is_none() {
        return Ok(());
    }
    if let Some(policy) = &mut msrv {
        policy.check_toolchain_file(fs)?;
    }
    if config.required_workflows.is_none() || msrv.is_some() {
        match fs.ensure_directory(WORKFLOW_DIR) {
            Ok(()) | Err(ReadError::NotFound(_)) => {}
            Err(error) => return Err(ci_unavailable(error)),
        }
    }
    let required_workflows = config.required_workflows.as_deref().unwrap_or_default();
    let defaults = default_triggers();
    let required_triggers = config.required_triggers.as_deref().unwrap_or(&defaults);
    let rules = if selected.contains(LITERAL_RULES) {
        config.rules.as_slice()
    } else {
        &[]
    };
    let params = json!({
        "required_workflows": required_workflows,
        "required_triggers": required_triggers,
        "rules": rules,
    });
    let outcome = ci::run_for_check(root, root_display.into(), &params, |index| {
        if let Some(policy) = msrv {
            results.push(policy.check_workflows(index.scoped(required_workflows)));
        }
        if check_locked {
            results.push(locked_flag::run(
                index.scoped(required_workflows),
                config.require_locked_flag,
            ));
        }
    })
    .map_err(ci_unavailable)?;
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
    for &(id, prefix) in groups {
        let checks = report
            .checks
            .iter()
            .filter(|check| check.id.starts_with(prefix));
        if id == LITERAL_RULES {
            results.push(literal_rule_result(checks));
            continue;
        }
        let mut result = CheckResult::new(id);
        for check in checks {
            result.add_native_check(check);
        }
        let needs_workflows = id == REQUIRED_WORKFLOWS || !required_triggers.is_empty();
        if needs_workflows && workflow_count == 0 && result.passed {
            result.fail("No GitHub Actions workflows found under .github/workflows.");
        }
        results.push(result);
    }
    Ok(())
}

fn discover_workflows(root: &Path, fs: &ReadOnlyFs) -> Result<Vec<String>, CheckError> {
    match fs.ensure_directory(WORKFLOW_DIR) {
        Ok(()) => {}
        Err(ReadError::NotFound(_)) => return Ok(Vec::new()),
        Err(error) => return Err(ci_unavailable(error)),
    }
    let root = Utf8Dir::from_cap_std(
        Dir::open_ambient_dir(root, ambient_authority()).map_err(ci_unavailable)?,
    );
    let mut names = Vec::new();
    for entry in root.read_dir(WORKFLOW_DIR).map_err(ci_unavailable)? {
        let entry = entry.map_err(ci_unavailable)?;
        let name = entry.file_name().map_err(ci_unavailable)?;
        if !ci::has_workflow_extension(&name) {
            continue;
        }
        let file_type = entry.file_type().map_err(ci_unavailable)?;
        if file_type.is_symlink() {
            return Err(ci_unavailable(ReadError::UnsafePath(format!(
                "{WORKFLOW_DIR}/{name}"
            ))));
        }
        if file_type.is_file() {
            names.push((name.to_lowercase(), name));
        }
    }
    names.sort_unstable();
    Ok(names.into_iter().map(|(_, name)| name).collect())
}

fn ci_unavailable(error: impl fmt::Display) -> CheckError {
    CheckError::Unavailable("GitHub Actions", error.to_string())
}

fn default_triggers() -> Vec<String> {
    vec!["push".into(), "pull_request".into()]
}

fn literal_rule_result<'a>(checks: impl Iterator<Item = &'a NativeCheck>) -> CheckResult {
    let mut result = CheckResult::new(LITERAL_RULES);
    let mut passing = Vec::new();
    for check in checks {
        let file = check.evidence["file"].as_str().unwrap_or("<unknown file>");
        let id = &check.id;
        match check.status {
            NativeStatus::Pass => passing.push(format!("Literal CI {id} passed for {file}.")),
            NativeStatus::Fail => result.fail(format!(
                "Literal CI {id} failed for {file}. {} required or forbidden text assertion(s) failed.",
                check.diagnostics.len(),
            )),
        }
    }
    // The concise report shows the first diagnostic when a check fails.
    result.diagnostics.extend(passing);
    result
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
    #[serde(default)]
    evidence: Value,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn config_rejects_unknown_fields() {
        for input in [
            "unknown = true",
            "[license]\nunknown = true",
            "[cargo]\nunknown = true",
            "[ci]\nunknown = true",
            "[checks]\nunknown = true",
            "[[ci.rules]]\nid = 'rule'\nfile = 'ci.yml'\nunknown = true",
        ] {
            let error = toml::from_str::<CheckConfig>(input).unwrap_err();
            assert!(error.message().contains("unknown field"), "{error}");
        }
    }

    #[test]
    fn config_rejects_wrong_field_types() {
        for input in [
            "[cargo]\nmsrv_consistency = 'true'",
            "[ci]\nrequired_workflows = 'ci.yml'",
            "[ci]\nrequired_triggers = [1]",
            "[ci]\nrequire_locked_flag = 'true'",
            "[ci]\nrules = 'rule'",
            "[[ci.rules]]\nid = 'rule'\nfile = 'ci.yml'\ncontains = 'cargo test'",
            "[[ci.rules]]\nid = 'rule'\nfile = 'ci.yml'\nnot_contains = [true]",
        ] {
            let error = toml::from_str::<CheckConfig>(input).unwrap_err();
            assert!(error.message().contains("invalid type"), "{error}");
        }
    }

    #[test]
    fn config_validates_required_workflow_extensions() {
        let validate = |name: &str| {
            validate_config(&CheckConfig {
                ci: CiConfig {
                    required_workflows: Some(vec![name.into()]),
                    ..CiConfig::default()
                },
                ..CheckConfig::default()
            })
        };
        for name in ["build.YML", "build.Yaml", "build.yAmL", "build.yaml"] {
            validate(name).unwrap();
        }
        for name in [
            "",
            "build.yml.bak",
            "sub/build.YML",
            r"sub\build.Yaml",
            "C:build.YML",
            "build\t.YML",
        ] {
            assert!(
                matches!(validate(name), Err(CheckError::InvalidConfig(_))),
                "{name:?}"
            );
        }
    }

    #[test]
    fn config_round_trips_nested_ci_rules() {
        let config: CheckConfig = toml::from_str(
            r#"
preset = "ci"

[license]
spdx = "MIT"

[cargo]
require_lockfile = false

[ci]
required_workflows = ["ci.yml"]
required_triggers = ["push"]
require_locked_flag = false

[[ci.rules]]
id = "locked-tests"
file = ".github/workflows/ci.yml"
contains = ["cargo test --locked"]
not_contains = ["continue-on-error: true"]

[checks]
disable = ["git.clean_worktree"]
"#,
        )
        .unwrap();
        validate_config(&config).unwrap();
        assert!(!config.ci.require_locked_flag);
        assert_eq!(
            config.ci.rules,
            [CiRule {
                id: "locked-tests".into(),
                file: ".github/workflows/ci.yml".into(),
                contains: vec!["cargo test --locked".into()],
                not_contains: vec!["continue-on-error: true".into()],
            }]
        );
        let serialized = toml::to_string(&config).unwrap();
        assert_eq!(toml::from_str::<CheckConfig>(&serialized).unwrap(), config);
    }

    fn ci_rule(id: &str, file: &str) -> CiRule {
        CiRule {
            id: id.into(),
            file: file.into(),
            contains: vec!["cargo test".into()],
            not_contains: Vec::new(),
        }
    }

    fn validate_rule_config(rules: Vec<CiRule>) -> Result<(), CheckError> {
        validate_config(&CheckConfig {
            ci: CiConfig {
                rules,
                ..CiConfig::default()
            },
            ..CheckConfig::default()
        })
    }

    #[test]
    fn config_validates_ci_rule_ids() {
        for id in ["a", "Build_2-check.v1"] {
            validate_rule_config(vec![ci_rule(id, "ci.yml")]).unwrap();
        }
        for id in [
            "",
            "caf\u{e9}",
            "two words",
            "rule\t",
            "rule\u{7f}",
            "rule+1",
        ] {
            assert!(
                matches!(
                    validate_rule_config(vec![ci_rule(id, "ci.yml")]),
                    Err(CheckError::InvalidConfig(message)) if message.contains("ci.rules ID")
                ),
                "expected an invalid CI rule ID for {id:?}"
            );
        }
    }

    #[test]
    fn config_rejects_duplicate_ci_rule_ids() {
        validate_rule_config(vec![
            ci_rule("Test", "ci.yml"),
            ci_rule("test", "other.yml"),
        ])
        .unwrap();
        assert!(matches!(
            validate_rule_config(vec![ci_rule("test", "ci.yml"), ci_rule("test", "other.yml")]),
            Err(CheckError::InvalidConfig(message))
                if message.contains("duplicate ci.rules ID at index 1")
        ));
    }

    #[test]
    fn config_validates_ci_rule_paths() {
        for file in [
            "ci.yml",
            ".github/workflows/ci.yml",
            "tests/build..test.yml",
        ] {
            validate_rule_config(vec![ci_rule("test", file)]).unwrap();
        }
        for file in [
            "",
            "/ci.yml",
            "//server/share/ci.yml",
            "C:/ci.yml",
            "C:ci.yml",
            "ci.yml:stream",
            r"workflows\ci.yml",
            r"\ci.yml",
            "ci\0.yml",
            "ci\u{0085}.yml",
            ".",
            "..",
            "./ci.yml",
            "../ci.yml",
            "workflows/./ci.yml",
            "workflows/../ci.yml",
            "workflows//ci.yml",
            "workflows/ci.yml/",
        ] {
            assert!(
                matches!(
                    validate_rule_config(vec![ci_rule("test", file)]),
                    Err(CheckError::InvalidConfig(message))
                        if message.contains("noncanonical file path")
                ),
                "expected an invalid CI rule path for {file:?}"
            );
        }
    }

    #[test]
    fn config_validates_ci_rule_needles_without_exposing_them() {
        let cases: &[(&[&str], &[&str], Option<&str>)] = &[
            (&[" cargo test "], &[], None),
            (&[], &["continue-on-error: true"], None),
            (&["build"], &["skip"], None),
            (&[], &[], Some("at least one")),
            (&[""], &["skip"], Some("non-blank contains needles")),
            (&["   "], &[], Some("non-blank contains needles")),
            (
                &["private content\nmore"],
                &[],
                Some("non-blank contains needles"),
            ),
            (
                &["build"],
                &["\u{2003}"],
                Some("non-blank not_contains needles"),
            ),
            (
                &["build"],
                &["private content\0"],
                Some("non-blank not_contains needles"),
            ),
            (
                &["build"],
                &["skip", "private content\u{0085}more"],
                Some("non-blank not_contains needles"),
            ),
        ];
        for (index, &(contains, not_contains, expected_error)) in cases.iter().enumerate() {
            let rule = CiRule {
                contains: contains.iter().map(|&needle| needle.into()).collect(),
                not_contains: not_contains.iter().map(|&needle| needle.into()).collect(),
                ..ci_rule("test", "ci.yml")
            };
            match (validate_rule_config(vec![rule]), expected_error) {
                (Ok(()), None) => {}
                (Err(CheckError::InvalidConfig(message)), Some(expected)) => {
                    assert!(message.contains(expected), "case {index}: {message}");
                    assert!(message.contains("ci.rules[0]"), "case {index}: {message}");
                    assert!(!message.contains("\"test\""), "case {index}: {message}");
                    assert!(!message.contains("private content"), "case {index}");
                }
                (result, _) => panic!("case {index}: expected {expected_error:?}, got {result:?}"),
            }
        }
    }

    #[test]
    fn config_preserves_omitted_and_empty_ci_lists() {
        let omitted: CheckConfig = toml::from_str("[ci]").unwrap();
        assert_eq!(omitted.ci.required_workflows, None);
        assert_eq!(omitted.ci.required_triggers, None);
        assert!(omitted.ci.require_locked_flag);
        assert!(omitted.ci.rules.is_empty());
        let serialized = toml::to_string(&omitted).unwrap();
        assert!(!serialized.contains("required_workflows"));
        assert!(!serialized.contains("required_triggers"));

        let empty: CheckConfig =
            toml::from_str("[ci]\nrequired_workflows = []\nrequired_triggers = []").unwrap();
        assert_eq!(empty.ci.required_workflows, Some(Vec::new()));
        assert_eq!(empty.ci.required_triggers, Some(Vec::new()));
        let serialized = toml::to_string(&empty).unwrap();
        assert_eq!(toml::from_str::<CheckConfig>(&serialized).unwrap(), empty);
    }

    pub(super) fn write_fixture(root: &Path, path: &str, contents: impl AsRef<[u8]>) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn ci_report(root: &Path) -> CheckReport {
        check_workspace(root, Some(Preset::Ci), None).unwrap()
    }

    fn literal_report(root: &Path) -> CheckReport {
        let report = check_workspace(root, None, Some(&[LITERAL_RULES.into()])).unwrap();
        assert_eq!(report.checks_run, 1);
        assert_eq!(report.results[0].id, LITERAL_RULES);
        report
    }

    const TOML_RULES: &str = r#"
[ci]
required_workflows = []
required_triggers = []

[[ci.rules]]
id = "build_2.v1"
file = "script.txt"
contains = [" private required ", "another required literal"]

[[ci.rules]]
id = "no-skip"
file = "script.txt"
not_contains = ["private forbidden literal"]
"#;

    #[test]
    fn malformed_toml_rule_types_do_not_echo_needle_values() {
        let workspace = tempfile::tempdir().unwrap();
        for field in ["contains", "not_contains"] {
            write_fixture(
                workspace.path(),
                CONFIG_FILE,
                format!(
                    "[[ci.rules]]\nid = 'test'\nfile = 'script.txt'\n{field} = 'private needle'"
                ),
            );
            assert!(matches!(
                check_workspace(workspace.path(), Some(Preset::Ci), None),
                Err(CheckError::InvalidConfig(message))
                    if message.contains("invalid field type") && !message.contains("private needle")
            ));
        }
    }

    fn legacy_rules() -> Value {
        json!({
            "required_workflows": [],
            "required_triggers": [],
            "rules": [
                {"id": "build_2.v1", "file": "script.txt", "contains": [" private required ", "another required literal"]},
                {"id": "no-skip", "file": "script.txt", "not_contains": ["private forbidden literal"]},
            ],
        })
    }

    #[test]
    fn literal_only_runs_without_workflows_and_sanitizes_failures() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        assert!(literal_report(root).passed());
        write_fixture(
            root,
            CONFIG_FILE,
            TOML_RULES.replace("required_workflows = []\nrequired_triggers = []\n", ""),
        );
        write_fixture(
            root,
            "script.txt",
            " private required and another required literal",
        );
        let report = literal_report(root);
        assert!(report.passed());
        assert_eq!(
            report.results[0].diagnostics,
            [
                "Literal CI rule:build_2.v1 passed for script.txt.",
                "Literal CI rule:no-skip passed for script.txt.",
            ]
        );

        write_fixture(
            root,
            "script.txt",
            "private required\nprivate forbidden literal",
        );
        let report = literal_report(root);
        assert!(!report.passed());
        assert_eq!(
            report.results[0].diagnostics,
            [
                "Literal CI rule:build_2.v1 failed for script.txt. 2 required or forbidden text assertion(s) failed.",
                "Literal CI rule:no-skip failed for script.txt. 1 required or forbidden text assertion(s) failed.",
            ]
        );
        let json_report = serde_json::to_string(&report).unwrap();
        for needle in [
            " private required ",
            "another required literal",
            "private forbidden literal",
        ] {
            assert!(!json_report.contains(needle));
        }

        write_fixture(
            root,
            "script.txt",
            " private required and another required literal\nprivate forbidden literal",
        );
        let report = literal_report(root);
        assert!(report.text(false).contains("rule:no-skip failed"));
    }

    #[test]
    fn registry_selects_configured_literal_rules_in_presets_and_accepts_disable() {
        assert!(check_ids().any(|id| id == LITERAL_RULES));
        let mut config: CheckConfig = toml::from_str(TOML_RULES).unwrap();
        for preset in [Preset::Ci, Preset::RustPersonal, Preset::Release] {
            assert!(
                select_checks(&config, preset, None)
                    .unwrap()
                    .contains(LITERAL_RULES)
            );
        }
        config.checks.disable.push(LITERAL_RULES.into());
        validate_config(&config).unwrap();
        assert!(
            !select_checks(&config, Preset::Ci, None)
                .unwrap()
                .contains(LITERAL_RULES)
        );
        assert!(matches!(
            select_checks(&config, Preset::Ci, Some(&[LITERAL_RULES.into()])),
            Err(CheckError::InvalidSelection(message)) if message.contains("disabled")
        ));
    }

    #[test]
    fn workflow_and_trigger_groups_preserve_no_workflow_behavior() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        let report = ci_report(root);
        assert_eq!(report.checks_run, 3);
        assert_eq!(report.checks_passed, 1);

        write_fixture(
            root,
            CONFIG_FILE,
            "[ci]\nrequired_workflows = []\nrequired_triggers = []\nrules = []",
        );
        let report = ci_report(root);
        assert_eq!(report.checks_run, 3);
        assert_eq!(report.checks_passed, 2);
        assert_eq!(report.results[2].id, REQUIRED_WORKFLOWS);
        assert!(!report.results[2].passed);
        assert!(literal_report(root).passed());
    }

    #[test]
    fn toml_resolves_direct_workflows_and_distinguishes_omitted_from_empty() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        for file in ["Zoo.YML", "alpha.yAmL", "nested/ignore.yaml"] {
            write_fixture(
                root,
                &format!("{WORKFLOW_DIR}/{file}"),
                "on: [push]\njobs: {}\n",
            );
        }
        write_fixture(root, CONFIG_FILE, "[ci]");
        let gate = resolve_gate_ci(root, &GateCiOptions::default()).unwrap();
        assert_eq!(gate.required_workflows, ["alpha.yAmL", "Zoo.YML"]);
        assert_eq!(gate.required_triggers, ["push", "pull_request"]);
        assert_eq!(
            gate.config_source,
            Some(root.canonicalize().unwrap().join(CONFIG_FILE))
        );
        let report = ci_report(root);
        assert!(!report.results[1].passed);
        assert_eq!(report.results[1].diagnostics.len(), 2);
        assert!(report.results[2].passed);

        write_fixture(
            root,
            CONFIG_FILE,
            "[ci]\nrequired_workflows = ['zoo.YML']\nrequired_triggers = []",
        );
        let report = ci_report(root);
        assert!(report.results[1].passed);
        assert_eq!(
            report.results[2].diagnostics,
            ["Required workflow .github/workflows/zoo.YML is missing."]
        );

        write_fixture(
            root,
            CONFIG_FILE,
            "[ci]\nrequired_workflows = []\nrequired_triggers = []",
        );
        let gate = resolve_gate_ci(root, &GateCiOptions::default()).unwrap();
        assert!(gate.required_workflows.is_empty());
        assert!(gate.required_triggers.is_empty());
        assert!(ci_report(root).passed());
    }

    #[test]
    fn legacy_rules_have_toml_parity_and_preserve_array_presence() {
        let legacy = tempfile::tempdir().unwrap();
        let toml = tempfile::tempdir().unwrap();
        write_fixture(
            legacy.path(),
            LEGACY_CONFIG_FILE,
            legacy_rules().to_string(),
        );
        write_fixture(toml.path(), CONFIG_FILE, TOML_RULES);
        for root in [legacy.path(), toml.path()] {
            write_fixture(
                root,
                ".github/workflows/check.yml",
                "on: [schedule]\njobs: {}\n",
            );
            write_fixture(root, "script.txt", "private forbidden literal");
        }
        let legacy_report = ci_report(legacy.path());
        let toml_report = ci_report(toml.path());
        assert_eq!(legacy_report.migration_notice, Some(MIGRATION_NOTICE));
        assert_eq!(toml_report.migration_notice, None);
        assert_eq!(legacy_report.checks_run, 4);
        assert_eq!(legacy_report.checks_passed, 3);
        assert_eq!(json!(legacy_report.results), json!(toml_report.results));
        let (_, mut reader) = open_workspace(legacy.path()).unwrap();
        let config = load_workspace_config(&mut reader).unwrap().config;
        assert_eq!(config.ci.required_workflows, Some(Vec::new()));
        assert_eq!(config.ci.required_triggers, Some(Vec::new()));
        assert_eq!(
            config.ci,
            toml::from_str::<CheckConfig>(TOML_RULES).unwrap().ci
        );

        write_fixture(legacy.path(), LEGACY_CONFIG_FILE, "{}");
        let config = load_workspace_config(&mut reader).unwrap().config;
        assert_eq!(config, CheckConfig::default());
        assert!(!ci_report(legacy.path()).passed());
        let gate = resolve_gate_ci(legacy.path(), &GateCiOptions::default()).unwrap();
        assert!(gate.required_workflows.is_empty());
        assert!(gate.required_triggers.is_empty());
        assert!(gate.has_ci_intent);
        assert_eq!(
            gate.config_source,
            Some(
                legacy
                    .path()
                    .canonicalize()
                    .unwrap()
                    .join(LEGACY_CONFIG_FILE)
            )
        );
    }

    #[test]
    fn dual_config_requires_structural_equivalence() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        write_fixture(root, CONFIG_FILE, TOML_RULES);
        write_fixture(root, LEGACY_CONFIG_FILE, legacy_rules().to_string());
        write_fixture(
            root,
            "script.txt",
            " private required and another required literal",
        );
        let report = literal_report(root);
        assert!(report.passed());
        assert_eq!(report.migration_notice, Some(MIGRATION_NOTICE));
        let gate = resolve_gate_ci(root, &GateCiOptions::default()).unwrap();
        assert_eq!(
            gate.config_source,
            Some(root.canonicalize().unwrap().join(CONFIG_FILE))
        );

        let mut missing_workflows = legacy_rules();
        missing_workflows
            .as_object_mut()
            .unwrap()
            .remove("required_workflows");
        let mut missing_triggers = legacy_rules();
        missing_triggers
            .as_object_mut()
            .unwrap()
            .remove("required_triggers");
        let mut reordered = legacy_rules();
        reordered["rules"].as_array_mut().unwrap().reverse();
        let mut changed_needle = legacy_rules();
        changed_needle["rules"][1]["not_contains"][0] = json!("private different literal");
        for conflict in [
            missing_workflows,
            missing_triggers,
            reordered,
            changed_needle,
        ] {
            write_fixture(root, LEGACY_CONFIG_FILE, conflict.to_string());
            let error = check_workspace(root, Some(Preset::Ci), None).unwrap_err();
            assert!(matches!(error, CheckError::InvalidConfig(ref message)
                if message.contains("different CI settings") && message.contains(MIGRATION_NOTICE)));
            assert!(!error.to_string().contains("private different literal"));
            assert!(matches!(
                resolve_gate_ci(root, &GateCiOptions::default()),
                Err(CheckError::InvalidConfig(_))
            ));
        }
    }

    #[test]
    fn legacy_json_enforces_object_array_and_rule_schema() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        for invalid in [
            "{",
            "[]",
            "[[], [], []]",
            "null",
            r#"{"unexpected": true}"#,
            r#"{"require_locked_flag": false}"#,
            r#"{"gate_scope_required_workflows": true}"#,
            r#"{"required_workflows": "ci.yml"}"#,
            r#"{"required_triggers": [1]}"#,
            r#"{"required_triggers": null}"#,
            r#"{"required_workflows": [], "required_workflows": []}"#,
            r#"{"rules": {}}"#,
            r#"{"rules": [["a", "script.txt", ["required"], []]]}"#,
            r#"{"rules": [{"id": "a", "file": "script.txt", "contains": ["required"], "other": true}]}"#,
            r#"{"rules": [{"id": "a", "file": "script.txt", "contains": "private wrong type"}]}"#,
            r#"{"rules": [{"id": "a", "file": "script.txt", "not_contains": ["private invalid\nneedle"]}]}"#,
            r#"{"rules": [{"id": "a", "file": "../script.txt", "contains": ["required"]}]}"#,
        ] {
            write_fixture(root, LEGACY_CONFIG_FILE, invalid);
            let error = check_workspace(root, Some(Preset::Ci), None).unwrap_err();
            assert!(matches!(error, CheckError::InvalidConfig(_)), "{invalid}");
            assert!(!error.to_string().contains("private"));
        }

        let file = fs::File::create(root.join(LEGACY_CONFIG_FILE)).unwrap();
        file.set_len(4 * 1024 * 1024 + 1).unwrap();
        drop(file);
        assert!(matches!(check_workspace(root, Some(Preset::Ci), None),
            Err(CheckError::InvalidConfig(message)) if message.contains("read limit")));
    }

    #[test]
    fn gate_prioritizes_workspace_relative_params_and_appends_rules() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        write_fixture(root, CONFIG_FILE, "[ci]\nrequired_workflows = ['toml.yml']");
        write_fixture(root, LEGACY_CONFIG_FILE, "{}");
        write_fixture(root, "config/params.json", json!({
            "required_workflows": ["File.YML"],
            "required_triggers": ["schedule"],
            "rules": [{"id": "original.v1", "file": "script.txt", "contains": [" padded "], "not_contains": ["skip"]}],
        }).to_string());
        assert!(matches!(
            resolve_gate_ci(root, &GateCiOptions::default()),
            Err(CheckError::InvalidConfig(_))
        ));

        let mut options = GateCiOptions {
            params_file: Some("config/params.json".into()),
            ..GateCiOptions::default()
        };
        let gate = resolve_gate_ci(root, &options).unwrap();
        assert_eq!(
            gate.config_source,
            Some(root.canonicalize().unwrap().join("config/params.json"))
        );
        assert_eq!(gate.required_workflows, ["File.YML"]);
        assert_eq!(gate.required_triggers, ["schedule"]);
        assert!(gate.has_ci_intent);
        assert_eq!(
            gate.rules,
            [CiRule {
                id: "original.v1".into(),
                file: "script.txt".into(),
                contains: vec![" padded ".into()],
                not_contains: vec!["skip".into()],
            }]
        );

        options.ignore_config = true;
        options.workflows = Some(vec!["Override.YaML".into()]);
        options.no_default_triggers = true;
        options
            .additional_rules
            .push(ci_rule("appended", "script.txt"));
        let overridden = resolve_gate_ci(root, &options).unwrap();
        assert_eq!(overridden.config_source, gate.config_source);
        assert_eq!(overridden.required_workflows, ["Override.YaML"]);
        assert_eq!(overridden.required_triggers, ["schedule"]);
        assert_eq!(
            overridden.rules,
            [gate.rules[0].clone(), options.additional_rules[0].clone()]
        );

        options.workflows = None;
        options.triggers = Some(Vec::new());
        let overridden = resolve_gate_ci(root, &options).unwrap();
        assert_eq!(overridden.required_workflows, ["File.YML"]);
        assert!(overridden.required_triggers.is_empty());
        options.additional_rules[0].id = "original.v1".into();
        assert!(matches!(resolve_gate_ci(root, &options),
            Err(CheckError::InvalidConfig(message)) if message.contains("duplicate ci.rules ID")));

        options.additional_rules.clear();
        options.params_file = Some(root.join("config/params.json"));
        assert!(resolve_gate_ci(root, &options).is_ok());
        write_fixture(
            root,
            "config/params.json",
            r#"{"required_triggers": "schedule"}"#,
        );
        assert!(matches!(
            resolve_gate_ci(root, &options),
            Err(CheckError::InvalidConfig(_))
        ));
        options.params_file = Some("config/missing.json".into());
        assert!(matches!(
            resolve_gate_ci(root, &options),
            Err(CheckError::InvalidConfig(_))
        ));
    }

    #[test]
    fn gate_ignore_config_uses_legacy_discovery_and_trigger_defaults() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        write_fixture(root, CONFIG_FILE, "invalid TOML");
        write_fixture(root, LEGACY_CONFIG_FILE, "invalid JSON");
        let mut options = GateCiOptions {
            ignore_config: true,
            ..GateCiOptions::default()
        };
        let gate = resolve_gate_ci(root, &options).unwrap();
        assert_eq!(gate.config_source, None);
        assert!(!gate.has_ci_intent);
        assert!(gate.required_workflows.is_empty());
        assert!(gate.required_triggers.is_empty());
        options.triggers = Some(vec!["schedule".into()]);
        assert!(!resolve_gate_ci(root, &options).unwrap().has_ci_intent);
        options.triggers = None;

        write_fixture(root, ".github/workflows/nested/ignore.yaml", "");
        write_fixture(root, ".github/workflows/CI.YaMl", "");
        let gate = resolve_gate_ci(root, &options).unwrap();
        assert_eq!(gate.config_source, None);
        assert!(gate.has_ci_intent);
        assert_eq!(gate.required_workflows, ["CI.YaMl"]);
        assert_eq!(gate.required_triggers, ["push", "pull_request"]);

        options.no_default_triggers = true;
        assert!(
            resolve_gate_ci(root, &options)
                .unwrap()
                .required_triggers
                .is_empty()
        );
        options.triggers = Some(vec!["schedule".into()]);
        assert_eq!(
            resolve_gate_ci(root, &options).unwrap().required_triggers,
            ["schedule"]
        );

        options.no_default_triggers = false;
        options.triggers = None;
        write_fixture(root, ".github/workflows/build.yml", "");
        let gate = resolve_gate_ci(root, &options).unwrap();
        assert_eq!(gate.required_workflows, ["build.yml", "CI.YaMl"]);
        assert!(gate.required_triggers.is_empty());
        options.workflows = Some(vec!["other.yml".into()]);
        assert!(
            resolve_gate_ci(root, &options)
                .unwrap()
                .required_triggers
                .is_empty()
        );
        options.workflows = Some(vec!["Ci.YML".into()]);
        assert_eq!(
            resolve_gate_ci(root, &options).unwrap().required_triggers,
            ["push", "pull_request"]
        );
    }
}
