use serde_json::json;
use tracejit_core::*;

fn guard(id: &str, category: GuardCategory, kind: GuardKind, description: &str) -> Guard {
    Guard {
        id: id.into(),
        category,
        kind,
        description: description.into(),
    }
}

fn step(id: &str, op: StepOp, reads: ReadDeclaration, outcome_checks: Vec<OutcomeCheck>) -> IrStep {
    IrStep {
        id: id.into(),
        op,
        execution_guards: vec![guard(
            &format!("{id}.completed"),
            GuardCategory::Execution,
            GuardKind::ToolCompleted,
            "The native operator completed without an execution error.",
        )],
        outcome_checks,
        reads,
    }
}

fn check(id: &str, kind: OutcomeCheckKind, description: &str) -> OutcomeCheck {
    OutcomeCheck {
        id: id.into(),
        kind,
        required: true,
        description: description.into(),
    }
}

fn schema(properties: serde_json::Value, required: &[&str]) -> serde_json::Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

pub fn rust_workspace_preflight() -> SkillIr {
    let input_schema = schema(
        json!({
            "require_lockfile": { "type": "boolean", "default": true },
            "expected_version": { "type": "string" },
            "expected_license": { "type": "string" }
        }),
        &[],
    );
    let check_schema = json!({
        "type": "object",
        "properties": {
            "id": { "type": "string" },
            "status": { "enum": ["pass", "fail", "not_applicable"] },
            "diagnostics": { "type": "array", "items": { "type": "string" } },
            "evidence": { "type": "object" }
        },
        "required": ["id", "status", "diagnostics", "evidence"],
        "additionalProperties": false
    });
    let output_schema = schema(
        json!({
            "schema_version": { "const": 1 },
            "skill_id": { "const": RUST_WORKSPACE_PREFLIGHT },
            "workspace_root": { "type": "string" },
            "release_ready": { "type": "boolean" },
            "git": { "type": "object" },
            "workspace": { "type": "object" },
            "members": { "type": "array", "items": { "type": "object" } },
            "dependencies": { "type": "object" },
            "checks": { "type": "array", "items": check_schema },
            "limitations": { "type": "array", "items": { "type": "string" } }
        }),
        &[
            "schema_version",
            "skill_id",
            "workspace_root",
            "release_ready",
            "git",
            "workspace",
            "members",
            "dependencies",
            "checks",
            "limitations",
        ],
    );
    SkillIr {
        id: RUST_WORKSPACE_PREFLIGHT.into(),
        version: 1,
        input_schema,
        output_schema,
        applicability: vec![
            guard("cargo.workspace", GuardCategory::Applicability, GuardKind::CargoWorkspace, "The root manifest declares a Cargo workspace."),
            guard("cargo.semantics", GuardCategory::Applicability, GuardKind::SupportedCargoSemantics, "All workspace and dependency declarations are within the supported Cargo subset."),
            guard("report.schema", GuardCategory::Execution, GuardKind::OutputSchema, "The report matches the declared output schema."),
        ],
        steps: vec![
            step("git_state", StepOp::GitState, ReadDeclaration { files: vec![".git/HEAD".into()], ..Default::default() }, vec![]),
            step("root_manifest", StepOp::RootManifest, ReadDeclaration { files: vec!["Cargo.toml".into()], ..Default::default() }, vec![]),
            step("member_manifests", StepOp::MemberManifests, ReadDeclaration { files: vec!["Cargo.toml".into()], globs: vec!["workspace member directories".into()], ..Default::default() }, vec![]),
            step("lock_audit", StepOp::LockAudit, ReadDeclaration { files: vec!["Cargo.lock".into()], ..Default::default() }, vec![
                check("lockfile_present", OutcomeCheckKind::LockfilePresent, "Cargo.lock exists when required."),
                check("path_dependencies", OutcomeCheckKind::DeclaredPathDependenciesExist, "Every external declared path dependency has a manifest."),
                check("external_dependencies", OutcomeCheckKind::ExternalDependenciesReviewed, "External path and git dependencies are enumerated for review."),
            ]),
            step("assemble_report", StepOp::AssembleReport, ReadDeclaration::default(), vec![
                check("member_metadata", OutcomeCheckKind::MemberMetadata, "All workspace members have a version and license."),
                check("consistent_versions", OutcomeCheckKind::ConsistentVersions, "Member versions agree with the requested workspace version."),
                check("consistent_licenses", OutcomeCheckKind::ConsistentLicenses, "Member licenses agree with the requested workspace license."),
            ]),
        ],
        capabilities: CapabilityManifest {
            filesystem: ReadDeclaration { files: vec!["Cargo.toml".into(), "Cargo.lock".into(), "<member>/Cargo.toml".into()], globs: vec!["workspace.members".into()], ..Default::default() },
            git_read_only: true,
            process: false,
            network: false,
            writes: false,
        },
        recovery_policy: RecoveryPolicy::default(),
        known_limitations: vec![
            "Cargo target-specific dependencies are enumerated but not evaluated against the host target.".into(),
            "Unquoted TOML dotted dependency keys are rejected rather than interpreted heuristically.".into(),
            "Workspace membership follows declared local path dependencies within the supplied root. Dependency and feature resolution are left to Cargo.".into(),
        ],
    }
}

