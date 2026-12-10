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
}

impl Default for CargoConfig {
    fn default() -> Self {
        Self {
            require_lockfile: true,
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
    pub require_locked_flag: bool,
    pub rules: Vec<CiRule>,
}

impl Default for CiConfig {
    fn default() -> Self {
        Self {
            required_workflows: None,
            required_triggers: None,
            require_locked_flag: true,
            rules: Vec::new(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CiRule {
    pub id: String,
    pub file: String,
    #[serde(default)]
    pub contains: Vec<String>,
    #[serde(default)]
    pub not_contains: Vec<String>,
}

#[derive(Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ChecksConfig {
    pub disable: Vec<String>,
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
    for name in config.ci.required_workflows.as_deref().unwrap_or_default() {
        if name.contains(['/', '\\', ':'])
            || name.contains(char::is_control)
            || !ci::has_workflow_extension(name)
        {
            return Err(CheckError::InvalidConfig(format!(
                "expected a .yml or .yaml workflow filename, got {name:?}"
            )));
        }
    }
    for trigger in config.ci.required_triggers.as_deref().unwrap_or_default() {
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
    validate_ci_rules(&config.ci.rules)
}

fn validate_ci_rules(rules: &[CiRule]) -> Result<(), CheckError> {
    let mut ids = BTreeSet::new();
    for rule in rules {
        if rule.id.is_empty()
            || !rule
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        {
            return Err(CheckError::InvalidConfig(format!(
                "ci.rules ID {:?} must be non-empty and use only ASCII letters, digits, '_', '-', or '.'",
                rule.id
            )));
        }
        if !ids.insert(rule.id.as_str()) {
            return Err(CheckError::InvalidConfig(format!(
                "duplicate ci.rules ID {:?}",
                rule.id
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
                "ci.rules entry {:?} has a noncanonical file path {:?}",
                rule.id, rule.file
            )));
        }
        if rule.contains.is_empty() && rule.not_contains.is_empty() {
            return Err(CheckError::InvalidConfig(format!(
                "ci.rules entry {:?} requires at least one contains or not_contains needle",
                rule.id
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
                    "ci.rules entry {:?} requires non-blank {field} needles without control characters",
                    rule.id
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
    let default_triggers = ["push".to_owned(), "pull_request".to_owned()];
    let required_triggers = config
        .ci
        .required_triggers
        .as_deref()
        .unwrap_or(&default_triggers);
    let params = json!({
        "required_workflows": config.ci.required_workflows.as_deref().unwrap_or_default(),
        "required_triggers": required_triggers,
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
        let needs_workflows = prefix == "workflow:" || !required_triggers.is_empty();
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

#[cfg(test)]
mod tests {
    use super::*;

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
                if message.contains("duplicate ci.rules ID \"test\"")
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
                    assert!(message.contains("\"test\""), "case {index}: {message}");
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
}
