use yaml_rust2::{Yaml, YamlLoader};

use super::WORKFLOW_PREFIX;
use crate::reader::{ReadError, ReadOnlyFs};

pub(crate) struct WorkflowIndex {
    pub(crate) workflows: Vec<Workflow>,
}

pub(crate) struct Workflow {
    pub(crate) path: String,
    pub(crate) filename: String,
    pub(crate) triggers: Vec<String>,
    pub(crate) jobs: Vec<Job>,
}

pub(crate) struct Job {
    pub(crate) id: String,
    pub(crate) steps: Vec<Step>,
}

pub(crate) struct Step {
    pub(crate) number: usize,
    pub(crate) run: Option<String>,
    pub(crate) toolchain_setup: Option<ToolchainSetup>,
}

pub(crate) struct ToolchainSetup {
    pub(crate) uses: String,
    pub(crate) toolchain: Option<Yaml>,
}

impl ToolchainSetup {
    /// An explicit input takes precedence over a toolchain encoded in the action ref.
    pub(crate) fn version_input(&self) -> Option<&str> {
        if let Some(input) = &self.toolchain {
            // An empty value also represents a present input of the wrong YAML type.
            return Some(match input {
                Yaml::String(value) | Yaml::Real(value) => value,
                _ => "",
            });
        }
        let (action, reference) = self.uses.split_once('@')?;
        // Named channels and commit refs can accompany a separate MSRV step.
        let version_ref = reference.split_once('.').is_some_and(|(major, _)| {
            !major.is_empty() && major.bytes().all(|byte| byte.is_ascii_digit())
        });
        (action.eq_ignore_ascii_case("dtolnay/rust-toolchain")
            && (version_ref || reference.contains("${{")))
        .then_some(reference)
    }
}

pub(super) enum LoadError {
    Read(ReadError),
    Invalid {
        diagnostic: String,
        remaining: &'static str,
    },
}

pub(crate) struct ParseError {
    problem: String,
    remaining: &'static str,
}

impl WorkflowIndex {
    pub(super) fn load(fs: &mut ReadOnlyFs) -> Result<Self, LoadError> {
        let candidates = fs
            .glob(&[
                format!("{WORKFLOW_PREFIX}*.[yY][mM][lL]"),
                format!("{WORKFLOW_PREFIX}*.[yY][aA][mM][lL]"),
            ])
            .map_err(LoadError::Read)?;
        // The shared glob walker can match across path separators.
        let mut filenames: Vec<_> = candidates
            .iter()
            .filter_map(|path| path.strip_prefix(WORKFLOW_PREFIX))
            .filter(|filename| !filename.contains('/'))
            .collect();
        sort_workflow_names(&mut filenames);
        let workflows = filenames
            .into_iter()
            .map(|filename| {
                let path = format!("{WORKFLOW_PREFIX}{filename}");
                let contents = fs.read(&path).map_err(LoadError::Read)?;
                let (triggers, jobs) =
                    parse_workflow(&contents).map_err(|error| LoadError::Invalid {
                        diagnostic: format!("{path} {}", error.problem),
                        remaining: error.remaining,
                    })?;
                Ok(Workflow {
                    path,
                    filename: filename.into(),
                    triggers,
                    jobs,
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { workflows })
    }

    pub(crate) fn scoped<'a>(
        &'a self,
        required: &'a [String],
    ) -> impl Iterator<Item = &'a Workflow> {
        self.workflows
            .iter()
            .filter(move |workflow| required.is_empty() || required.contains(&workflow.filename))
    }
}

pub(crate) fn parse_workflow(contents: &str) -> Result<(Vec<String>, Vec<Job>), ParseError> {
    let invalid = |problem: &str, remaining| ParseError {
        problem: problem.into(),
        remaining,
    };
    let documents = YamlLoader::load_from_str(contents).map_err(|error| {
        invalid(
            &format!("is not valid YAML: {error}"),
            "Diagnose the invalid workflow YAML with the host.",
        )
    })?;
    let [document] = documents.as_slice() else {
        return Err(invalid(
            "must contain exactly one YAML document.",
            "Inspect the workflow YAML structure with the host.",
        ));
    };
    let Yaml::Hash(mapping) = document else {
        return Err(invalid(
            "must have a YAML mapping at the document root.",
            "Inspect the workflow root mapping with the host.",
        ));
    };
    // YAML 1.1 readers may represent the unquoted `on` key as boolean true.
    let triggers = field(document, "on")
        .or_else(|| mapping.get(&Yaml::Boolean(true)))
        .and_then(trigger_names);
    let Some(triggers) = triggers else {
        return Err(invalid(
            "has no supported top-level 'on' trigger declaration.",
            "Inspect workflow trigger syntax with the host.",
        ));
    };
    let Some(Yaml::Hash(jobs)) = field(document, "jobs") else {
        return Err(invalid(
            "has no top-level jobs mapping.",
            "Inspect workflow job syntax with the host.",
        ));
    };
    let jobs = jobs
        .iter()
        .filter_map(|(id, job)| {
            Some(Job {
                id: string(id)?.into(),
                steps: job_steps(job),
            })
        })
        .collect();
    Ok((triggers, jobs))
}

fn job_steps(job: &Yaml) -> Vec<Step> {
    let Some(Yaml::Array(steps)) = field(job, "steps") else {
        return Vec::new();
    };
    steps
        .iter()
        .enumerate()
        .map(|(index, step)| Step {
            number: index + 1,
            run: field(step, "run").and_then(string).map(str::to_owned),
            toolchain_setup: toolchain_setup(step),
        })
        .collect()
}

fn toolchain_setup(step: &Yaml) -> Option<ToolchainSetup> {
    let uses = string(field(step, "uses")?)?;
    let (action, reference) = uses.split_once('@')?;
    if reference.is_empty()
        || ![
            "dtolnay/rust-toolchain",
            "actions-rust-lang/setup-rust-toolchain",
        ]
        .iter()
        .any(|name| action.eq_ignore_ascii_case(name))
    {
        return None;
    }
    Some(ToolchainSetup {
        uses: uses.into(),
        toolchain: match field(step, "with") {
            Some(with @ Yaml::Hash(_)) => field(with, "toolchain").cloned(),
            Some(_) => Some(Yaml::BadValue),
            None => None,
        },
    })
}

fn field<'a>(node: &'a Yaml, key: &str) -> Option<&'a Yaml> {
    let Yaml::Hash(mapping) = node else {
        return None;
    };
    mapping
        .iter()
        .find_map(|(name, value)| (string(name) == Some(key)).then_some(value))
}

fn string(node: &Yaml) -> Option<&str> {
    match node {
        Yaml::String(text) => Some(text),
        _ => None,
    }
}

pub(crate) fn has_workflow_extension(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        extension.eq_ignore_ascii_case("yml") || extension.eq_ignore_ascii_case("yaml")
    })
}

pub(super) fn sort_workflow_names(names: &mut [&str]) {
    names.sort_by_cached_key(|&name| (name.to_lowercase(), name));
}

fn trigger_names(value: &Yaml) -> Option<Vec<String>> {
    match value {
        Yaml::String(trigger) => Some(vec![trigger.clone()]),
        Yaml::Array(triggers) => triggers
            .iter()
            .map(|trigger| string(trigger).map(str::to_owned))
            .collect(),
        Yaml::Hash(triggers) => triggers
            .keys()
            .map(|trigger| string(trigger).map(str::to_owned))
            .collect(),
        _ => None,
    }
}
