use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use globset::{Glob, GlobSetBuilder};
use semver::VersionReq;
use serde::Deserialize;
use serde_json::{Value, json};
use tracejit_core::{Checkpoint, CompletedStep, DeoptReason, GuardCategory};

use crate::git::{self, GitState};
use crate::reader::{ReadError, ReadOnlyFs};

#[derive(Debug, Deserialize)]
struct Manifest {
    workspace: Option<Workspace>,
    package: Option<Package>,
    #[serde(flatten)]
    tables: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Deserialize)]
struct Workspace {
    #[serde(default)]
    members: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    package: Option<WorkspacePackage>,
    #[serde(default)]
    dependencies: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Deserialize)]
struct WorkspacePackage {
    version: Option<String>,
    license: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Package {
    name: Option<String>,
    version: Option<toml::Value>,
    license: Option<toml::Value>,
}

#[derive(Debug, Deserialize)]
struct Lockfile {
    #[serde(default)]
    package: Vec<LockPackage>,
}

#[derive(Debug, Deserialize)]
struct LockPackage {
    name: String,
    version: String,
    source: Option<String>,
}

#[derive(Debug, Clone)]
struct Member {
    name: String,
    path: String,
    manifest: String,
    version: String,
    license: String,
    workspace_inherited_version: bool,
    workspace_inherited_license: bool,
    declared_deps: Vec<Dependency>,
}

#[derive(Debug, Clone)]
struct Dependency {
    name: String,
    package: String,
    source: DependencySource,
    declaration: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DependencySource {
    Registry {
        version: Option<String>,
        source: Option<String>,
    },
    Git {
        url: String,
    },
    Path {
        path: String,
    },
    Workspace,
}

#[derive(Debug)]
pub enum PreflightOutcome {
    Report {
        report: Value,
        checkpoint: Checkpoint,
        completed_steps: Vec<String>,
    },
    Deopt {
        reason: DeoptReason,
        checkpoint: Checkpoint,
        completed_steps: Vec<String>,
    },
}

pub fn run(root: &Path, root_display: String, params: &Value) -> Result<PreflightOutcome, String> {
    let require_lockfile = params
        .get("require_lockfile")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let expected_version = params.get("expected_version").and_then(Value::as_str);
    let expected_license = params.get("expected_license").and_then(Value::as_str);
    let mut fs = ReadOnlyFs::open(root).map_err(|error| error.to_string())?;
    let mut completed = Vec::new();
    let mut checkpoints = Vec::new();
    let git = git::inspect(root).map_err(|diagnostic| internal_error(diagnostic, "git_state"))?;
    completed.push("git_state".to_string());
    checkpoints.push(CompletedStep {
        id: "git_state".into(),
        summary: git::summary(&git),
        reads: vec![],
    });

    let root_manifest = match fs.read("Cargo.toml") {
        Ok(manifest) => manifest,
        Err(ReadError::NotFound(_)) => {
            return Ok(deopt(
                "cargo.workspace",
                "Cargo.toml is missing; this is not a supported Cargo workspace.",
                (root, &fs, &git, completed, checkpoints),
                "Read and classify the repository without tracejit.",
            ));
        }
        Err(error) => return Err(error.to_string()),
    };
    let manifest: Manifest = match toml::from_str(&root_manifest) {
        Ok(manifest) => manifest,
        Err(error) => {
            return Ok(deopt(
                "cargo.workspace",
                &format!("Root Cargo.toml cannot be parsed: {error}"),
                (root, &fs, &git, completed, checkpoints),
                "Diagnose the malformed root manifest with the host.",
            ));
        }
    };
    let Some(workspace) = &manifest.workspace else {
        return Ok(deopt(
            "cargo.workspace",
            "The root Cargo.toml has no [workspace] table.",
            (root, &fs, &git, completed, checkpoints),
            "Inspect the package or unsupported repository with the host.",
        ));
    };
    if let Err(diagnostic) = validate_supported_tables(&manifest, true) {
        return Ok(deopt(
            "cargo.semantics",
            &diagnostic,
            (root, &fs, &git, completed, checkpoints),
            "Inspect unsupported root Cargo manifest semantics.",
        ));
    }
    completed.push("root_manifest".into());
    checkpoints.push(CompletedStep {
        id: "root_manifest".into(),
        summary: json!({ "members": workspace.members, "exclude": workspace.exclude, "has_workspace_package": workspace.package.is_some() }),
        reads: vec!["Cargo.toml".into()],
    });

    let member_paths = match expand_members(workspace, &mut fs) {
        Ok(paths) => paths,
        Err(error) => {
            return Ok(deopt(
                "cargo.workspace",
                &error.to_string(),
                (root, &fs, &git, completed, checkpoints),
                "Inspect workspace membership and manifest syntax with the host.",
            ));
        }
    };
    if member_paths.is_empty() && manifest.package.is_none() {
        return Ok(deopt(
            "cargo.workspace",
            "Workspace membership expands to no packages; virtual manifest-only preflight is not supported in v0.1.",
            (root, &fs, &git, completed, checkpoints),
            "Inspect the empty or virtual workspace with the host.",
        ));
    }
    let mut members = Vec::new();
    for path in &member_paths {
        let manifest_path = if path == "." {
            "Cargo.toml".to_string()
        } else {
            format!("{path}/Cargo.toml")
        };
        let text = match fs.read(&manifest_path) {
            Ok(text) => text,
            Err(error) => {
                return Ok(deopt(
                    "cargo.workspace",
                    &format!("Cannot read workspace member {manifest_path}: {error}"),
                    (root, &fs, &git, completed, checkpoints),
                    "Inspect missing or inaccessible member manifests.",
                ));
            }
        };
        let member_manifest: Manifest = match toml::from_str(&text) {
            Ok(manifest) => manifest,
            Err(error) => {
                return Ok(deopt(
                    "cargo.workspace",
                    &format!("Cannot parse {manifest_path}: {error}"),
                    (root, &fs, &git, completed, checkpoints),
                    "Diagnose the malformed member manifest with the host.",
                ));
            }
        };
        if let Err(diagnostic) = validate_supported_tables(&member_manifest, false) {
            return Ok(deopt(
                "cargo.semantics",
                &format!("{manifest_path}: {diagnostic}"),
                (root, &fs, &git, completed, checkpoints),
                "Inspect the unsupported member dependency declaration.",
            ));
        }
        let Some(package) = &member_manifest.package else {
            return Ok(deopt(
                "cargo.workspace",
                &format!("{manifest_path} has no [package] table."),
                (root, &fs, &git, completed, checkpoints),
                "Inspect workspace membership with the host.",
            ));
        };
        let Some(name) = package.name.clone() else {
            return Ok(deopt(
                "cargo.semantics",
                &format!("{manifest_path} has no package.name."),
                (root, &fs, &git, completed, checkpoints),
                "Inspect member metadata with the host.",
            ));
        };
        let (version, version_inherited) = match inherited_string(
            package.version.as_ref(),
            workspace
                .package
                .as_ref()
                .and_then(|package| package.version.as_ref()),
            "version",
            &manifest_path,
        ) {
            Ok(value) => value,
            Err(diagnostic) => {
                return Ok(deopt(
                    "cargo.semantics",
                    &diagnostic,
                    (root, &fs, &git, completed, checkpoints),
                    "Inspect Cargo package version inheritance.",
                ));
            }
        };
        let (license, license_inherited) = match inherited_string(
            package.license.as_ref(),
            workspace
                .package
                .as_ref()
                .and_then(|package| package.license.as_ref()),
            "license",
            &manifest_path,
        ) {
            Ok(value) => value,
            Err(diagnostic) => {
                return Ok(deopt(
                    "cargo.semantics",
                    &diagnostic,
                    (root, &fs, &git, completed, checkpoints),
                    "Inspect Cargo package license inheritance.",
                ));
            }
        };
        let declared_deps = match collect_dependencies(&member_manifest, &workspace.dependencies) {
            Ok(dependencies) => dependencies,
            Err(diagnostic) => {
                return Ok(deopt(
                    "cargo.semantics",
                    &format!("{manifest_path}: {diagnostic}"),
                    (root, &fs, &git, completed, checkpoints),
                    "Inspect the unsupported dependency declaration.",
                ));
            }
        };
        members.push(Member {
            name,
            path: path.clone(),
            manifest: manifest_path,
            version: version.unwrap_or_default(),
            license: license.unwrap_or_default(),
            workspace_inherited_version: version_inherited,
            workspace_inherited_license: license_inherited,
            declared_deps,
        });
    }
    checkpoints.push(CompletedStep {
        id: "member_manifests".into(),
        summary: json!({ "members": members.iter().map(|member| json!({"name": member.name, "path": member.path, "manifest": member.manifest})).collect::<Vec<_>>() }),
        reads: members.iter().map(|member| member.manifest.clone()).collect(),
    });
    let mut declared_external = Vec::new();
    let member_names = members
        .iter()
        .map(|member| member.name.clone())
        .collect::<BTreeSet<_>>();
    for member in &members {
        for dependency in &member.declared_deps {
            match &dependency.source {
                DependencySource::Path { path } if !member_names.contains(&dependency.package) => {
                    let joined = normalize_relative(&member.path, path);
                    let manifest_path = format!("{joined}/Cargo.toml");
                    if !joined.starts_with("..") {
                        match fs.read(&manifest_path) {
                            Ok(text) => match toml::from_str::<Manifest>(&text) {
                                Ok(external_manifest) => {
                                    let external_name = external_manifest
                                        .package
                                        .as_ref()
                                        .and_then(|package| package.name.as_deref());
                                    if external_name != Some(dependency.package.as_str()) {
                                        return Ok(deopt(
                                            "cargo.semantics",
                                            &format!(
                                                "Path dependency {} resolves to a different package at {manifest_path}.",
                                                dependency.name
                                            ),
                                            (root, &fs, &git, completed, checkpoints),
                                            "Review the path dependency package identity.",
                                        ));
                                    }
                                }
                                Err(error) => {
                                    return Ok(deopt(
                                        "cargo.semantics",
                                        &format!(
                                            "Cannot parse path dependency manifest {manifest_path}: {error}"
                                        ),
                                        (root, &fs, &git, completed, checkpoints),
                                        "Inspect the external path dependency manifest.",
                                    ));
                                }
                            },
                            Err(ReadError::NotFound(_)) => {
                                declared_external.push((
                                    member,
                                    dependency,
                                    json!({"status": "missing", "manifest": manifest_path}),
                                ));
                                continue;
                            }
                            Err(error) => {
                                return Ok(deopt(
                                    "cargo.semantics",
                                    &error.to_string(),
                                    (root, &fs, &git, completed, checkpoints),
                                    "Review the path dependency outside the readable capability boundary.",
                                ));
                            }
                        }
                    } else {
                        declared_external.push((
                            member,
                            dependency,
                            json!({"status": "outside_workspace", "path": path}),
                        ));
                        continue;
                    }
                    declared_external.push((
                        member,
                        dependency,
                        json!({"status": "present", "manifest": manifest_path}),
                    ));
                }
                DependencySource::Git { url } => declared_external.push((
                    member,
                    dependency,
                    json!({"status": "git_requires_review", "url": url}),
                )),
                _ => {}
            }
        }
    }

    let lock_text = match fs.read("Cargo.lock") {
        Ok(lock) => Some(lock),
        Err(ReadError::NotFound(_)) => None,
        Err(error) => return Err(error.to_string()),
    };
    let lock = match lock_text
        .as_deref()
        .map(toml::from_str::<Lockfile>)
        .transpose()
    {
        Ok(lock) => lock,
        Err(error) => {
            return Ok(deopt(
                "cargo.semantics",
                &format!("Cargo.lock cannot be parsed: {error}"),
                (root, &fs, &git, completed, checkpoints),
                "Diagnose Cargo.lock with the host.",
            ));
        }
    };
    let expected_lock = |name: &str, version: &str, dependency: &Dependency| {
        lock.as_ref().is_none_or(|lock| {
            lock.package.iter().any(|package| {
                package.name == name
                    && match &dependency.source {
                        DependencySource::Registry {
                            source: Some(source),
                            ..
                        } => {
                            package.source.as_deref() == Some(source) && package.version == version
                        }
                        DependencySource::Registry { source: None, .. } => {
                            package
                                .source
                                .as_deref()
                                .is_some_and(|source| source.starts_with("registry+"))
                                && (version.is_empty() || package.version == version)
                        }
                        DependencySource::Git { url } => {
                            package.source.as_deref().is_some_and(|source| {
                                source.starts_with("git+")
                                    && source[4..].split('#').next().is_some_and(|locked_url| {
                                        locked_url == url
                                            || locked_url == url.trim_end_matches(".git")
                                    })
                            })
                        }
                        DependencySource::Path { .. } | DependencySource::Workspace => {
                            package.source.is_none()
                        }
                    }
            })
        })
    };
    let mut lock_diagnostics = Vec::new();
    if lock.is_some() {
        for member in &members {
            if !expected_lock(
                &member.name,
                &member.version,
                &Dependency {
                    name: member.name.clone(),
                    package: member.name.clone(),
                    source: DependencySource::Path {
                        path: member.path.clone(),
                    },
                    declaration: "workspace member".into(),
                },
            ) {
                lock_diagnostics.push(format!(
                    "Workspace member {}@{} is missing or has a different version in Cargo.lock.",
                    member.name, member.version
                ));
            }
            for dependency in &member.declared_deps {
                if member_names.contains(&dependency.package) {
                    continue;
                }
                let registry_requirement = match &dependency.source {
                    DependencySource::Registry { version, .. } => version.as_deref(),
                    _ => None,
                };
                if let Some(requirement) = registry_requirement {
                    let requirement = match VersionReq::parse(requirement) {
                        Ok(requirement) => requirement,
                        Err(_) => {
                            return Ok(deopt(
                                "cargo.semantics",
                                &format!(
                                    "Dependency {} has invalid semver requirement {requirement}.",
                                    dependency.name
                                ),
                                (root, &fs, &git, completed, checkpoints),
                                "Review the dependency version requirement.",
                            ));
                        }
                    };
                    let locked = lock
                        .as_ref()
                        .into_iter()
                        .flat_map(|lock| &lock.package)
                        .filter(|package| {
                            package.name == dependency.package
                                && package
                                    .source
                                    .as_deref()
                                    .is_some_and(|source| source.starts_with("registry+"))
                        })
                        .filter_map(|package| semver::Version::parse(&package.version).ok())
                        .any(|version| requirement.matches(&version));
                    if !locked {
                        lock_diagnostics.push(format!(
                            "Dependency {} declared by {} has no lockfile version matching {}.",
                            dependency.name, member.name, requirement
                        ));
                    }
                    continue;
                }
                if !expected_lock(&dependency.package, "", dependency) {
                    lock_diagnostics.push(format!(
                        "Dependency {} declared by {} has no compatible lockfile entry.",
                        dependency.name, member.name
                    ));
                }
            }
        }
        for package in lock.as_ref().into_iter().flat_map(|lock| &lock.package) {
            if package.source.is_none()
                && !member_names.contains(&package.name)
                && !members
                    .iter()
                    .flat_map(|member| &member.declared_deps)
                    .any(|dependency| dependency.package == package.name)
            {
                lock_diagnostics.push(format!("Local lockfile package {}@{} has no matching workspace member or declared path dependency.", package.name, package.version));
            }
        }
    }
    completed.push("lock_audit".into());
    checkpoints.push(CompletedStep {
        id: "lock_audit".into(),
        summary: json!({ "lockfile_present": lock.is_some(), "lockfile_packages": lock.as_ref().map_or(0, |lock| lock.package.len()), "diagnostics": lock_diagnostics }),
        reads: if lock.is_some() { vec!["Cargo.lock".into()] } else { vec![] },
    });

    let mut checks = Vec::new();
    let missing_lock = lock.is_none() && require_lockfile;
    checks.push(check(
        "lockfile_present",
        !missing_lock,
        if missing_lock {
            vec!["Cargo.lock is required but missing.".into()]
        } else {
            vec![]
        },
        json!({"required": require_lockfile, "present": lock.is_some()}),
    ));
    let metadata_failures = members
        .iter()
        .filter(|member| member.version.is_empty() || member.license.is_empty())
        .map(|member| {
            format!(
                "{} is missing {}",
                member.name,
                match (member.version.is_empty(), member.license.is_empty()) {
                    (true, true) => "version and license",
                    (true, false) => "version",
                    _ => "license",
                }
            )
        })
        .collect::<Vec<_>>();
    checks.push(check(
        "member_metadata",
        metadata_failures.is_empty(),
        metadata_failures,
        json!({}),
    ));
    let target_version = expected_version
        .or(workspace
            .package
            .as_ref()
            .and_then(|package| package.version.as_deref()))
        .or_else(|| members.first().map(|member| member.version.as_str()))
        .filter(|version| !version.is_empty());
    let version_failures = members
        .iter()
        .filter(|member| {
            target_version.is_some() && Some(member.version.as_str()) != target_version
        })
        .map(|member| {
            format!(
                "{} has version {}; expected {}.",
                member.name,
                member.version,
                target_version.unwrap_or("<missing>")
            )
        })
        .collect::<Vec<_>>();
    checks.push(check(
        "consistent_versions",
        version_failures.is_empty(),
        version_failures,
        json!({"expected": target_version}),
    ));
    let target_license = expected_license
        .or(workspace
            .package
            .as_ref()
            .and_then(|package| package.license.as_deref()))
        .or_else(|| members.first().map(|member| member.license.as_str()))
        .filter(|license| !license.is_empty());
    let license_failures = members
        .iter()
        .filter(|member| {
            target_license.is_some() && Some(member.license.as_str()) != target_license
        })
        .map(|member| {
            format!(
                "{} has license {}; expected {}.",
                member.name,
                member.license,
                target_license.unwrap_or("<missing>")
            )
        })
        .collect::<Vec<_>>();
    checks.push(check(
        "consistent_licenses",
        license_failures.is_empty(),
        license_failures,
        json!({"expected": target_license}),
    ));
    let missing_paths = declared_external
        .iter()
        .filter(|(_, _, evidence)| evidence["status"] == "missing")
        .map(|(member, dependency, _)| {
            format!(
                "{} declares missing path dependency {}.",
                member.name, dependency.name
            )
        })
        .collect::<Vec<_>>();
    checks.push(check(
        "path_dependencies",
        missing_paths.is_empty(),
        missing_paths,
        json!({"declared_external": declared_external.len()}),
    ));
    let external_diags = declared_external
        .iter()
        .filter(|(_, _, evidence)| evidence["status"] != "present")
        .map(|(member, dependency, evidence)| {
            format!(
                "{} -> {}: {}",
                member.name,
                dependency.name,
                evidence["status"].as_str().unwrap_or("unknown")
            )
        })
        .collect::<Vec<_>>();
    checks.push(check(
        "external_dependencies",
        external_diags.is_empty(),
        external_diags,
        json!({"count": declared_external.len()}),
    ));
    checks.push(check(
        "lockfile_consistency",
        lock_diagnostics.is_empty(),
        lock_diagnostics,
        json!({"lockfile_present": lock.is_some()}),
    ));
    if git.dirty == Some(true) {
        checks.push(check(
            "clean_worktree",
            false,
            vec!["Git worktree has changes; a release preflight requires a clean worktree.".into()],
            json!({"dirty": true}),
        ));
    } else {
        checks.push(check(
            "clean_worktree",
            git.dirty == Some(false),
            if git.is_git_worktree {
                vec![]
            } else {
                vec!["Git state is unavailable in this non-Git workspace.".into()]
            },
            json!({"dirty": git.dirty}),
        ));
    }
    let member_values = members.iter().map(|member| json!({
        "name": member.name,
        "path": member.path,
        "manifest": member.manifest,
        "version": member.version,
        "license": member.license,
        "workspace_inherited_version": member.workspace_inherited_version,
        "workspace_inherited_license": member.workspace_inherited_license,
        "dependencies": member.declared_deps.iter().map(dependency_json).collect::<Vec<_>>(),
    })).collect::<Vec<_>>();
    let external_values = declared_external.iter().map(|(member, dependency, evidence)| json!({"member": member.name, "dependency": dependency.name, "package": dependency.package, "evidence": evidence})).collect::<Vec<_>>();
    let registry_sources = lock.as_ref().map(|lock| lock.package.iter().filter(|package| package.source.as_deref().is_some_and(|source| source.starts_with("registry+"))).map(|package| json!({"name": package.name, "version": package.version, "source": package.source})).collect::<Vec<_>>()).unwrap_or_default();
    let git_sources = lock.as_ref().map(|lock| lock.package.iter().filter(|package| package.source.as_deref().is_some_and(|source| source.starts_with("git+"))).map(|package| json!({"name": package.name, "version": package.version, "source": package.source})).collect::<Vec<_>>()).unwrap_or_default();
    let report = json!({
        "schema_version": 1,
        "skill_id": tracejit_core::RUST_WORKSPACE_PREFLIGHT,
        "workspace_root": root_display,
        "release_ready": checks.iter().all(|check| check["status"] == "pass") && git.dirty == Some(false),
        "git": git::summary(&git),
        "workspace": { "root_manifest": "Cargo.toml", "member_count": members.len(), "member_patterns": workspace.members, "exclude": workspace.exclude },
        "members": member_values,
        "dependencies": { "external": external_values, "registry_lock_packages": registry_sources, "git_lock_packages": git_sources },
        "checks": checks,
        "limitations": crate::ir::rust_workspace_preflight().known_limitations,
    });
    completed.push("assemble_report".into());
    let checkpoint = make_checkpoint(root, &fs, &git, checkpoints, vec![]);
    Ok(PreflightOutcome::Report {
        report,
        checkpoint,
        completed_steps: completed,
    })
}

fn dependency_json(dependency: &Dependency) -> Value {
    let (kind, requirement) = match &dependency.source {
        DependencySource::Registry { version, source } => {
            ("registry", json!({"version": version, "source": source}))
        }
        DependencySource::Git { url } => ("git", json!({"url": url})),
        DependencySource::Path { path } => ("path", json!({"path": path})),
        DependencySource::Workspace => ("workspace", json!({})),
    };
    json!({"name": dependency.name, "package": dependency.package, "kind": kind, "requirement": requirement, "declaration": dependency.declaration})
}

fn expand_members(
    workspace: &Workspace,
    fs: &mut ReadOnlyFs,
) -> Result<BTreeSet<String>, ReadError> {
    let mut builder = GlobSetBuilder::new();
    for pattern in &workspace.members {
        let pattern = pattern.trim_end_matches('/');
        let manifest = if pattern == "." {
            "Cargo.toml".into()
        } else {
            format!("{pattern}/Cargo.toml")
        };
        builder.add(Glob::new(&manifest).map_err(|_| ReadError::UnsafePath(pattern.into()))?);
    }
    let member_matcher = builder
        .build()
        .map_err(|_| ReadError::UnsafePath("workspace.members".into()))?;
    let mut exclude_builder = GlobSetBuilder::new();
    for pattern in &workspace.exclude {
        let pattern = pattern.trim_end_matches('/');
        let manifest = if pattern == "." {
            "Cargo.toml".into()
        } else {
            format!("{pattern}/Cargo.toml")
        };
        exclude_builder
            .add(Glob::new(&manifest).map_err(|_| ReadError::UnsafePath(pattern.into()))?);
    }
    let exclude_matcher = exclude_builder
        .build()
        .map_err(|_| ReadError::UnsafePath("workspace.exclude".into()))?;
    let manifests = fs.glob(&["**/Cargo.toml".into()])?;
    let paths = manifests
        .into_iter()
        .filter(|manifest| member_matcher.is_match(manifest) && !exclude_matcher.is_match(manifest))
        .map(|manifest| {
            manifest
                .strip_suffix("/Cargo.toml")
                .map_or(".".into(), |path| {
                    if path.is_empty() {
                        ".".into()
                    } else {
                        path.into()
                    }
                })
        })
        .collect();
    Ok(paths)
}

fn validate_supported_tables(manifest: &Manifest, root: bool) -> Result<(), String> {
    let supported = [
        "package",
        "workspace",
        "dependencies",
        "dev-dependencies",
        "build-dependencies",
        "target",
        "lib",
        "bin",
        "features",
        "profile",
        "patch",
        "replace",
        "lints",
        "badges",
        "package.metadata",
    ];
    for table in manifest.tables.keys() {
        if !supported.contains(&table.as_str()) {
            return Err(format!(
                "Unsupported Cargo table [{table}]; refusing to infer its semantics."
            ));
        }
    }
    if root
        && manifest.workspace.as_ref().is_some_and(|workspace| {
            workspace
                .members
                .iter()
                .chain(&workspace.exclude)
                .any(|pattern| {
                    pattern.starts_with('/')
                        || pattern.contains("..")
                        || pattern.contains(':')
                        || pattern.contains('\\')
                })
        })
    {
        return Err("Workspace member and exclude patterns must be workspace-relative and cannot contain '..'.".into());
    }
    Ok(())
}

fn inherited_string(
    value: Option<&toml::Value>,
    workspace_value: Option<&String>,
    field: &str,
    path: &str,
) -> Result<(Option<String>, bool), String> {
    match value {
        None => Ok((None, false)),
        Some(toml::Value::String(value)) => Ok((Some(value.clone()), false)),
        Some(toml::Value::Table(table))
            if table.get("workspace") == Some(&toml::Value::Boolean(true)) && table.len() == 1 =>
        {
            Ok((workspace_value.cloned(), true))
        }
        Some(_) => Err(format!(
            "{path}: package.{field} supports only a string or '{field}.workspace = true'."
        )),
    }
}

fn collect_dependencies(
    manifest: &Manifest,
    workspace: &BTreeMap<String, toml::Value>,
) -> Result<Vec<Dependency>, String> {
    let mut result = Vec::new();
    for table in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if let Some(toml::Value::Table(dependencies)) = manifest.tables.get(table) {
            parse_dependency_table(dependencies, workspace, table, &mut result)?;
        }
    }
    if let Some(toml::Value::Table(targets)) = manifest.tables.get("target") {
        for (target, config) in targets {
            let toml::Value::Table(config) = config else {
                return Err(format!("Unsupported target configuration '{target}'."));
            };
            for table in ["dependencies", "dev-dependencies", "build-dependencies"] {
                if let Some(toml::Value::Table(dependencies)) = config.get(table) {
                    parse_dependency_table(
                        dependencies,
                        workspace,
                        &format!("target.{target}.{table}"),
                        &mut result,
                    )?;
                }
            }
        }
    }
    Ok(result)
}

fn parse_dependency_table(
    table: &toml::map::Map<String, toml::Value>,
    workspace: &BTreeMap<String, toml::Value>,
    declaration: &str,
    result: &mut Vec<Dependency>,
) -> Result<(), String> {
    for (name, value) in table {
        let mut dependency = parse_dependency(name, value, declaration)?;
        if dependency.source == DependencySource::Workspace {
            let inherited = workspace.get(name).ok_or_else(|| format!("Dependency '{name}' uses workspace = true but [workspace.dependencies.{name}] is missing."))?;
            let mut base = parse_dependency(name, inherited, "workspace.dependencies")?;
            if base.source == DependencySource::Workspace {
                return Err(format!(
                    "Workspace dependency '{name}' cannot recursively inherit itself."
                ));
            }
            base.declaration = format!("{declaration}.{name} (workspace inherited)");
            dependency = base;
        }
        result.push(dependency);
    }
    Ok(())
}

fn parse_dependency(
    name: &str,
    value: &toml::Value,
    declaration: &str,
) -> Result<Dependency, String> {
    let (package, source) = match value {
        toml::Value::String(version) => (
            name.into(),
            DependencySource::Registry {
                version: Some(version.clone()),
                source: None,
            },
        ),
        toml::Value::Table(table) => {
            let package = match table.get("package") {
                Some(toml::Value::String(package)) => package.clone(),
                None => name.into(),
                Some(_) => {
                    return Err(format!(
                        "Dependency '{name}' has a non-string package name."
                    ));
                }
            };
            let workspace = table
                .get("workspace")
                .and_then(toml::Value::as_bool)
                .unwrap_or(false);
            let path = table.get("path").and_then(toml::Value::as_str);
            let git = table.get("git").and_then(toml::Value::as_str);
            if table.contains_key("workspace") && !workspace {
                return Err(format!(
                    "Dependency '{name}' has a non-boolean or false workspace marker."
                ));
            }
            for key in ["path", "git", "version", "registry", "branch", "tag", "rev"] {
                if table.get(key).is_some_and(|value| !value.is_str()) {
                    return Err(format!("Dependency '{name}' has a non-string {key} field."));
                }
            }
            if workspace
                && table.keys().any(|key| {
                    key != "workspace"
                        && key != "features"
                        && key != "default-features"
                        && key != "optional"
                })
            {
                return Err(format!(
                    "Dependency '{name}' overrides inherited source fields; this is unsupported in v0.1."
                ));
            }
            let source = match (workspace, path, git) {
                (true, None, None) => DependencySource::Workspace,
                (false, Some(path), None) => DependencySource::Path { path: path.into() },
                (false, None, Some(url)) => DependencySource::Git { url: url.into() },
                (false, None, None) => DependencySource::Registry {
                    version: table
                        .get("version")
                        .and_then(toml::Value::as_str)
                        .map(str::to_owned),
                    source: table
                        .get("registry")
                        .and_then(toml::Value::as_str)
                        .map(|registry| format!("registry+{registry}")),
                },
                _ => {
                    return Err(format!(
                        "Dependency '{name}' has an ambiguous path/git/workspace declaration."
                    ));
                }
            };
            (package, source)
        }
        _ => {
            return Err(format!(
                "Dependency '{name}' has an unsupported declaration."
            ));
        }
    };
    Ok(Dependency {
        name: name.into(),
        package,
        source,
        declaration: declaration.into(),
    })
}

fn normalize_relative(member: &str, dependency: &str) -> String {
    let mut parts = if member == "." {
        vec![]
    } else {
        member.split('/').collect::<Vec<_>>()
    };
    let dependency = dependency.replace('\\', "/");
    for part in dependency.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    parts.push("..");
                }
            }
            part => parts.push(part),
        }
    }
    if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    }
}

