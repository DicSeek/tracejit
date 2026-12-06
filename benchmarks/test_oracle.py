import json
import pathlib
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import oracle  # noqa: E402


REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent


def _run_tracejit(skill: str, workspace_root: pathlib.Path, params: dict) -> dict:
    with tempfile.TemporaryDirectory(prefix="tracejit-oracle-") as data_dir:
        proc = subprocess.run(
            [
                "cargo",
                "run",
                "--quiet",
                "--bin",
                "tracejit",
                "--",
                "--data-dir",
                data_dir,
                "run",
                "--skill",
                skill,
                "--workspace-root",
                str(workspace_root),
                "--params",
                json.dumps(params),
            ],
            cwd=REPO_ROOT,
            capture_output=True,
            encoding="utf-8",
            check=True,
        )
    envelope = json.loads(proc.stdout)
    assert envelope["status"] == "fast_result", envelope
    return envelope["result"]


def _init_git_repo(root: pathlib.Path) -> None:
    subprocess.run(["git", "init", "-q"], cwd=root, check=True)
    subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
    subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)
    subprocess.run(["git", "add", "."], cwd=root, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=root, check=True)


def _create_temp_cargo_and_ci_repo(root: pathlib.Path) -> None:
    (root / "crates" / "alpha" / "src").mkdir(parents=True)
    (root / "crates" / "beta" / "src").mkdir(parents=True)
    (root / ".github" / "workflows").mkdir(parents=True)

    (root / "Cargo.toml").write_text(
        '[workspace]\nmembers = ["crates/*"]\n\n[workspace.package]\nversion = "0.2.0"\nlicense = "MIT"\n',
        encoding="utf-8",
    )
    (root / "crates" / "alpha" / "Cargo.toml").write_text(
        '[package]\nname = "alpha"\nversion.workspace = true\nlicense.workspace = true\n',
        encoding="utf-8",
    )
    (root / "crates" / "alpha" / "src" / "lib.rs").write_text("", encoding="utf-8")
    (root / "crates" / "beta" / "Cargo.toml").write_text(
        '[package]\nname = "beta"\nversion.workspace = true\nlicense.workspace = true\n',
        encoding="utf-8",
    )
    (root / "crates" / "beta" / "src" / "lib.rs").write_text("", encoding="utf-8")
    (root / "Cargo.lock").write_text(
        'version = 3\n\n[[package]]\nname = "alpha"\nversion = "0.2.0"\n\n[[package]]\nname = "beta"\nversion = "0.2.0"\n',
        encoding="utf-8",
    )
    (root / ".github" / "workflows" / "ci.yml").write_text(
        "name: ci\non: [push, pull_request]\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: cargo test\n",
        encoding="utf-8",
    )
    _init_git_repo(root)


