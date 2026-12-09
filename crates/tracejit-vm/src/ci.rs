use std::path::Path;

use serde::Deserialize;
use serde_json::{Value, json};
use tracejit_core::{Checkpoint, CompletedStep, DeoptReason, GuardCategory};
use yaml_rust2::{Yaml, YamlLoader};

use crate::reader::ReadOnlyFs;

#[derive(Debug, Deserialize)]
struct Params {
    required_workflows: Vec<String>,
    required_triggers: Vec<String>,
    #[serde(default)]
    rules: Vec<Rule>,
}

#[derive(Debug, Deserialize)]
struct Rule {
    id: String,
    file: String,
    #[serde(default)]
    contains: Vec<String>,
    #[serde(default)]
    not_contains: Vec<String>,
}

#[derive(Debug)]
pub enum CiOutcome {
    Report {
        report: Value,
        checkpoint: Checkpoint,
    },
    Deopt {
        reason: DeoptReason,
        checkpoint: Checkpoint,
    },
}

pub fn run(root: &Path, root_display: String, params: &Value) -> Result<CiOutcome, String> {
    run_inner(root, root_display, params, false)
}

pub(crate) fn run_for_check(
    root: &Path,
    root_display: String,
    params: &Value,
) -> Result<CiOutcome, String> {
    run_inner(root, root_display, params, true)
}

fn run_inner(
    root: &Path,
    root_display: String,
    params: &Value,
    allow_no_workflows: bool,
) -> Result<CiOutcome, String> {
    let params: Params = serde_json::from_value(params.clone())
        .map_err(|error| format!("CI parameters do not match their schema: {error}"))?;
    if params
        .required_workflows
        .iter()
        .any(|name| name.is_empty() || !name.ends_with(".yml") && !name.ends_with(".yaml"))
    {
        return Err("Every required workflow must be a non-empty .yml or .yaml file name.".into());
    }
    let mut fs = ReadOnlyFs::open(root).map_err(|error| error.to_string())?;
    let paths = fs
        .glob(&[
            ".github/workflows/*.yml".into(),
            ".github/workflows/*.yaml".into(),
        ])
        .map_err(|error| error.to_string())?;
    if paths.is_empty() && !allow_no_workflows {
        return Ok(deopt(
            &fs,
            "No GitHub Actions workflow exists under .github/workflows; this skill cannot classify other CI systems.",
            "Discover and inspect the repository's CI system with the host.",
        ));
    }
    let mut workflows = Vec::new();
    for path in &paths {
        let contents = fs.read(path).map_err(|error| error.to_string())?;
        let documents = match YamlLoader::load_from_str(&contents) {
            Ok(documents) if documents.len() == 1 => documents,
            Ok(_) => {
                return Ok(deopt(
                    &fs,
                    &format!("{path} must contain exactly one YAML document."),
                    "Inspect the workflow YAML structure with the host.",
                ));
            }
            Err(error) => {
                return Ok(deopt(
                    &fs,
                    &format!("{path} is not valid YAML: {error}"),
                    "Diagnose the invalid workflow YAML with the host.",
                ));
            }
        };
        let Yaml::Hash(mapping) = &documents[0] else {
            return Ok(deopt(
                &fs,
                &format!("{path} must have a YAML mapping at the document root."),
                "Inspect the workflow root mapping with the host.",
            ));
        };
        let triggers = mapping.iter().find_map(|(key, value)| {
            let is_on = match key {
                Yaml::String(key) => key == "on",
                Yaml::Boolean(value) => *value,
                _ => false,
            };
            is_on.then(|| trigger_names(value))
        });
        let Some(triggers) = triggers else {
            return Ok(deopt(
                &fs,
                &format!("{path} has no supported top-level 'on' trigger declaration."),
                "Inspect workflow trigger syntax with the host.",
            ));
        };
        let jobs = mapping
            .iter()
            .find(|(key, _)| matches!(key, Yaml::String(key) if key == "jobs"))
            .map(|(_, value)| value);
        if !matches!(jobs, Some(Yaml::Hash(_))) {
            return Ok(deopt(
                &fs,
                &format!("{path} has no top-level jobs mapping."),
                "Inspect workflow job syntax with the host.",
            ));
        }
        workflows.push((path.clone(), contents, triggers));
    }
    let mut checks = Vec::new();
    for required in &params.required_workflows {
        let expected = format!(".github/workflows/{required}");
        let found = paths.contains(&expected);
        checks.push(check(
            &format!("workflow:{required}"),
            found,
            if found {
                vec![]
            } else {
                vec![format!("Required workflow {expected} is missing.")]
            },
            json!({"path": expected}),
        ));
    }
    for (path, _, triggers) in &workflows {
        for required in &params.required_triggers {
            let found = triggers.contains(required);
            checks.push(check(
                &format!("trigger:{path}:{required}"),
                found,
                if found {
                    vec![]
                } else {
                    vec![format!(
                        "{path} does not declare the required '{required}' trigger."
                    )]
                },
                json!({"workflow": path, "declared_triggers": triggers}),
            ));
        }
    }
    for rule in &params.rules {
        if rule.file.contains("..") || rule.file.starts_with(['/', '\\']) || rule.file.contains(':')
        {
            return Ok(deopt(
                &fs,
                &format!(
                    "Rule '{}' declares an unsafe path '{}'.",
                    rule.id, rule.file
                ),
                "Correct the declarative CI rule before retrying.",
            ));
        }
        let text = fs.read(&rule.file).map_err(|error| error.to_string())?;
        let diagnostics = rule
            .contains
            .iter()
            .filter(|needle| !text.contains(needle.as_str()))
            .map(|needle| {
                format!(
                    "{}: required text is absent: {}",
                    rule.file,
                    preview(needle)
                )
            })
            .chain(
                rule.not_contains
                    .iter()
                    .filter(|needle| text.contains(needle.as_str()))
                    .map(|needle| {
                        format!(
                            "{}: forbidden text is present: {}",
                            rule.file,
                            preview(needle)
                        )
                    }),
            )
            .collect::<Vec<_>>();
        checks.push(check(&format!("rule:{}", rule.id), diagnostics.is_empty(), diagnostics, json!({"file": rule.file, "contains": rule.contains.len(), "not_contains": rule.not_contains.len()})));
    }
    let compliant = checks.iter().all(|check| check["status"] == "pass");
    let report = json!({
        "schema_version": 1,
        "skill_id": tracejit_core::REPO_CI_COMPLIANCE,
        "workspace_root": root_display,
        "compliant": compliant,
        "workflow_count": workflows.len(),
        "workflows": workflows.iter().map(|(path, _, triggers)| json!({"path": path, "triggers": triggers})).collect::<Vec<_>>(),
        "checks": checks,
        "limitations": crate::ir::repo_ci_compliance().known_limitations,
    });
    let checkpoint = Checkpoint {
        skill_id: tracejit_core::REPO_CI_COMPLIANCE.into(),
        skill_version: 1,
        fingerprint: fs.fingerprint(None, None),
        completed_steps: vec![CompletedStep {
            id: "ci_workflows".into(),
            summary: json!({"workflow_count": workflows.len(), "workflows": workflows.iter().map(|(path, _, _)| path).collect::<Vec<_>>()}),
            reads: paths.into_iter().collect(),
        }],
        remaining_goals: vec![],
        read_bytes: fs.bytes_read(),
    };
    Ok(CiOutcome::Report { report, checkpoint })
}

