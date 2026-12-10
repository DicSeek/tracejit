use std::{fs, path::Path};

use serde_json::json;
use tracejit_vm::check::{CheckError, Preset, check_workspace, gate_check_group};
use tracejit_vm::ci::{self, CiOutcome};

const LOCKED: &str = "ci.locked_flag";
const CONFIG: &str = ".tracejit.toml";
const VERIFY: &str = ".github/workflows/Verify.yaml";

fn write(root: &Path, path: &str, contents: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

#[test]
fn locked_policy_handles_literal_cargo_words_in_run_steps() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    write(
        root,
        VERIFY,
        r#"
on: push
jobs:
  rust:
    steps:
      - run: cargo +1.95.0 --locked build --release
      - run: cargo test --workspace '--locked'
      - run: cargo clippy --locked -- -D warnings
      - run: |
          # cargo build
          echo 'cargo test'
          cargo fmt
          cargo build --locked
      - run: cargo +stable build
      - run: |
          cargo test --locked
          cargo clippy '--' --locked
      - run: 'cargo build # --locked'
      - run: cargo test && echo --locked
      - run: cargo test --config 'private_text = "--locked"'
      - run: cargo test --features "--locked"
      - run: cargo build --profile=--locked
      - run: cargo test ${{ matrix.cargo_args }}
"#,
    );
    let check = || check_workspace(root, None, Some(&[LOCKED.into()]));
    let report = check().unwrap();
    assert_eq!(report.checks_run, 1);
    let result = &report.results[0];
    assert_eq!(result.id, LOCKED);
    assert!(!result.passed);
    assert_eq!(result.diagnostics, (5..=11).map(|step| format!(
        "{VERIFY}: job \"rust\", step {step} must use --locked for Cargo build, test, and clippy commands."
    )).collect::<Vec<_>>());

    write(root, CONFIG, "[ci]\nrequire_locked_flag = false");
    assert!(check().unwrap().passed());
    write(root, CONFIG, "[checks]\ndisable = ['ci.locked_flag']");
    assert!(matches!(check(),
        Err(CheckError::InvalidSelection(message)) if message.contains("disabled")));
    let preset_report = check_workspace(root, Some(Preset::Ci), None).unwrap();
    assert!(
        preset_report
            .results
            .iter()
            .all(|result| result.id != LOCKED)
    );

    write(root, CONFIG, "[ci]");
    write(root, VERIFY, "on: [");
    assert!(matches!(check(),
        Err(CheckError::Unavailable("GitHub Actions", message)) if message.contains(VERIFY)));
}

#[test]
fn configured_names_scope_standard_policy_and_legacy_checks_all_workflows() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let nightly = ".github/workflows/nightly.yml";
    write(root, VERIFY, "on: [push, pull_request]\njobs: {}\n");
    write(
        root,
        nightly,
        "on: schedule\njobs:\n  nightly:\n    steps:\n      - run: cargo build private_text\n",
    );
    for required in ["", "required_workflows = []"] {
        write(root, CONFIG, &format!("[ci]\n{required}"));
        let report = check_workspace(root, Some(Preset::Ci), None).unwrap();
        let failed = report
            .results
            .iter()
            .filter(|result| !result.passed)
            .map(|result| result.id)
            .collect::<Vec<_>>();
        assert_eq!(failed, [LOCKED, "ci.required_triggers"]);
    }
    write(root, CONFIG, "[ci]\nrequired_workflows = ['Verify.yaml']");
    assert!(
        check_workspace(root, Some(Preset::Ci), None)
            .unwrap()
            .passed()
    );

    let params = json!({"required_workflows": ["Verify.yaml"], "required_triggers": ["push"]});
    assert_eq!(gate_check_group(LOCKED), None);
    for run in [ci::run, ci::run_for_gate] {
        let CiOutcome::Report { report, .. } = run(root, "root".into(), &params).unwrap() else {
            panic!("expected legacy report");
        };
        assert_eq!(
            report["workflows"],
            json!([
                {"path": nightly, "triggers": ["schedule"]},
                {"path": VERIFY, "triggers": ["push", "pull_request"]}
            ])
        );
        assert_eq!(report["checks"][1]["id"], format!("trigger:{nightly}:push"));
        assert_eq!(report["checks"][1]["status"], "fail");
        assert_eq!(report["checks"].as_array().unwrap().len(), 3);
    }
}