class GroundTruthOracleTests(unittest.TestCase):
    def test_current_repo_ci_and_cargo_pass_ground_truth(self):
        ci_params = json.loads((REPO_ROOT / "benchmarks" / "fixtures" / "ci-params.json").read_text(encoding="utf-8"))
        ci_report = _run_tracejit("repo_ci_compliance", REPO_ROOT, ci_params)
        errors = oracle.validate(ci_report, workspace_root=REPO_ROOT, params=ci_params)
        self.assertEqual(errors, [])

        cargo_params = json.loads((REPO_ROOT / "benchmarks" / "fixtures" / "cargo-params.json").read_text(encoding="utf-8"))
        cargo_report = _run_tracejit("rust_workspace_preflight", REPO_ROOT, cargo_params)
        errors = oracle.validate(cargo_report, workspace_root=REPO_ROOT, params=cargo_params)
        self.assertEqual(errors, [])

    def test_temp_repo_passes_ground_truth_and_cli_invocation(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp).resolve()
            _create_temp_cargo_and_ci_repo(root)
            cargo_params = {"require_lockfile": True, "expected_license": "MIT"}
            cargo_report = _run_tracejit("rust_workspace_preflight", root, cargo_params)
            self.assertTrue(cargo_report["release_ready"])
            self.assertEqual(oracle.validate(cargo_report, workspace_root=root, params=cargo_params), [])

            ci_params = {
                "required_workflows": ["ci.yml"],
                "required_triggers": ["push", "pull_request"],
                "rules": [{"id": "test_command", "file": ".github/workflows/ci.yml", "contains": ["cargo test"]}],
            }
            ci_report = _run_tracejit("repo_ci_compliance", root, ci_params)
            self.assertTrue(ci_report["compliant"])

            report_file = root / "ci_report.json"
            params_file = root / "ci_params.json"
            report_file.write_text(json.dumps(ci_report), encoding="utf-8")
            params_file.write_text(json.dumps(ci_params), encoding="utf-8")
            proc = subprocess.run(
                [
                    sys.executable,
                    str(REPO_ROOT / "benchmarks" / "oracle.py"),
                    str(report_file),
                    "--workspace-root",
                    str(root),
                    "--params",
                    str(params_file),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
            self.assertTrue(json.loads(proc.stdout)["oracle_validated"])

    def test_rejects_self_consistent_but_false_release_ready(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp).resolve()
            _create_temp_cargo_and_ci_repo(root)
            (root / "Cargo.lock").unlink()
            cargo_params = {"require_lockfile": True}
            real_report = _run_tracejit("rust_workspace_preflight", root, cargo_params)
            self.assertFalse(real_report["release_ready"])

            tampered = json.loads(json.dumps(real_report))
            for chk in tampered["checks"]:
                chk["status"] = "pass"
            tampered["release_ready"] = True

            self.assertEqual(oracle.validate(tampered), [])
            errors = oracle.validate(tampered, workspace_root=root, params=cargo_params)
            self.assertTrue(any("lockfile_present" in e for e in errors), errors)
            self.assertTrue(any("clean_worktree" in e for e in errors), errors)
            self.assertTrue(any("release_ready" in e for e in errors), errors)

    def test_rejects_omitted_or_fabricated_workspace_members(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp).resolve()
            _create_temp_cargo_and_ci_repo(root)
            cargo_params = {"require_lockfile": True}
            real_report = _run_tracejit("rust_workspace_preflight", root, cargo_params)

            dropped = json.loads(json.dumps(real_report))
            dropped["members"] = dropped["members"][:1]
            dropped["workspace"]["member_count"] = 1
            errors = oracle.validate(dropped, workspace_root=root, params=cargo_params)
            self.assertTrue(any("members mismatch" in e for e in errors), errors)

            fabricated = json.loads(json.dumps(real_report))
            fabricated["members"].append({
                "name": "ghost",
                "path": "crates/ghost",
                "manifest": "crates/ghost/Cargo.toml",
                "version": "0.2.0",
                "license": "MIT",
            })
            fabricated["workspace"]["member_count"] = 3
            errors = oracle.validate(fabricated, workspace_root=root, params=cargo_params)
            self.assertTrue(any("members mismatch" in e for e in errors), errors)

    def test_rejects_self_consistent_but_false_ci_compliance_and_workflow_tampering(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp).resolve()
            _create_temp_cargo_and_ci_repo(root)
            ci_params = {
                "required_workflows": ["ci.yml", "release.yml"],
                "required_triggers": ["push", "workflow_dispatch"],
                "rules": [{"id": "clippy", "file": ".github/workflows/ci.yml", "contains": ["cargo clippy"]}],
            }
            real_report = _run_tracejit("repo_ci_compliance", root, ci_params)
            self.assertFalse(real_report["compliant"])

            tampered = json.loads(json.dumps(real_report))
            for chk in tampered["checks"]:
                chk["status"] = "pass"
            tampered["compliant"] = True
            self.assertEqual(oracle.validate(tampered), [])
            errors = oracle.validate(tampered, workspace_root=root, params=ci_params)
            self.assertTrue(any("workflow:release.yml" in e for e in errors), errors)
            self.assertTrue(any("rule:clippy" in e for e in errors), errors)
            self.assertTrue(any("compliant" in e for e in errors), errors)

            wf_tampered = json.loads(json.dumps(real_report))
            wf_tampered["workflows"].append({"path": ".github/workflows/release.yml", "triggers": ["push"]})
            wf_tampered["workflow_count"] = 2
            self.assertEqual(oracle.validate(wf_tampered), [])
            errors = oracle.validate(wf_tampered, workspace_root=root, params=ci_params)
            self.assertTrue(any("workflow_count" in e for e in errors), errors)

            bad_file = root / "bad.json"
            params_file = root / "params.json"
            bad_file.write_text(json.dumps(tampered), encoding="utf-8")
            params_file.write_text(json.dumps(ci_params), encoding="utf-8")
            proc = subprocess.run(
                [
                    sys.executable,
                    str(REPO_ROOT / "benchmarks" / "oracle.py"),
                    str(bad_file),
                    "--workspace-root",
                    str(root),
                    "--params",
                    str(params_file),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(proc.returncode, 0)
            self.assertFalse(json.loads(proc.stdout)["oracle_validated"])


if __name__ == "__main__":
    unittest.main()