pub fn repo_ci_compliance() -> SkillIr {
    let input_schema = schema(
        json!({
            "required_workflows": { "type": "array", "items": { "type": "string" } },
            "required_triggers": { "type": "array", "items": { "type": "string" } },
            "rules": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "file": { "type": "string" },
                        "contains": { "type": "array", "items": { "type": "string" } },
                        "not_contains": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["id", "file"],
                    "additionalProperties": false
                }
            }
        }),
        &["required_workflows", "required_triggers", "rules"],
    );
    let output_schema = schema(
        json!({
            "schema_version": { "const": 1 },
            "skill_id": { "const": REPO_CI_COMPLIANCE },
            "workspace_root": { "type": "string" },
            "compliant": { "type": "boolean" },
            "workflow_count": { "type": "integer", "minimum": 0 },
            "workflows": { "type": "array", "items": { "type": "object" } },
            "checks": { "type": "array" },
            "limitations": { "type": "array", "items": { "type": "string" } }
        }),
        &[
            "schema_version",
            "skill_id",
            "workspace_root",
            "compliant",
            "workflow_count",
            "workflows",
            "checks",
            "limitations",
        ],
    );
    SkillIr {
        id: REPO_CI_COMPLIANCE.into(),
        version: 1,
        input_schema,
        output_schema,
        applicability: vec![guard("ci.github_actions", GuardCategory::Applicability, GuardKind::GithubActionsCi, "CI configuration uses GitHub Actions workflows under .github/workflows.")],
        steps: vec![
            step("ci_workflows", StepOp::CiWorkflows, ReadDeclaration { globs: vec![".github/workflows/*.yml".into(), ".github/workflows/*.yaml".into()], ..Default::default() }, vec![]),
            step("ci_compliance", StepOp::CiCompliance, ReadDeclaration::default(), vec![
                check("required_workflows", OutcomeCheckKind::RequiredWorkflows, "Required workflow files exist."),
                check("required_triggers", OutcomeCheckKind::RequiredTriggers, "Each workflow declares all required event triggers."),
                check("declared_ci_rules", OutcomeCheckKind::DeclaredCiRules, "Each declarative text rule is satisfied."),
            ]),
        ],
        capabilities: CapabilityManifest {
            filesystem: ReadDeclaration { globs: vec![".github/workflows/*.yml".into(), ".github/workflows/*.yaml".into()], ..Default::default() },
            git_read_only: false,
            process: false,
            network: false,
            writes: false,
        },
        recovery_policy: RecoveryPolicy { min_completed_steps: 2, ..Default::default() },
        known_limitations: vec![
            "Only GitHub Actions is in scope for v0.1.".into(),
            "Trigger discovery supports mapping and sequence YAML forms and literal scalar text; full YAML expression evaluation is outside the seed skill.".into(),
        ],
    }
}

pub fn skill(id: &str) -> Option<SkillIr> {
    match id {
        RUST_WORKSPACE_PREFLIGHT => Some(rust_workspace_preflight()),
        REPO_CI_COMPLIANCE => Some(repo_ci_compliance()),
        _ => None,
    }
}

pub fn all_skills() -> Vec<SkillIr> {
    vec![rust_workspace_preflight(), repo_ci_compliance()]
}
