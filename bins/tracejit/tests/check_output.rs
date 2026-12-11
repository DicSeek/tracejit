use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

const CONFIG: &str = "preset = 'ci'\n[ci]\nrequired_workflows = ['verify.yml']\n";
const WORKFLOW_PATH: &str = ".github/workflows/verify.yml";
const WORKFLOW: &str = "\
name: Verify
on: [push, pull_request]
jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - run: cargo test --locked
";

struct CheckFixture {
    directory: TempDir,
    root: PathBuf,
}

impl CheckFixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("workspace");
        let workflow = root.join(WORKFLOW_PATH);
        fs::create_dir_all(workflow.parent().unwrap()).unwrap();
        fs::write(workflow, WORKFLOW).unwrap();
        fs::write(root.join(".tracejit.toml"), CONFIG).unwrap();
        Self {
            directory,
            root: root.canonicalize().unwrap(),
        }
    }

    fn check(&self, code: i32, args: &[&str]) -> Output {
        let output = Command::new(env!("CARGO_BIN_EXE_tracejit"))
            .args(["check", "--workspace-root"])
            .arg(&self.root)
            .args(args)
            .env(
                "TRACEJIT_STATS_PATH",
                self.directory.path().join("runs.jsonl"),
            )
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        output
    }

    fn text(&self, code: i32, args: &[&str]) -> String {
        let output = self.check(code, args);
        let bytes = if code == 2 {
            assert!(output.stdout.is_empty(), "{output:?}");
            output.stderr
        } else {
            assert!(output.stderr.is_empty(), "{output:?}");
            output.stdout
        };
        normalize_text(String::from_utf8(bytes).unwrap(), &self.root)
    }

    fn json(&self, code: i32, args: &[&str]) -> Value {
        let mut args = args.to_vec();
        args.push("--json");
        let output = self.check(code, &args);
        assert!(output.stderr.is_empty(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn assert_json_results(&self, report: &Value, expected: &[(&str, bool)]) {
        assert_eq!(Path::new(report["root"].as_str().unwrap()), self.root);
        assert_eq!(report["preset"], "ci");
        assert_eq!(report["checks_run"], expected.len());
        assert_eq!(
            report["checks_passed"],
            expected.iter().filter(|(_, passed)| *passed).count(),
        );
        assert!(report["elapsed_ms"].is_u64());
        let results = report["results"].as_array().unwrap();
        assert_eq!(results.len(), expected.len());
        for (result, &(id, passed)) in results.iter().zip(expected) {
            assert_eq!(result["id"], id);
            assert_eq!(result["passed"], passed, "{result}");
            assert_eq!(result["blocking"], !passed, "{result}");
            assert_eq!(result["status"], if passed { "pass" } else { "fail" });
        }
    }
}

fn normalize_text(text: String, root: &Path) -> String {
    let mut text = text.replace(root.to_str().unwrap(), "<workspace>");
    let first_line = text
        .split_once('\n')
        .map_or(text.as_str(), |(line, _)| line);
    if let Some((_, elapsed)) = first_line
        .strip_suffix(" ms")
        .and_then(|line| line.rsplit_once(" · "))
        && !elapsed.is_empty()
        && elapsed.bytes().all(|byte| byte.is_ascii_digit())
    {
        let end = first_line.len() - " ms".len();
        text.replace_range(end - elapsed.len()..end, "<elapsed>");
    }
    text
}

#[test]
fn check_passes() {
    let fixture = CheckFixture::new();
    let report = fixture.json(0, &[]);
    fixture.assert_json_results(
        &report,
        &[
            ("ci.locked_flag", true),
            ("ci.required_triggers", true),
            ("ci.required_workflows", true),
        ],
    );
    insta::assert_snapshot!(fixture.text(0, &[]));
}

#[test]
fn check_fails_in_stable_order() {
    let fixture = CheckFixture::new();
    fs::write(
        fixture.root.join(WORKFLOW_PATH),
        WORKFLOW.replace(" --locked", ""),
    )
    .unwrap();
    fs::write(
        fixture.root.join("README.md"),
        "# Fixture\n\nSee the [guide](docs/missing.md).\n",
    )
    .unwrap();
    let args = ["--check", "docs.readme_links", "--check", "ci.locked_flag"];
    let report = fixture.json(1, &args);
    fixture.assert_json_results(
        &report,
        &[("ci.locked_flag", false), ("docs.readme_links", false)],
    );
    assert_eq!(
        report["results"][1]["diagnostics"][0],
        "README.md:3: missing link target."
    );
    insta::assert_snapshot!(fixture.text(1, &args));
}

#[test]
fn check_reports_nonblocking_warnings_as_not_passed() {
    let fixture = CheckFixture::new();
    fs::write(
        fixture.root.join(WORKFLOW_PATH),
        WORKFLOW.replace("cargo test --locked", "echo ${{ github.ref }}"),
    )
    .unwrap();
    let args = ["--check", "ci.locked_flag"];
    let report = fixture.json(0, &args);
    let result = &report["results"][0];
    assert_eq!(result["status"], "warning");
    assert_eq!(result["passed"], false);
    assert_eq!(result["blocking"], false);
    assert_eq!(report["checks_warned"], 1);
    let text = fixture.text(0, &args);
    assert!(text.contains("警告  ci.locked_flag"), "{text}");
}

#[test]
fn check_rejects_invalid_config() {
    let fixture = CheckFixture::new();
    fs::write(
        fixture.root.join(".tracejit.toml"),
        CONFIG.replace("required_workflows", "required_workflow"),
    )
    .unwrap();
    let report = fixture.json(2, &[]);
    assert_eq!(report["status"], "error");
    assert!(
        report["error"]
            .as_str()
            .unwrap()
            .starts_with("invalid check configuration: .tracejit.toml: unknown field"),
        "{report}",
    );
    insta::assert_snapshot!(fixture.text(2, &[]));
}
