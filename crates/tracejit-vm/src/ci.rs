use std::path::Path;

use serde::Deserialize;
use serde_json::{Value, json};
use tracejit_core::{Checkpoint, CompletedStep, DeoptReason, GuardCategory};
use yaml_rust2::{Yaml, YamlLoader};

use crate::reader::ReadOnlyFs;

const WORKFLOW_PREFIX: &str = ".github/workflows/";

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
    run_inner(root, root_display, params, NoWorkflows::Deopt)
}

pub(crate) fn run_for_check(
    root: &Path,
    root_display: String,
    params: &Value,
) -> Result<CiOutcome, String> {
    run_inner(root, root_display, params, NoWorkflows::CheckRules)
}

/// Run CI for Gate, reporting workflow absence without evaluating literal rules.
pub fn run_for_gate(
    root: &Path,
    root_display: String,
    params: &Value,
) -> Result<CiOutcome, String> {
    run_inner(root, root_display, params, NoWorkflows::Report)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NoWorkflows {
    Deopt,
    CheckRules,
    Report,
}

fn run_inner(
    root: &Path,
    root_display: String,
    params: &Value,
    no_workflows: NoWorkflows,
) -> Result<CiOutcome, String> {
    let params: Params = serde_json::from_value(params.clone())
        .map_err(|error| format!("CI parameters do not match their schema: {error}"))?;
    if params
        .required_workflows
        .iter()
        .any(|name| !has_workflow_extension(name))
    {
        return Err("Every required workflow must be a non-empty .yml or .yaml file name.".into());
    }
    let mut fs = ReadOnlyFs::open(root).map_err(|error| error.to_string())?;
    let candidates = fs
        .glob(&[
            format!("{WORKFLOW_PREFIX}*.[yY][mM][lL]"),
            format!("{WORKFLOW_PREFIX}*.[yY][aA][mM][lL]"),
        ])
        .map_err(|error| error.to_string())?;
    // The shared glob walker can match across path separators.
    let mut filenames: Vec<_> = candidates
        .iter()
        .filter_map(|path| path.strip_prefix(WORKFLOW_PREFIX))
        .filter(|filename| !filename.contains('/'))
        .collect();
    sort_workflow_names(&mut filenames);
    if filenames.is_empty() && no_workflows == NoWorkflows::Deopt {
        return Ok(deopt(
            &fs,
            "No GitHub Actions workflow exists under .github/workflows; this skill cannot classify other CI systems.",
            "Discover and inspect the repository's CI system with the host.",
        ));
    }
    let mut workflows = Vec::new();
    for filename in &filenames {
        let path = format!("{WORKFLOW_PREFIX}{filename}");
        let contents = fs.read(&path).map_err(|error| error.to_string())?;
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
        workflows.push((path, triggers));
    }
    let mut checks = Vec::new();
    let mut required_workflows: Vec<_> = params
        .required_workflows
        .iter()
        .map(String::as_str)
        .collect();
    sort_workflow_names(&mut required_workflows);
    for required in required_workflows {
        let expected = format!("{WORKFLOW_PREFIX}{required}");
        let found = filenames.contains(&required);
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
    for (path, triggers) in &workflows {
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
    let rules = if filenames.is_empty() && no_workflows == NoWorkflows::Report {
        &[]
    } else {
        params.rules.as_slice()
    };
    for rule in rules {
        if rule.file.contains(['\\', ':'])
            || rule.file.contains(char::is_control)
            || rule
                .file
                .split('/')
                .any(|component| matches!(component, "" | "." | ".."))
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
        "workflows": workflows.iter().map(|(path, triggers)| json!({"path": path, "triggers": triggers})).collect::<Vec<_>>(),
        "checks": checks,
        "limitations": crate::ir::repo_ci_compliance().known_limitations,
    });
    let checkpoint = Checkpoint {
        skill_id: tracejit_core::REPO_CI_COMPLIANCE.into(),
        skill_version: 1,
        fingerprint: fs.fingerprint(None, None),
        completed_steps: vec![CompletedStep {
            id: "ci_workflows".into(),
            summary: json!({"workflow_count": workflows.len(), "workflows": workflows.iter().map(|(path, _)| path).collect::<Vec<_>>()}),
            reads: workflows.into_iter().map(|(path, _)| path).collect(),
        }],
        remaining_goals: vec![],
        read_bytes: fs.bytes_read(),
    };
    Ok(CiOutcome::Report { report, checkpoint })
}

pub(crate) fn has_workflow_extension(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        extension.eq_ignore_ascii_case("yml") || extension.eq_ignore_ascii_case("yaml")
    })
}

