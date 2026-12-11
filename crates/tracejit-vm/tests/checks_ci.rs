use std::{fs, path::Path, process::Command};

use serde_json::json;
use tracejit_vm::check::{CheckError, CheckStatus, Preset, check_workspace, gate_check_group};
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
    let mut expected = (5..=12)
        .map(|step| format!(
            "{VERIFY}: job \"rust\", step {step} must use --locked for Cargo build, test, and clippy commands."
        ))
        .collect::<Vec<_>>();
    expected.push(format!(
        "{VERIFY}: job \"rust\", step 12 contains shell expressions that were not analyzed; static commands were still checked."
    ));
    assert_eq!(result.diagnostics, expected);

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
    let report = check().unwrap();
    assert_eq!(report.checks_errored, 1);
    assert_eq!(report.results[0].id, LOCKED);
    assert_eq!(report.results[0].status, CheckStatus::Error);
    assert!(report.results[0].diagnostics[0].contains(VERIFY));
}

#[test]
fn dynamic_expressions_warn_without_hiding_static_locked_violations() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    write(
        root,
        VERIFY,
        "on: push\njobs:\n  rust:\n    steps:\n      - run: |\n          cargo test\n          echo ${{ github.ref }}\n",
    );
    let report = check_workspace(root, Some(Preset::Ci), Some(&[LOCKED.into()])).unwrap();
    let result = &report.results[0];
    assert_eq!(result.status, CheckStatus::Fail);
    assert!(!result.passed);
    assert!(
        result
            .diagnostics
            .iter()
            .any(|text| text.contains("must use --locked"))
    );
    assert!(
        result
            .diagnostics
            .iter()
            .any(|text| text.contains("were not analyzed"))
    );

    write(
        root,
        VERIFY,
        "on: push\njobs:\n  rust:\n    steps:\n      - run: echo ${{ github.ref }}\n",
    );
    let report = check_workspace(root, Some(Preset::Ci), Some(&[LOCKED.into()])).unwrap();
    assert!(!report.passed());
    assert!(!report.has_blocking());
    assert_eq!(report.checks_warned, 1);
    assert_eq!(report.results[0].status, CheckStatus::Warning);
}

#[test]
fn file_exceptions_skip_only_matching_findings_and_require_safe_config() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let private_key_header = concat!("-----BEGIN ", "PRIVATE KEY-----\n");
    write(root, "fixtures/private-key.txt", private_key_header);
    write(root, "src/private-key.txt", private_key_header);
    assert!(
        Command::new("git")
            .args(["init", "--quiet", "--template="])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["add", "."])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );

    write(
        root,
        CONFIG,
        "[[checks.exceptions]]\ncheck = 'git.no_large_or_secret_files'\npath = 'fixtures/**'\nreason = 'intentional scanner fixture'\n",
    );
    let report = check_workspace(
        root,
        Some(Preset::RustPersonal),
        Some(&["git.no_large_or_secret_files".into()]),
    )
    .unwrap();
    assert_eq!(report.status, CheckStatus::Fail);
    assert_eq!(report.checks_failed, 1);
    assert_eq!(report.used_exceptions.len(), 1);
    assert_eq!(report.used_exceptions[0].findings, 1);
    assert!(report.results[0].diagnostics[0].contains("src/private-key.txt"));
    assert!(!report.results[0].diagnostics[0].contains("fixtures/private-key.txt"));

    write(
        root,
        CONFIG,
        "[[checks.exceptions]]\ncheck = 'ci.locked_flag'\npath = '**'\nreason = 'unsupported'\n",
    );
    assert!(matches!(
        check_workspace(root, Some(Preset::Ci), None),
        Err(CheckError::InvalidConfig(message)) if message.contains("currently supports only")
    ));
    for invalid_path in ["../outside", "/absolute", "a\\b"] {
        write(
            root,
            CONFIG,
            &format!(
                "[[checks.exceptions]]\ncheck = 'git.no_large_or_secret_files'\npath = {invalid_path:?}\nreason = 'reason'\n"
            ),
        );
        assert!(matches!(
            check_workspace(root, Some(Preset::RustPersonal), Some(&["git.no_large_or_secret_files".into()])),
            Err(CheckError::InvalidConfig(message)) if message.contains("safe workspace-relative")
        ));
    }
    write(
        root,
        CONFIG,
        "[[checks.exceptions]]\ncheck = 'git.no_large_or_secret_files'\npath = 'fixtures/**'\nreason = '   '\n",
    );
    assert!(matches!(
        check_workspace(root, Some(Preset::RustPersonal), None),
        Err(CheckError::InvalidConfig(message)) if message.contains("reason must be non-empty")
    ));
}

#[test]
fn independent_check_execution_errors_are_reported_with_other_results() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    fs::create_dir(root.join("LICENSE")).unwrap();
    write(
        root,
        ".github/workflows/ci.yml",
        "on: [push, pull_request]\njobs: {}\n",
    );
    let report = check_workspace(
        root,
        Some(Preset::Ci),
        Some(&["license.text_present".into(), "ci.required_triggers".into()]),
    )
    .unwrap();
    assert_eq!(report.status, CheckStatus::Error);
    assert_eq!(report.checks_errored, 1);
    assert_eq!(report.checks_passed, 1);
    assert!(!report.passed());
    assert_eq!(report.results[0].status, CheckStatus::Pass);
    assert_eq!(report.results[1].status, CheckStatus::Error);
    assert!(report.text(false).contains("执行错误"));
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
