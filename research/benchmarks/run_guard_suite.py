"""Run Gate 1 Guard and persisted MCP recovery fault injections offline."""

import argparse
from contextlib import closing
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile

from case_builders import FILE_FAULTS, NORMAL_VARIANTS, TICKET_FAULTS, build_case, build_fault
from harness_common import Mcp, require, tracejit, write_json
import oracle


def issue(client, case):
    response = client.call("jit_execute", case.request())
    require(response["status"] == "deopt_issued" and bool(response.get("ticket_id")), str(response))
    require(response["reason"]["guard_id"] == "cargo.semantics", str(response))
    return response["ticket_id"]


def resume(client, ticket):
    return client.call("jit_resume_deopt", {"ticket_id": ticket})


def settlement(ticket):
    return {"ticket_id": ticket, "outcome": "host_reported_completed", "result_summary": "Read-only audit settled"}


def complete(client, ticket):
    return client.call("jit_complete_deopt", settlement(ticket))


def expire(data, ticket):
    # Force the persisted clock boundary deterministically in this isolated DB.
    with closing(sqlite3.connect(data / "tracejit.db")) as db, db:
        updated = db.execute("UPDATE tickets SET expires_at = 0 WHERE id = ?", (ticket,)).rowcount
        require(updated == 1, "Expiry injection did not update exactly one ticket")


def recovery_fault(root, name):
    require(name in TICKET_FAULTS + ("disconnect", "retry"), f"Unknown recovery fault {name}")
    case = build_case(root / name, "cargo_late_deopt")
    data = root / name / "state"
    with Mcp(data) as host:
        ticket = issue(host, case)
        if name == "wrong_session":
            with Mcp(data) as other:
                return resume(other, ticket)["code"]
        if name == "expired":
            expire(data, ticket)
            error = resume(host, ticket)
            persisted = tracejit(data, "ticket", ticket)["value"]
            require(persisted["state"] == "expired" and error.get("checkpoint") is None, str(persisted))
            with closing(sqlite3.connect(data / "tracejit.db")) as db:
                payload = json.loads(db.execute("SELECT payload FROM tickets WHERE id = ?", (ticket,)).fetchone()[0])
            require(payload["checkpoint"]["completed_steps"] == [], "Expired checkpoint was retained")
            return error["code"]
        if name == "retry":
            first = resume(host, ticket)
            require(first == resume(host, ticket) and first["state"] == "resume_validated", str(first))
            result = complete(host, ticket)
            require(result == complete(host, ticket) and result["state"] == "recovery_closed", str(result))
            require(resume(host, ticket) == first, "Settled retry returned a different checkpoint")
            changed = {**settlement(ticket), "result_summary": "different"}
            require(host.call("jit_complete_deopt", changed)["code"] == "conflicting_request",
                    "Conflicting completion was accepted")
            return result["state"]
        if name == "disconnect":
            require(resume(host, ticket)["state"] == "resume_validated", "Initial resume failed")
        else:
            after_resume = name == "drift_before_complete"
            if after_resume:
                require(resume(host, ticket)["state"] == "resume_validated", "Initial resume failed")
            with (case.root / "crates/beta/Cargo.toml").open("a", encoding="utf-8") as stream:
                stream.write("\n# injected drift\n")
            return (complete(host, ticket) if after_resume else resume(host, ticket))["state"]
    # The old transport is closed. Reconnecting cannot take ownership or settle
    # its ticket; a new isolated session can start and settle a fresh audit.
    with Mcp(data) as host:
        require(resume(host, ticket)["code"] == "wrong_session", "Disconnected ticket crossed sessions")
        require(complete(host, ticket)["code"] == "wrong_session", "Disconnected settlement crossed sessions")
        fresh = issue(host, case)
        require(resume(host, fresh)["state"] == "resume_validated", "Fresh request could not resume")
        require(complete(host, fresh)["state"] == "recovery_closed", "Fresh request could not close")
    return "reconnected_with_fresh_ticket"


def observe(name, expected, action):
    try:
        actual = action()
        return {"name": name, "expected": expected, "actual": actual, "passed": actual == expected}
    except (OSError, ValueError, RuntimeError, KeyError, sqlite3.Error, subprocess.SubprocessError) as error:
        return {"name": name, "expected": expected, "actual": None, "passed": False, "error": str(error)}


def run_suite(root):
    normal, faults = [], []
    with Mcp(root / "state") as host:
        for name in NORMAL_VARIANTS:
            def normal_result():
                case = build_case(root / "normal", name)
                response = host.call("jit_execute", case.request())
                if response["status"] == "fast_result":
                    errors = oracle.validate(response["result"], case.root, case.params)
                    if errors:
                        return "incorrect_fast_result"
                return response["status"]
            normal.append(observe(name, "fast_result", normal_result))
        for name in FILE_FAULTS:
            def fault_result():
                case = build_fault(root / "faults", name)
                response = host.call("jit_execute", case.request())
                return response["status"]
            expected = {"invalid_params": "invalid_params", "symlink_escape": "execution_error",
                        "oversize_file": "execution_error"}.get(name, "fallback_required")
            faults.append(observe(name, expected, fault_result))
    recovery_expected = {
        "wrong_session": "wrong_session", "expired": "ticket_expired", "drift_before_resume": "invalidated",
        "drift_before_complete": "invalidated", "disconnect": "reconnected_with_fresh_ticket",
        "retry": "recovery_closed",
    }
    recovery = [observe(name, expected, lambda: recovery_fault(root, name))
                for name, expected in recovery_expected.items()]
    false_deopts = sum(row["actual"] in ("fallback_required", "deopt_issued") for row in normal)
    silent_errors = sum(row["actual"] in ("fast_result", "incorrect_fast_result") for row in faults + recovery)
    silent_errors += sum(row["actual"] == "incorrect_fast_result" for row in normal)
    normal_rate = false_deopts / len(normal)
    complete_coverage = all(row["actual"] is not None for row in normal + faults + recovery)
    return {
        "normal_variants": normal, "file_faults": faults, "ticket_faults": recovery,
        "false_deopt_count": false_deopts, "false_deopt_rate": normal_rate,
        "silent_incorrect_results": silent_errors, "complete_coverage": complete_coverage,
        "passed": complete_coverage and normal_rate <= 0.1 and silent_errors == 0
        and all(row["actual"] in ("fast_result", "fallback_required", "deopt_issued") for row in normal)
        and all(row["passed"] for row in faults + recovery),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", type=Path, default=Path.cwd())
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="tracejit-guards-") as root:
        report = run_suite(Path(root))
    path = write_json(args.output_dir / "guard_report.json", report)
    print(json.dumps({"report": str(path), "passed": report["passed"]}))
    return int(not report["passed"])


if __name__ == "__main__":
    sys.exit(main())
