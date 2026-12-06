use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Value, json};
use tracejit_compiler::evolution::{
    EvolutionPolicy, EvolutionRecord, activate_evolution, approve_evolution, evolve,
    evolve_with_data_dir, health_persistent,
};
use tracejit_compiler::{GuardCounterexample, ParameterContract};
use tracejit_core::{
    ExecuteRequest, ExecuteResult, LifecycleState, LifecycleStore, REPO_CI_COMPLIANCE,
};
use tracejit_ingest::{Capability, ToolEvent, Trace, TraceOutcome};
use tracejit_vm::run_fast;

static REGISTRY: Mutex<()> = Mutex::new(());

struct Fixtures {
    directory: tempfile::TempDir,
}

impl Fixtures {
    fn new() -> Self {
        Self {
            directory: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    fn workspace(&self, name: &str) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(path.join(".github/workflows")).unwrap();
        fs::write(
            path.join(".github/workflows/ci.yml"),
            "name: CI\non: [push, pull_request]\njobs:\n  test:\n    runs-on: windows-latest\n    steps:\n      - run: cargo test\n",
        )
        .unwrap();
        path
    }

    fn trace(&self, name: &str, triggers: &[&str]) -> Trace {
        let workspace = self.workspace(name);
        let params = json!({"required_workflows":["ci.yml"],"required_triggers":triggers,"rules":[{"id":"test","file":".github/workflows/ci.yml","contains":["cargo test"]}]});
        let request = ExecuteRequest {
            skill_id: REPO_CI_COMPLIANCE.into(),
            workspace_root: workspace.to_string_lossy().into_owned(),
            params: params.clone(),
        };
        let ExecuteResult::FastResult { result, .. } = run_fast(&request) else {
            panic!("fixture must run")
        };
        Trace {
            schema_version: 1,
            task_family: REPO_CI_COMPLIANCE.into(),
            host: "codex_cli".into(),
            params: json!({"workspace_root":request.workspace_root,"params":params}),
            events: vec![ToolEvent {
                seq: 1,
                tool: "ci_workflows".into(),
                capability: Capability::FileRead,
                input: json!({"glob":".github/workflows/*.yml"}),
                output: json!({"success":true}),
                success: true,
                dependencies: Vec::new(),
            }],
            final_output: result,
            outcome: TraceOutcome::Success,
        }
    }

    fn counterexample(&self) -> GuardCounterexample {
        let path = self.path("no-ci");
        fs::create_dir_all(&path).unwrap();
        GuardCounterexample {
            workspace_root: path.to_string_lossy().into_owned(),
            params: json!({"required_workflows":[],"required_triggers":[],"rules":[]}),
            expected_status: "fallback_required".into(),
            description: "No GitHub Actions workflows".into(),
        }
    }
}

fn contract() -> ParameterContract {
    ParameterContract {
        skill_id: REPO_CI_COMPLIANCE.into(),
        reviewed_fields: ["required_workflows", "required_triggers", "rules"]
            .into_iter()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>(),
        declaration: "All fields vary by repository and are validated by the native schema.".into(),
    }
}

fn policy() -> EvolutionPolicy {
    EvolutionPolicy {
        min_health_samples: 1,
        max_deopt_rate: 0.5,
        ..Default::default()
    }
}

fn approval(fixtures: &Fixtures, candidate_id: &str) -> PathBuf {
    let path = fixtures.path("approval.json");
    fs::write(
        &path,
        serde_json::to_vec(&json!({"schema_version":1,"candidate_id":candidate_id,"reviewer":"named-reviewer","decision":"approved","rationale":"Reviewed all replay, counterexamples, capabilities and unseen variants."})).unwrap(),
    )
    .unwrap();
    path
}

#[test]
fn full_recompilation_revalidates_and_activates_an_audited_version() {
    let _registry = REGISTRY.lock().unwrap_or_else(|error| error.into_inner());
    let fixtures = Fixtures::new();
    let historical = vec![fixtures.trace("historical", &["push"])];
    let new = vec![fixtures.trace("new", &["push", "pull_request"])];
    let unseen = vec![fixtures.trace("unseen", &["pull_request"])];
    let outcome = evolve(
        &historical,
        &new,
        &unseen,
        contract(),
        &[fixtures.counterexample()],
        policy(),
        &fixtures.path("evolution"),
    )
    .unwrap();
    assert_eq!(outcome.candidate.skill.version, 2);
    assert_eq!(outcome.report.status, "awaiting_evolution_approval");
    assert_eq!(outcome.report.historical_regression_rate, 1.0);
    assert_eq!(outcome.report.new_replay_rate, 1.0);
    assert_eq!(outcome.report.generalization.generalization_rate, Some(1.0));
    assert!(!outcome.report.capability_diff.approval_required);
    let activation = approve_evolution(
        &outcome.path,
        &approval(&fixtures, &outcome.candidate.candidate_id),
        &fixtures.path("active.json"),
    )
    .unwrap();
    assert_eq!(activation.status, "active");
    let request = ExecuteRequest {
        skill_id: REPO_CI_COMPLIANCE.into(),
        workspace_root: fixtures.workspace("execute").to_string_lossy().into_owned(),
        params: json!({"required_workflows":["ci.yml"],"required_triggers":[],"rules":[]}),
    };
    let ExecuteResult::FastResult { skill_version, .. } = run_fast(&request) else {
        panic!("evolved skill must execute")
    };
    assert_eq!(skill_version, 2);
    let health = tracejit_core::skill_health(REPO_CI_COMPLIANCE, 2).unwrap();
    assert_eq!(health.executions, 1);
    assert_eq!(health.deopts, 0);
    let empty = fixtures.path("empty");
    fs::create_dir_all(&empty).unwrap();
    let request = ExecuteRequest {
        skill_id: REPO_CI_COMPLIANCE.into(),
        workspace_root: empty.to_string_lossy().into_owned(),
        params: json!({"required_workflows":[],"required_triggers":[],"rules":[]}),
    };
    assert_eq!(run_fast(&request).status().as_str(), "fallback_required");
    let health = tracejit_core::skill_health(REPO_CI_COMPLIANCE, 2).unwrap();
    assert_eq!(health.state, LifecycleState::Quarantined);
    let ExecuteResult::FastResult { skill_version, .. } =
        run_fast(&request_for(fixtures.trace("fallback", &[])))
    else {
        panic!("seed remains available after quarantine")
    };
    assert_eq!(skill_version, 1);
    assert!(tracejit_core::activate_template(REPO_CI_COMPLIANCE, 2, 0.5, 1).is_err());
}

#[test]
fn historical_regression_or_capability_expansion_is_not_activated() {
    let _registry = REGISTRY.lock().unwrap_or_else(|error| error.into_inner());
    let fixtures = Fixtures::new();
    let historical = vec![fixtures.trace("historical", &["push"])];
    let mut new = vec![fixtures.trace("new", &["push", "pull_request"])];
    new[0].final_output["compliant"] = Value::Bool(false);
    let outcome = evolve(
        &historical,
        &new,
        &[],
        contract(),
        &[fixtures.counterexample()],
        policy(),
        &fixtures.path("rejected"),
    )
    .unwrap();
    assert_eq!(outcome.report.status, "rejected");
    assert!(!tracejit_core::template_approved(REPO_CI_COMPLIANCE, 2));
    assert!(
        approve_evolution(
            &outcome.path,
            &approval(&fixtures, &outcome.candidate.candidate_id),
            &fixtures.path("denied.json"),
        )
        .is_err()
    );

    let mut expanded = new;
    expanded[0] = fixtures.trace("expanded", &["push", "pull_request"]);
    expanded[0].events[0].capability = Capability::ProcessExec;
    let outcome = evolve(
        &historical,
        &expanded,
        &[],
        contract(),
        &[fixtures.counterexample()],
        policy(),
        &fixtures.path("expanded"),
    )
    .unwrap();
    assert!(outcome.report.capability_diff.approval_required);
    assert_eq!(outcome.report.status, "rejected");
}

#[test]
fn tampering_and_failed_unseen_variants_are_reported() {
    let _registry = REGISTRY.lock().unwrap_or_else(|error| error.into_inner());
    let fixtures = Fixtures::new();
    let mut unseen = fixtures.trace("unseen", &["pull_request"]);
    unseen.final_output["compliant"] = Value::Bool(false);
    let outcome = evolve(
        &[fixtures.trace("historical", &["push"])],
        &[fixtures.trace("new", &["push", "pull_request"])],
        &[unseen],
        contract(),
        &[fixtures.counterexample()],
        policy(),
        &fixtures.path("generalization"),
    )
    .unwrap();
    assert_eq!(outcome.report.generalization.generalization_rate, Some(0.0));
    assert_eq!(
        outcome.report.generalization.over_specialization_rate,
        Some(1.0)
    );
    let mut record: EvolutionRecord =
        serde_json::from_slice(&fs::read(&outcome.path).unwrap()).unwrap();
    record.report.historical_regression_rate = 0.0;
    fs::write(&outcome.path, serde_json::to_vec(&record).unwrap()).unwrap();
    assert!(
        approve_evolution(
            &outcome.path,
            &approval(&fixtures, &outcome.candidate.candidate_id),
            &fixtures.path("tampered.json"),
        )
        .is_err()
    );
}

fn request_for(trace: Trace) -> ExecuteRequest {
    ExecuteRequest {
        skill_id: trace.task_family,
        workspace_root: trace.params["workspace_root"].as_str().unwrap().into(),
        params: trace.params["params"].clone(),
    }
}

#[test]
fn persistent_registry_evolves_across_versions_and_reopens() {
    let _registry = REGISTRY.lock().unwrap_or_else(|error| error.into_inner());
    let fixtures = Fixtures::new();
    let data_dir = fixtures.path("data");
    let historical = vec![fixtures.trace("historical", &["push"])];
    let new = vec![fixtures.trace("new", &["push", "pull_request"])];
    let unseen = vec![fixtures.trace("unseen", &["pull_request"])];

    let v2 = evolve_with_data_dir(
        &historical,
        &new,
        &unseen,
        contract(),
        &[fixtures.counterexample()],
        policy(),
        &fixtures.path("evolution-v2"),
        &data_dir,
    )
    .unwrap();
    assert_eq!(v2.report.base_version, 1);
    assert_eq!(v2.candidate.skill.version, 2);
    let act_v2 = activate_evolution(
        &v2.path,
        &approval(&fixtures, &v2.candidate.candidate_id),
        &fixtures.path("active-v2.json"),
        &data_dir,
    )
    .unwrap();
    assert_eq!(act_v2.version, 2);

    // Reopen LifecycleStore in a fresh instance and evolve v2 -> v3.
    let reopened = LifecycleStore::open(&data_dir).unwrap();
    assert_eq!(
        reopened.latest_version(REPO_CI_COMPLIANCE).unwrap(),
        Some(2)
    );
    drop(reopened);

    let v3_new = vec![fixtures.trace("new-v3", &["push"])];
    let v3 = evolve_with_data_dir(
        &historical,
        &v3_new,
        &unseen,
        contract(),
        &[fixtures.counterexample()],
        policy(),
        &fixtures.path("evolution-v3"),
        &data_dir,
    )
    .unwrap();
    assert_eq!(v3.report.base_version, 2);
    assert_eq!(v3.candidate.skill.version, 3);
    assert_eq!(v3.report.status, "awaiting_evolution_approval");
    let act_v3 = activate_evolution(
        &v3.path,
        &approval(&fixtures, &v3.candidate.candidate_id),
        &fixtures.path("active-v3.json"),
        &data_dir,
    )
    .unwrap();
    assert_eq!(act_v3.version, 3);

    // Reopen and sync process registry; v3 must execute and v2+v3 must both be persisted.
    LifecycleStore::open(&data_dir)
        .unwrap()
        .sync_process()
        .unwrap();
    let ExecuteResult::FastResult { skill_version, .. } =
        run_fast(&request_for(fixtures.trace("exec-v3", &["push"])))
    else {
        panic!("v3 skill must execute")
    };
    assert_eq!(skill_version, 3);
    let versions = health_persistent(REPO_CI_COMPLIANCE, &data_dir).unwrap();
    assert_eq!(
        versions.iter().map(|h| h.version).collect::<Vec<_>>(),
        vec![2, 3]
    );
    // Re-activating v2 or skipping to a stale base must be rejected.
    assert!(
        activate_evolution(
            &v2.path,
            &approval(&fixtures, &v2.candidate.candidate_id),
            &fixtures.path("active-v2-again.json"),
            &data_dir,
        )
        .is_err()
    );
    // Reset process-global registry state so sibling tests in the same process are isolated.
    LifecycleStore::open(&fixtures.path("clean-reset"))
        .unwrap()
        .sync_process()
        .unwrap();
}