fn make_checkpoint(
    root: &Path,
    fs: &ReadOnlyFs,
    git: &GitState,
    steps: Vec<CompletedStep>,
    remaining: Vec<String>,
) -> Checkpoint {
    let fingerprint = fs.fingerprint(git.head.clone(), git.tracked_change_digest.clone());
    let _ = root;
    Checkpoint {
        skill_id: tracejit_core::RUST_WORKSPACE_PREFLIGHT.into(),
        skill_version: 1,
        fingerprint,
        completed_steps: steps,
        remaining_goals: remaining,
        read_bytes: fs.bytes_read(),
    }
}

fn deopt(
    guard_id: &str,
    diagnostic: &str,
    state: (
        &Path,
        &ReadOnlyFs,
        &GitState,
        Vec<String>,
        Vec<CompletedStep>,
    ),
    remaining: &str,
) -> PreflightOutcome {
    let (root, fs, git, completed, steps) = state;
    PreflightOutcome::Deopt {
        reason: DeoptReason {
            category: GuardCategory::Applicability,
            guard_id: guard_id.into(),
            diagnostic: diagnostic.into(),
        },
        checkpoint: make_checkpoint(root, fs, git, steps, vec![remaining.into()]),
        completed_steps: completed,
    }
}

fn check(id: &str, passed: bool, diagnostics: Vec<String>, evidence: Value) -> Value {
    json!({"id": id, "status": if passed { "pass" } else { "fail" }, "diagnostics": diagnostics, "evidence": evidence})
}

fn internal_error(diagnostic: String, step: &str) -> String {
    format!("{step}: {diagnostic}")
}