fn sort_workflow_names(names: &mut [&str]) {
    names.sort_by_cached_key(|&name| (name.to_lowercase(), name));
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    const WORKFLOW: &str = "on: [push]\njobs: {}\n";

    fn workspace() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join(WORKFLOW_PREFIX);
        fs::create_dir_all(&directory).unwrap();
        (root, directory)
    }

    fn params(required_workflows: &[&str], required_triggers: &[&str]) -> Value {
        json!({"required_workflows": required_workflows, "required_triggers": required_triggers})
    }

    fn report(outcome: CiOutcome) -> Value {
        let CiOutcome::Report { report, .. } = outcome else {
            panic!("expected CI report, got {outcome:?}");
        };
        report
    }

    #[test]
    fn discovers_and_orders_only_direct_workflow_files() {
        let (root, directory) = workspace();
        let names = ["alpha.yaml", "bravo.yAmL", "Echo.Yaml", "Zulu.YML"];
        for name in names.into_iter().rev() {
            fs::write(directory.join(name), WORKFLOW).unwrap();
        }
        fs::create_dir(directory.join("nested")).unwrap();
        fs::write(directory.join("nested/workflow.yaml"), WORKFLOW).unwrap();
        for path in ["nested/invalid.YML", "archive.yml.bak"] {
            fs::write(directory.join(path), "on: [").unwrap();
        }

        let params = params(&["Zulu.YML", "alpha.yaml"], &["push"]);
        let outcome = run(root.path(), "root".into(), &params).unwrap();
        let CiOutcome::Report { report, checkpoint } = outcome else {
            panic!("expected CI report, got {outcome:?}");
        };
        let paths = names.map(|name| format!("{WORKFLOW_PREFIX}{name}"));
        assert_eq!(checkpoint.completed_steps[0].reads, paths);
        assert_eq!(checkpoint.read_bytes, (names.len() * WORKFLOW.len()) as u64);
        assert_eq!(report["workflow_count"], 4);
        assert_eq!(report["compliant"], true);
        assert_eq!(
            report["workflows"],
            json!(paths.map(|path| json!({"path": path, "triggers": ["push"]})))
        );
        let check_ids: Vec<_> = report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|check| check["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            check_ids,
            [
                "workflow:alpha.yaml",
                "workflow:Zulu.YML",
                "trigger:.github/workflows/alpha.yaml:push",
                "trigger:.github/workflows/bravo.yAmL:push",
                "trigger:.github/workflows/Echo.Yaml:push",
                "trigger:.github/workflows/Zulu.YML:push",
            ]
        );
    }

    #[test]
    fn sort_uses_original_filename_for_case_collisions() {
        let mut names = ["Zulu.YML", "build.YML", "Build.yml", "alpha.yaml"];
        sort_workflow_names(&mut names);
        assert_eq!(names, ["alpha.yaml", "Build.yml", "build.YML", "Zulu.YML"]);
    }

    #[test]
    fn required_workflow_names_preserve_case() {
        let (root, directory) = workspace();
        fs::write(directory.join("Build.YML"), WORKFLOW).unwrap();
        let params = params(&["build.yml", "Build.YML"], &[]);
        let report = report(run_for_check(root.path(), "root".into(), &params).unwrap());
        assert_eq!(report["checks"][0]["id"], "workflow:Build.YML");
        assert_eq!(report["checks"][0]["status"], "pass");
        assert_eq!(report["checks"][1]["id"], "workflow:build.yml");
        assert_eq!(report["checks"][1]["status"], "fail");
    }

    #[test]
    fn rejects_required_workflows_with_invalid_suffixes() {
        let root = tempfile::tempdir().unwrap();
        for name in ["", "build.yml.bak", "build.yaml/"] {
            let error = run(root.path(), "root".into(), &params(&[name], &[])).unwrap_err();
            assert!(error.starts_with("Every required workflow"), "{error}");
        }
    }

    #[test]
    fn no_workflows_deopts_only_outside_check() {
        let root = tempfile::tempdir().unwrap();
        let params = params(&[], &[]);
        assert!(matches!(
            run(root.path(), "root".into(), &params).unwrap(),
            CiOutcome::Deopt { reason, .. } if reason.diagnostic.starts_with("No GitHub Actions workflow")
        ));
        let report = report(run_for_check(root.path(), "root".into(), &params).unwrap());
        assert_eq!(report["workflow_count"], 0);
    }

    #[test]
    fn reads_rule_paths_with_double_dots_in_names() {
        let root = tempfile::tempdir().unwrap();
        let contents = "cargo test --locked\n";
        for file in ["tests/build..test.yml", "tests..fixtures/build.yml"] {
            let path = root.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();

            let mut params = params(&[], &[]);
            params["rules"] = json!([{
                "id": "build",
                "file": file,
                "contains": ["cargo test --locked"],
                "not_contains": ["--offline"],
            }]);
            let outcome = run_for_check(root.path(), "root".into(), &params).unwrap();
            let CiOutcome::Report { report, checkpoint } = outcome else {
                panic!("expected CI report for {file:?}, got {outcome:?}");
            };
            assert_eq!(report["checks"][0]["status"], "pass", "{file:?}");
            assert_eq!(checkpoint.read_bytes, contents.len() as u64, "{file:?}");
        }
    }

    #[test]
    fn unsafe_rule_paths_deopt_before_read() {
        let root = tempfile::tempdir().unwrap();
        for file in [
            "../escape.yml",
            "nested/../escape.yml",
            "",
            "/escape.yml",
            "//server/share/escape.yml",
            r"nested\escape.yml",
            "C:/escape.yml",
            "C:escape.yml",
            "escape.yml:stream",
            "escape\0.yml",
            "escape\u{85}.yml",
            ".",
            "..",
            "nested/./escape.yml",
            "nested//escape.yml",
            "nested/escape.yml/",
        ] {
            let mut params = params(&[], &[]);
            params["rules"] = json!([{"id": "build", "file": file, "contains": ["--locked"]}]);
            let outcome = run_for_check(root.path(), "root".into(), &params);
            let Ok(CiOutcome::Deopt { reason, checkpoint }) = outcome else {
                panic!("expected deopt for {file:?}, got {outcome:?}");
            };
            assert_eq!(
                reason.diagnostic,
                format!("Rule 'build' declares an unsafe path '{file}'."),
            );
            assert_eq!(checkpoint.read_bytes, 0, "{file:?}");
        }
    }

    #[test]
    fn malformed_direct_workflow_deopts() {
        let (root, directory) = workspace();
        fs::write(directory.join("bad.YML"), "on: [").unwrap();
        assert!(matches!(
            run_for_check(root.path(), "root".into(), &params(&[], &[])).unwrap(),
            CiOutcome::Deopt { reason, .. } if reason.diagnostic.contains("bad.YML is not valid YAML")
        ));
    }

    #[test]
    fn rejects_invalid_utf8_and_oversized_direct_workflows() {
        let (root, directory) = workspace();
        let path = directory.join("bad.Yaml");
        let params = params(&[], &[]);
        fs::write(&path, b"\xff").unwrap();
        let error = run_for_check(root.path(), "root".into(), &params).unwrap_err();
        assert!(error.contains("valid UTF-8"), "{error}");

        fs::File::create(path)
            .unwrap()
            .set_len(4 * 1024 * 1024 + 1)
            .unwrap();
        let error = run_for_check(root.path(), "root".into(), &params).unwrap_err();
        assert!(error.contains("4194304-byte read limit"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_direct_workflow() {
        let (root, directory) = workspace();
        let target = root.path().join("target.txt");
        fs::write(&target, WORKFLOW).unwrap();
        std::os::unix::fs::symlink(target, directory.join("link.YML")).unwrap();
        let error = run_for_check(root.path(), "root".into(), &params(&[], &[])).unwrap_err();
        assert!(
            error.contains("symbolic link: .github/workflows/link.YML"),
            "{error}"
        );
    }
}
