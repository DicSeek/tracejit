"""Exercise all three runtime mechanisms with disposable fixtures and no network."""

import argparse
import json
from pathlib import Path
import sys
import tempfile

from baseline_b import cargo
from case_builders import CARGO, CI, build_case, build_fault
from harness_common import Mcp, require, write_json
import oracle
from run_gate2_gate3 import FIXTURE_REVIEW, evaluate_family, native_fixture, prepare_family, scan_rollouts
from run_guard_suite import complete, issue, recovery_fault, resume


def shell_fixture(path):
    path.parent.mkdir(parents=True, exist_ok=True)
    rows = [
        {"type": "user_message", "message": "Synthetic offline shell example"},
        {"type": "function_call", "call_id": "demo-shell", "name": "shell_command",
         "arguments": json.dumps({"command": "git --no-optional-locks status --porcelain"})},
        {"type": "function_call_output", "call_id": "demo-shell", "output": {"exit_code": 0}},
        {"type": "agent_message", "message": "Clean fixture."},
    ]
    path.write_text("".join(json.dumps({"payload": row}) + "\n" for row in rows), encoding="utf-8")
    return path


def demo(root):
    fixtures = root / "fixtures"
    healthy = build_case(fixtures, "cargo_healthy")
    failure = build_case(fixtures, "cargo_business_failure")
    late = build_case(fixtures, "cargo_late_deopt")
    traversal = build_fault(fixtures, "path_traversal")
    with Mcp(root / "gate1-state") as host:
        gate1 = {}
        for case in (healthy, failure):
            response = host.call("jit_execute", case.request())
            require(response["status"] == "fast_result", str(response))
            report = response["result"]
            require(report["release_ready"] is case.expected_verdict, str(report))
            require(not oracle.validate(report, case.root, case.params), "Fast result disagreed with the oracle")
            gate1[case.name] = {"status": response["status"], "release_ready": report["release_ready"]}
        ticket = issue(host, late)
        resumed = resume(host, ticket)
        checkpoint = resumed["checkpoint"]
        require(resumed["state"] == "resume_validated" and len(checkpoint["completed_steps"]) >= 3
                and checkpoint["read_bytes"] > 1024 and len(checkpoint["fingerprint"]["read_set"]) >= 2
                and resumed["remaining_goals"], "Incomplete late-deopt checkpoint")
        fallback = {"schema_version": 1, "skill_id": CARGO, **cargo(late.root, late.params, checkpoint)}
        require(not oracle.validate(fallback, late.root, late.params) and fallback["release_ready"] is False,
                "Checkpoint-assisted host report disagreed with the oracle")
        settled = complete(host, ticket)
        require(settled["state"] == "recovery_closed", str(settled))
        gate1["cargo_late_deopt"] = ["deopt_issued", resumed["state"], settled["state"]]
        response = host.call("jit_execute", traversal.request())
        require(response["status"] == traversal.expected_status, str(response))
        gate1["path_traversal"] = response["status"]
    drift = recovery_fault(root / "guard", "drift_before_resume")
    require(drift == "invalidated", drift)
    gate1["drift"] = drift

    plan = prepare_family(root / "compiler", CI, fixtures)
    cases = [build_case(fixtures, key) for key in (plan["historical"], plan["new"])]
    normalized_paths = {case.name: write_json(
        root / "captures" / f"{case.name}.json", native_fixture(root / "fixture-state", case),
    ) for case in cases}
    raw = {case.name: shell_fixture(root / "captures" / f"{case.name}.jsonl") for case in cases}
    scored, _ = scan_rollouts(root, [{"id": key, "raw": value} for key, value in raw.items()])
    require(all(row["scan_status"] == "rejected" and any("ProcessExec" in reason for reason in row["rejections"])
                for row in scored), "Shell trace was not conservatively retained and rejected")
    gate2, gate3 = {}, {}
    evaluate_family(plan, normalized_paths, raw, cases[0], FIXTURE_REVIEW, gate2, gate3)
    require(gate2["raw_rejected"] and gate2["cross_parameter_qualified"], str(gate2))
    require(gate3["passed"], str(gate3))
    return {
        "gate1": gate1,
        "gate2": {"raw_shell_scan": "rejected", "raw_shell_compile": "rejected",
                  "compile": gate2["candidate"]["status"], "approve": gate2["approval"]["value"]["status"]},
        "gate3": {"evolve": gate3["evolution"]["status"], "activate": gate3["activation"]["status"],
                  "health": gate3["quarantine"]["after"][0]["state"],
                  "tamper_rejected": gate3["tamper_rejected"],
                  "capability_expansion_rejected": gate3["capability_expansion_rejected"]},
        "source": "offline fixtures",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="tracejit-demo-") as root:
        result = demo(Path(root))
    print(json.dumps(result, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
