use semver::Version;

use super::{CheckError, CheckResult, WORKFLOW_DIR};
use crate::{cargo::WorkspaceIndex, ci::Workflow, reader::ReadOnlyFs};

pub(super) const ID: &str = "cargo.msrv_consistency";
const TOOLCHAIN_FILE: &str = "rust-toolchain.toml";

pub(super) struct Msrv {
    expected: Option<(Version, String)>,
    result: CheckResult,
}

impl Msrv {
    pub(super) fn from_packages(index: &WorkspaceIndex<'_>) -> Result<Self, CheckError> {
        let mut policy = Self {
            expected: None,
            result: CheckResult::new(ID),
        };
        let unavailable = |message| CheckError::Unavailable("Cargo workspace", message);
        let field = "rust-version";
        let workspace_version = index.workspace.package_string(field).map_err(unavailable)?;
        for member in index.members {
            let (value, inherited) = member
                .package_string(field, workspace_version)
                .map_err(unavailable)?;
            let declaration = if inherited {
                "package.rust-version inherited from Cargo.toml workspace.package.rust-version"
            } else {
                "package.rust-version"
            };
            policy.observe(format!("{}: {declaration}", member.manifest), value);
        }
        Ok(policy)
    }

    pub(super) fn check_toolchain_file(&mut self, fs: &mut ReadOnlyFs) -> Result<(), CheckError> {
        if fs.exists(TOOLCHAIN_FILE).map_err(read_error)? {
            let contents = fs.read_untracked(TOOLCHAIN_FILE).map_err(read_error)?;
            let invalid = || {
                CheckError::Unavailable(
                    ID,
                    format!(
                        "{TOOLCHAIN_FILE}: expected valid TOML with a string toolchain.channel."
                    ),
                )
            };
            let document: toml::Value = toml::from_str(&contents).map_err(|_| invalid())?;
            let channel = document
                .get("toolchain")
                .and_then(|table| table.get("channel"))
                .and_then(toml::Value::as_str)
                .ok_or_else(invalid)?;
            if exact_version(channel).is_none() {
                self.result.warn(format!(
                    "{TOOLCHAIN_FILE}: toolchain.channel uses {channel:?}; only the declared package rust-version and CI MSRV coverage are compared."
                ));
            }
        }
        Ok(())
    }

    pub(super) fn check_workflows<'a>(
        mut self,
        workflows: impl Iterator<Item = &'a Workflow>,
    ) -> CheckResult {
        let mut found = false;
        for workflow in workflows {
            for (job_index, job) in workflow.jobs.iter().enumerate() {
                for step in &job.steps {
                    let Some(setup) = &step.toolchain_setup else {
                        continue;
                    };
                    found = true;
                    let source = format!(
                        "{}: job {}, step {} toolchain",
                        workflow.path,
                        job_index + 1,
                        step.number
                    );
                    if let Some(value) = setup.version_input() {
                        self.observe(source, Some(value));
                    } else {
                        self.result.warn(format!(
                            "{source} uses a dynamic or unsupported toolchain input, so TraceJIT cannot confirm MSRV coverage."
                        ));
                    }
                }
            }
        }
        if !found {
            self.result.fail(format!(
                "{WORKFLOW_DIR}: no exact CI MSRV toolchain declaration in the selected workflows."
            ));
        }
        self.result
    }

    fn observe(&mut self, source: String, value: Option<&str>) -> bool {
        let Some(version) = value.and_then(exact_version) else {
            if value.is_none() {
                self.result.fail(format!("{source} is missing."));
            } else {
                self.result.warn(format!(
                    "{source} is not an exact numeric Rust version, so TraceJIT cannot confirm MSRV coverage."
                ));
            }
            return false;
        };
        if let Some((expected, declaration)) = &self.expected {
            if &version != expected {
                self.result.fail(format!(
                    "{source} ({version}) differs from {declaration} ({expected})."
                ));
            }
        } else {
            self.expected = Some((version, source));
        }
        true
    }
}

fn exact_version(value: &str) -> Option<Version> {
    let version = Version::parse(value)
        .or_else(|_| Version::parse(&format!("{value}.0")))
        .ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

fn read_error(error: crate::reader::ReadError) -> CheckError {
    CheckError::Unavailable(ID, error.to_string())
}