fn trigger_names(value: &Yaml) -> Vec<String> {
    match value {
        Yaml::String(trigger) => vec![trigger.clone()],
        Yaml::Array(triggers) => triggers
            .iter()
            .filter_map(|trigger| match trigger {
                Yaml::String(trigger) => Some(trigger.clone()),
                _ => None,
            })
            .collect(),
        Yaml::Hash(triggers) => triggers
            .keys()
            .filter_map(|trigger| match trigger {
                Yaml::String(trigger) => Some(trigger.clone()),
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
}

fn check(id: &str, passed: bool, diagnostics: Vec<String>, evidence: Value) -> Value {
    json!({"id": id, "status": if passed { "pass" } else { "fail" }, "diagnostics": diagnostics, "evidence": evidence})
}

fn preview(text: &str) -> String {
    let redacted = regex::Regex::new("(?i)(token|password|secret|api[_-]?key)\\s*[:=]\\s*\\S+")
        .map(|regex| regex.replace_all(text, "$1=<redacted>").into_owned())
        .unwrap_or_else(|_| "<redacted>".into());
    redacted.chars().take(120).collect()
}

fn deopt(fs: &ReadOnlyFs, diagnostic: &str, remaining: &str) -> CiOutcome {
    CiOutcome::Deopt {
        reason: DeoptReason {
            category: GuardCategory::Applicability,
            guard_id: "ci.github_actions".into(),
            diagnostic: diagnostic.into(),
        },
        checkpoint: Checkpoint {
            skill_id: tracejit_core::REPO_CI_COMPLIANCE.into(),
            skill_version: 1,
            fingerprint: fs.fingerprint(None, None),
            completed_steps: vec![],
            remaining_goals: vec![remaining.into()],
            read_bytes: fs.bytes_read(),
        },
    }
}
