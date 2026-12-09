"""Compare the default Rust checks and legacy gate on the tracejit workspace."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def run_json(command, root, env=None):
    run = subprocess.run(
        command, cwd=root, env=env, capture_output=True, encoding="utf-8", timeout=60
    )
    try:
        report = json.loads(run.stdout)
    except json.JSONDecodeError as error:
        raise SystemExit(f"{command[:2]} returned no valid report: {run.stderr.strip()}") from error
    return run.returncode, report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--default-bin", required=True, type=Path)
    parser.add_argument("--experimental-bin", required=True, type=Path)
    parser.add_argument("--legacy-gate", required=True, type=Path, help="Path to tracejit-gate.py")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    legacy = [sys.executable, "-B", str(args.legacy_gate.resolve(strict=True))]
    env = {**os.environ, "TRACEJIT_BIN": str(args.experimental_bin.resolve(strict=True))}
    with tempfile.TemporaryDirectory(prefix="tracejit-gate-") as data:
        legacy.extend(["--data-dir", data])
        preflight_exit, preflight = run_json(
            [*legacy, "preflight", "--license", "GPL-3.0-only"], root, env
        )
        ci_exit, ci = run_json([*legacy, "ci"], root, env)
    check_exit, report = run_json(
        [str(args.default_bin.resolve(strict=True)), "check", "--preset", "rust-personal", "--json"],
        root,
    )
    if (
        preflight.get("preflight", {}).get("status") != "fast_result"
        or ci.get("ci", {}).get("status") != "fast_result"
        or "results" not in report
    ):
        raise SystemExit(f"Unable to compare native reports (exits {preflight_exit}/{ci_exit}/{check_exit})")

    cargo_passed = set(preflight["preflight"]["passed_checks"])
    failed_ci = [check["id"] for check in ci["ci"]["failed_checks"]]
    expected = {
        "cargo.lockfile": {"lockfile_present", "lockfile_consistency"} <= cargo_passed,
        "cargo.preflight": {
            "member_metadata", "consistent_versions", "path_dependencies", "external_dependencies"
        } <= cargo_passed,
        "license.spdx_metadata": "consistent_licenses" in cargo_passed,
        "ci.required_workflows": not any(id_.startswith("workflow:") for id_ in failed_ci),
        "ci.required_triggers": not any(id_.startswith("trigger:") for id_ in failed_ci),
    }
    actual = {check["id"]: check["passed"] for check in report["results"]}
    legacy_passed = preflight_exit == ci_exit == 0
    if actual != expected or check_exit != (0 if legacy_passed else 1):
        raise SystemExit(f"Check results differ: legacy {expected}, Rust {actual}")
    print(f"{len(actual)} checks match tracejit-gate preflight and ci.")


if __name__ == "__main__":
    main()
