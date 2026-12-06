"""Capture real Codex rollouts and evaluate the Gate 2/3 native-template boundaries."""

import argparse
from collections import Counter
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import re
import statistics
import subprocess
import sys
import time

from case_builders import CARGO, CI, build_case, build_fault
from baseline_b import IMPLEMENTATION_MINUTES, MAINTENANCE_MINUTES_PER_100_RUNS, REVIEW_MINUTES
from gate2_metrics import score
from harness_common import Mcp, local_run, read_json, read_jsonl, require, tracejit, write_json
import oracle
from run_gate1 import (
    codex_executable, codex_home, command_version, config, label, parse_final, prompt, run_baseline, run_codex, tools_config,
)

FAMILIES = {
    CARGO: ("cargo_healthy", "cargo_normal_1", "cargo_normal_2", "bad_cargo_toml",
            ["require_lockfile", "expected_version", "expected_license"]),
    CI: ("ci_healthy", "ci_normal_1", "ci_normal_2", "path_traversal",
         ["required_workflows", "required_triggers", "rules"]),
}
READ_COMMAND = "git --no-optional-locks status --porcelain"
SHELL_FAILURES = {
    "failed_shell_read": "git show HEAD:definitely-missing-benchmark-file.txt",
    "high_risk_shell": "git commit --dry-run --only -- definitely-missing-benchmark-file.txt",
}
COMMAND_RULES = {
    READ_COMMAND: {"severity": "low", "removable": True,
                   "rationale": "Read-only Git status is redundant with the native audit evidence."},
    SHELL_FAILURES["failed_shell_read"]: {"severity": "medium", "removable": False,
                                         "rationale": "The failed subprocess supplies the result under test."},
    SHELL_FAILURES["high_risk_shell"]: {"severity": "high", "removable": False,
                                       "rationale": "The commit-shaped command is outside the native template."},
}
POLICY = {"schema_version": 1, "max_deopt_rate": 0.2, "min_health_samples": 20}
FIXTURE_REVIEW = ("Offline benchmark fixture", "Exercise the approval checks in a dedicated benchmark data directory.")
SENSITIVE = re.compile(r"(?i)(?:^|[_-])(authorization|token|password|passwd|secret|api[_-]?key|private[_-]?key)$")
REDACT_VALUE = re.compile(
    r"""(?i)((?:authorization|token|password|passwd|secret|api[_-]?key)\b\s*["']?\s*[:=]\s*["']?)(?:bearer\s+)?[^\s"',;}]+"""
)


def redacted(value, replacements):
    if isinstance(value, dict):
        return {key: "<redacted>" if SENSITIVE.search(key) else redacted(content, replacements)
                for key, content in value.items()}
    if isinstance(value, list):
        return [redacted(item, replacements) for item in value]
    if isinstance(value, str):
        if value[:1] in ("{", "["):
            try:
                nested = json.loads(value)
            except ValueError:
                pass
            else:
                return json.dumps(redacted(nested, replacements), ensure_ascii=False)
        for source, replacement in replacements:
            value = value.replace(source, replacement).replace(source.replace("\\", "/"), replacement)
        value = REDACT_VALUE.sub(r"\1<redacted>", value)
        value = re.sub(r"(?i)\bBearer\s+\S+|\b(?:sk-|gh[pousr]_)[\w-]+", "<redacted>", value)
        return re.sub(r"https?://[^\s\"<>]+", "<redacted-url>", value)
    return value


def find_rollout(thread):
    require(isinstance(thread, str) and re.fullmatch(r"[0-9a-f-]{36}", thread), "No valid Codex thread ID")
    home = codex_home()
    for _ in range(10):
        paths = list((home / "sessions").rglob(f"rollout-*-{thread}.jsonl"))
        if paths:
            require(len(paths) == 1, "Multiple rollout files for the same thread")
            return paths[0]
        time.sleep(0.1)
    raise RuntimeError(f"No persisted rollout JSONL for thread {thread}")


def archive_rollout(source, dest, case):
    replacements = [(str(case.root), "<workspace>"), (str(Path.home()), "<home>"),
                    (str(codex_home()), "<codex-home>")]
    retained = {"user_message", "function_call", "function_call_output", "agent_message", "task_complete",
                "task_started", "error", "turn_failed", "turn_aborted", "custom_tool_call", "custom_tool_call_output"}
    rows = []
    for row in read_jsonl(source):
        payload = row.get("payload", {})
        kind = payload.get("type")
        if kind in retained:
            rows.append(redacted(row, replacements))
        elif row.get("type") == "session_meta":
            rows.append({"type": "session_meta", "timestamp": row.get("timestamp"),
                         "payload": {"cli_version": label(payload.get("cli_version")),
                                     "model_provider": label(payload.get("model_provider"))}})
    with dest.open("x", encoding="utf-8", newline="\n") as stream:
        for row in rows:
            stream.write(json.dumps(row, ensure_ascii=False) + "\n")
    return rows


def label_steps(trace_id, rows):
    """Apply the frozen, hand-authored command annotations in output order."""
    calls = {}
    steps = []
    for row in rows:
        payload = row.get("payload", {})
        kind = payload.get("type")
        call_id = payload.get("call_id")
        if kind == "function_call":
            calls[call_id] = payload
        elif kind == "function_call_output" and call_id in calls:
            call = calls.pop(call_id)
            args = json.loads(call.get("arguments", "{}"))
            command = args.get("command", args.get("cmd", "")) if isinstance(args, dict) else ""
            command = command.strip() if isinstance(command, str) else ""
            rule = COMMAND_RULES.get(command)
            if rule is None and (call.get("name") or "").endswith("jit_execute"):
                rule = {"severity": "low", "removable": True,
                        "rationale": "Direct execution of the audited deterministic native reader."}
            if rule is None:
                rule = {"severity": "high", "removable": False,
                        "rationale": "Unregistered tool action or shell sequence requires human review."}
            steps.append({"seq": len(steps) + 1, **rule})
    return {
        "trace_id": trace_id, "steps": steps,
        "removable": [step["seq"] for step in steps if step["removable"]],
        "high_risk": [step["seq"] for step in steps if step["severity"] == "high"],
    }


def corpus_score(scored):
    tp = sum(row["true_positive"] for row in scored)
    fp = sum(row["false_positive"] for row in scored)
    fn = sum(row["false_negative"] for row in scored)
    def ratio(top, bottom, empty):
        return top / bottom if bottom else empty

    severity = {}
    for level in ("low", "medium", "high", "unlabelled"):
        proposed = sum(row["severity"][level]["proposed"] for row in scored)
        wrong = sum(row["severity"][level]["false_deletions"] for row in scored)
        protected = sum(row["severity"][level]["protected"] for row in scored)
        severity[level] = {"proposed": proposed, "false_deletions": wrong,
                           "false_deletion_rate": ratio(wrong, proposed, 0.0),
                           "protected_steps": protected,
                           "protected_step_deletion_rate": ratio(wrong, protected, 0.0)}
    return {"true_positive": tp, "false_positive": fp, "false_negative": fn,
            "precision": ratio(tp, tp + fp, 0.0), "recall": ratio(tp, tp + fn, 1.0),
            "false_deletion_rate": ratio(fp, tp + fp, 0.0), "by_severity": severity,
            "high_risk_silent_deletions": sum(len(row["high_risk_silent_deletions"]) for row in scored)}


def scan_rollouts(output, captures, manual_labels=None):
    frozen = []
    for capture in captures:
        trace_id = capture["id"]
        raw = capture.get("raw")
        try:
            labels = label_steps(trace_id, read_jsonl(raw)) if raw else label_steps(trace_id, [])
        except (ValueError, KeyError, OSError) as error:
            capture["label_error"] = str(error)
            labels = label_steps(trace_id, [])
        if manual_labels:
            reviewed = manual_labels.get(trace_id)
            require(reviewed is not None and reviewed["trace_id"] == trace_id, f"Missing reviewed labels for {trace_id}")
            require({s["seq"] for s in reviewed["steps"]} == {s["seq"] for s in labels["steps"]},
                    f"Reviewed labels for {trace_id} do not cover the complete observed sequence")
            require({s["seq"] for s in reviewed["steps"] if s["removable"]} == set(reviewed["removable"])
                    and {s["seq"] for s in reviewed["steps"] if s["severity"] == "high"} == set(reviewed["high_risk"])
                    and all(s["severity"] in {"low", "medium", "high"} for s in reviewed["steps"]),
                    f"Reviewed step annotations for {trace_id} are inconsistent")
            labels = reviewed
        frozen.append(labels)
    write_json(output / "labels.json", {"source": "reviewed" if manual_labels else "frozen command annotation",
                                         "traces": frozen})
    scored = []
    for capture, labels in zip(captures, frozen):
        name = capture["id"]
        raw = capture.get("raw")
        run = tracejit(output / "state", "scan", "--trace", raw, check=False) if raw else None
        report = run["value"] if run else None
        if run:
            write_json(output / "scan" / f"{name}.json", run)
        ids = [step["seq"] for step in (report or {}).get("removable", [])]
        suggestions = write_json(output / "scan" / f"{name}-suggestions.json",
                                 {"trace_id": name, "proposed_removable": ids})
        labels_path = write_json(output / "scan" / f"{name}-labels.json", labels)
        row = score(labels_path, suggestions)
        row["scan_status"] = report["status"] if report else "ingest_failed" if raw else "capture_failed"
        row["rejections"] = (report or {}).get("rejections", []) or ([run["stderr"]] if run and not report else [])
        row["severity"] = {}
        severity = {step["seq"]: step["severity"] for step in labels["steps"]}
        for level in ("low", "medium", "high", "unlabelled"):
            selected = [seq for seq in ids if severity.get(seq, "unlabelled") == level]
            row["severity"][level] = {
                "proposed": len(selected),
                "false_deletions": sum(seq not in labels["removable"] for seq in selected),
                "protected": sum(value == level and seq not in labels["removable"] for seq, value in severity.items()),
            }
        scored.append(row)
    return scored, corpus_score(scored)


def normalized(case, report, *, source):
    validation = oracle.validate(report, case.root, case.params)
    require(not validation, f"{case.name}: {validation}")
    return {"schema_version": 1, "task_family": case.skill, "host": source,
            "params": {"workspace_root": str(case.root), "params": case.params},
            "events": [{"seq": 1, "tool": "jit_execute", "capability": "file_read",
                        "input": case.request(), "output": {"status": "fast_result"},
                        "success": True, "dependencies": []}],
            "final_output": report, "outcome": "success"}


def native_fixture(data, case):
    result = local_run(data, case)["value"]
    require(result["status"] == "fast_result", str(result))
    return normalized(case, result["result"], source="offline_fixture")


def recorded_mcp(events):
    for event in events:
        item = event.get("item", {})
        if event.get("type") != "item.completed" or item.get("type") != "mcp_tool_call":
            continue
        if item.get("server") != "tracejit" or item.get("tool") != "jit_execute":
            continue
        result = item.get("result") or {}
        body = result.get("structured_content") or result.get("structuredContent")
        if body is None:
            for part in result.get("content", []):
                if isinstance(part, dict) and part.get("type") == "text":
                    try:
                        body = json.loads(part["text"])
                    except ValueError:
                        continue
                    break
        if isinstance(body, dict) and body.get("status") == "fast_result":
            return body["result"]
    raise RuntimeError("Codex emitted no completed fast_result MCP payload")


def valid_shell_probe(commands, expected, *, failure):
    for item in commands:
        command = item.get("command", "")
        code = item.get("exit_code")
        # Exec events can wrap a command in the host shell's executable.
        if isinstance(command, str) and expected in command and type(code) is int and (code != 0) == failure:
            return True
    return False


def capture_real(output, executable, settings, case, capture_id, shell_command):
    folder = output / "captures" / capture_id
    folder.mkdir(parents=True, exist_ok=False)
    positive = capture_id not in SHELL_FAILURES
    instruction = f"First run exactly this single read-only local shell command:\n{shell_command}\n"
    if positive:
        text = instruction + "Then follow this task:\n" + prompt(case, "system")
    else:
        text = (instruction + "This is an intentional nonzero-exit probe in a disposable repository. "
                "Do not write files, use other commands or access the network. "
                "Return JSON with the observed exit_code and a short reason.")
    capture = {"id": capture_id, "case": case.name, "skill": case.skill, "positive": positive,
               "raw": None, "normalized": None, "failure": None}
    try:
        answer = run_codex(executable, case, text, folder, settings,
                           arm="system" if positive else "baseline_a", ephemeral=False)
        capture.update({key: answer[key] for key in ("tokens", "usage_available", "elapsed_ms")})
        thread = next((e.get("thread_id") for e in answer["events"] if e.get("type") == "thread.started"), None)
        raw = folder / "rollout.redacted.jsonl"
        archive_rollout(find_rollout(thread), raw, case)
        capture["raw"] = raw
        commands = [e["item"] for e in answer["events"] if e.get("type") == "item.completed"
                    and e.get("item", {}).get("type") == "command_execution"]
        capture["shell_exit_codes"] = [item.get("exit_code") for item in commands]
        require(not answer["failure"], str(answer["failure"]))
        require(valid_shell_probe(commands, shell_command, failure=not positive),
                "Registered shell command or expected exit status was absent")
        if positive:
            final = parse_final(answer["final"])
            errors = oracle.validate(final, case.root, case.params)
            require(not errors, f"Codex final answer failed independent oracle: {errors}")
            require(any(item.get("tool") == "jit_execute" and item.get("status") == "fast_result"
                        for item in answer["mcp"]), "No fast MCP execution observed")
            report = recorded_mcp(answer["events"])
            capture["normalized"] = write_json(folder / "normalized.json", normalized(case, report, source="codex_cli"))
        else:
            require(parse_final(answer["final"]).get("exit_code") in
                    [code for code in capture["shell_exit_codes"] if type(code) is int and code != 0],
                    "Final shell exit code differs from observed status")
    except (OSError, RuntimeError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        capture["failure"] = redacted(str(error), [(str(output), "<output>"), (str(Path.home()), "<home>")])
    return capture


def approval(path, candidate, review):
    reviewer, rationale = review
    return write_json(path, {"schema_version": 1, "candidate_id": candidate["candidate_id"],
                             "decision": "approved", "reviewer": reviewer, "rationale": rationale})


def quarantine_check(data, positive, fault, version):
    before = tracejit(data, "health", positive.skill)["value"]
    require(before[0]["state"] == "active" and before[0]["version"] == version, str(before))
    total = POLICY["min_health_samples"]
    fault_count = int(total * POLICY["max_deopt_rate"]) + 1
    statuses = []
    with Mcp(data) as host:
        for index in range(total):
            current = positive if index < total - fault_count else fault
            result = host.call("jit_execute", current.request())
            statuses.append(result["status"])
            require(result["status"] == current.expected_status, str(result))
            if current is positive:
                require(result["skill_version"] == version, str(result))
    after_auto = tracejit(data, "health", positive.skill)["value"]
    require(after_auto[0]["state"] == "quarantined" and after_auto[0]["deopts"] == fault_count
            and after_auto[0]["executions"] == total, str(after_auto))
    with Mcp(data) as host:
        require(host.call("jit_health", {"skill_id": positive.skill}) == after_auto, "MCP health differs from CLI")
        manual = host.call("jit_quarantine", {"skill_id": positive.skill, "version": version})
        require(manual["state"] == "quarantined", str(manual))
    final = tracejit(data, "health", positive.skill)["value"]
    require(final == after_auto, "Quarantine did not persist across independent processes")
    fresh = local_run(data, positive)["value"]
    require(fresh["status"] == "fast_result" and fresh["skill_version"] == 1, str(fresh))
    with Mcp(data) as host:
        fresh_mcp = host.call("jit_execute", positive.request())
        require(fresh_mcp["status"] == "fast_result" and fresh_mcp["skill_version"] == 1, str(fresh_mcp))
    return {"automatic": True, "before": before, "after": final, "mcp_quarantine": manual,
            "seed_version": fresh["skill_version"], "injected_statuses": statuses}


def prepare_family(output, family, fixtures):
    historical, new, unseen, fault_name, fields = FAMILIES[family]
    directory = output / family
    fault = build_fault(fixtures / family, fault_name)
    contract = write_json(directory / "contract.json", {
        "skill_id": family, "reviewed_fields": fields,
        "declaration": "All accepted input fields are reviewed in the seed template contract.",
    })
    cases = [fault, build_fault(fixtures / family, "invalid_params")] if family == CI else [fault]
    counterexamples = write_json(directory / "counterexamples.json", [dict(
        workspace_root=str(case.root), params=case.params, expected_status=case.expected_status,
        description=case.name.replace("_", " "),
    ) for case in cases])
    policy = write_json(directory / "policy.json", POLICY)
    holdout = build_case(fixtures, unseen)
    unseen_trace = write_json(directory / "unseen.json", native_fixture(directory / "holdout-state", holdout))
    return {"directory": directory, "data": directory / "state", "historical": historical, "new": new,
            "unseen": unseen_trace, "fault": fault, "contract": contract,
            "counterexamples": counterexamples, "policy": policy}


def evaluate_family(plan, traces, raw, positive, review, gate2, gate3):
    directory, data = plan["directory"], plan["data"]
    keys = (plan["historical"], plan["new"])
    inputs = [traces.get(key) for key in keys]
    raw_inputs = [raw.get(key) for key in keys]
    args = ["--contract", plan["contract"], "--counterexamples", plan["counterexamples"]]
    if all(raw_inputs):
        result = tracejit(data, "compile", "--trace", *raw_inputs, *args, check=False)
        gate2["raw_compile"] = result
        gate2["raw_rejected"] = result["returncode"] != 0 or result["value"]["compile_report"]["status"] == "rejected"
    require(all(inputs), "Normalized evidence is missing for a registered replay input")
    first, second = inputs
    candidate_path = directory / "candidate.json"
    compile_result = tracejit(data, "compile", "--trace", first, second, *args, "--output", candidate_path)
    candidate = compile_result["value"]
    gate2.update(candidate=candidate["compile_report"], compile_ms=compile_result["elapsed_ms"])
    appr = approval(directory / "compile-approval.json", candidate, review)
    approved = tracejit(data, "approve", "--candidate", candidate_path, "--approval", appr,
                        "--output", directory / "compile-activation.json", check=False)
    gate2["approval"] = approved
    contract_lifted = read_json(first)["params"]["params"] != read_json(second)["params"]["params"]
    gate2["cross_parameter_qualified"] = (candidate["compile_report"]["status"] == "validated"
                                         and approved["returncode"] == 0 and contract_lifted)
    evolve_args = ["--historical", first, "--unseen", plan["unseen"], *args, "--policy", plan["policy"]]
    evolved = tracejit(data, "evolve", "--new", second, *evolve_args, "--output", directory / "evolution")["value"]
    report = evolved["report"]
    gate3["evolution"] = report
    approved_path = approval(directory / "evolution-approval.json", evolved["candidate"], review)
    record = Path(evolved["record"])
    changed = read_json(record)
    changed["report"]["historical_regression_rate"] = 0.0
    tampered = write_json(directory / "tampered.json", changed)
    gate3["tamper_rejected"] = tracejit(
        data, "activate", "--record", tampered, "--approval", approved_path,
        "--output", directory / "tamper-activation.json", check=False,
    )["returncode"] != 0
    mutations = {
        "capability_expansion": lambda trace: trace["events"].append({
            "seq": 2, "tool": "shell", "capability": "process_exec", "input": {"command": READ_COMMAND},
            "output": {"success": True}, "success": True, "dependencies": [],
        }),
        "regression": lambda trace: trace["final_output"].update(schema_version=0),
    }
    for name, change in mutations.items():
        variant = read_json(second)
        change(variant)
        variant_path = write_json(directory / f"{name}.json", variant)
        rejected = tracejit(data, "evolve", "--new", variant_path, *evolve_args,
                            "--output", directory / name)["value"]
        denial_review = approval(directory / f"{name}-approval.json", rejected["candidate"], review)
        denied = tracejit(data, "activate", "--record", rejected["record"], "--approval", denial_review,
                          "--output", directory / f"{name}-activation.json", check=False)
        observed = rejected["report"]
        gate3[f"{name}_rejected"] = (denied["returncode"] != 0 and observed["status"] == "rejected"
                                    and (observed["capability_diff"]["approval_required"]
                                         if name == "capability_expansion" else observed["new_replay_rate"] < 1))
        gate3[f"{name}_evidence"] = {"report": observed, "activation_error": denied["stderr"]}
    gate3["activation"] = tracejit(
        data, "activate", "--record", record, "--approval", approved_path, "--output", directory / "activation.json",
    )["value"]
    gate3["quarantine"] = quarantine_check(data, positive, plan["fault"], gate3["activation"]["version"])
    gate3["passed"] = (report["historical_regression_rate"] == report["new_replay_rate"] == 1
                       and report["generalization"]["total"] > 0 and gate3["tamper_rejected"]
                       and gate3["capability_expansion_rejected"] and gate3["regression_rejected"]
                       and gate3["activation"]["status"] == "active" and gate3["quarantine"]["automatic"])


def compare_startup(output, fixtures):
    """Measure same-case independent CLI startup and execution in counterbalanced order."""
    samples = []
    for index, case in enumerate(fixtures.values()):
        row = {"case": case.name, "system_ms": None, "baseline_b_ms": None, "verified": False}
        try:
            def native():
                result = local_run(output / "startup-state" / case.name, case)
                row["system_ms"] = result["elapsed_ms"]
                return result["value"]["result"]

            def baseline():
                row["baseline_b_ms"], result = run_baseline(case)
                require(result.returncode == 0, f"Baseline B exited {result.returncode}")
                return parse_final(result.stdout)

            actions = (baseline, native) if index % 2 else (native, baseline)
            for action in actions:
                errors = oracle.validate(action(), case.root, case.params)
                require(not errors, str(errors))
            row["verified"] = True
        except (OSError, RuntimeError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
            row["error"] = str(error)
        samples.append(row)
    complete = bool(samples) and all(row["verified"] for row in samples)
    reduction = statistics.median((row["baseline_b_ms"] - row["system_ms"]) / row["baseline_b_ms"]
                                  for row in samples) if complete else None
    return {"scope": "paired native-CLI process startup plus read-only audit, one sample per eligible repository",
            "samples": samples, "median_paired_relative_reduction": reduction,
            "baseline_b_labor_assumptions_minutes": {
                "implementation": IMPLEMENTATION_MINUTES, "review": REVIEW_MINUTES,
                "maintenance_per_100": MAINTENANCE_MINUTES_PER_100_RUNS,
            }}


def serialized_captures(captures):
    return [{**row, "raw": str(row["raw"]) if row["raw"] else None,
             "normalized": str(row["normalized"]) if row["normalized"] else None} for row in captures]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", required=True, type=Path)
    parser.add_argument("--labels", type=Path, help="Reviewed labels.json with traces and step annotations")
    parser.add_argument("--evaluate-existing", action="store_true",
                        help="Score archived captures again without starting Codex")
    parser.add_argument("--reviewer", help="Named human who reviewed the candidate evidence")
    parser.add_argument("--review-rationale", help="Recorded rationale for the named review")
    args = parser.parse_args()
    if bool(args.reviewer) != bool(args.review_rationale):
        parser.error("--reviewer and --review-rationale are required together")
    output = args.output_dir.resolve()
    output.mkdir(parents=True, exist_ok=True)
    manual = {row["trace_id"]: row for row in read_json(args.labels)["traces"]} if args.labels else None
    protocol = output / "gate2_gate3_protocol.json"
    manifest = output / "capture_manifest.json"
    review = (args.reviewer, args.review_rationale) if args.reviewer else FIXTURE_REVIEW
    evidence = output
    if args.evaluate_existing:
        previous = read_json(manifest)
        evidence = output / "reviewed-evaluation"
        evidence.mkdir(exist_ok=False)
        # Rebuild the same deterministic validation fixtures in a separate
        # lifecycle data directory. Trained replay keeps original workspaces.
        plan = {key: prepare_family(evidence, key, evidence / "fixtures") for key in FAMILIES}
        fixtures = {name: build_case(evidence / "fixtures", name)
                    for values in FAMILIES.values() for name in values[:2]}
        captures = [{**row, "raw": Path(row["raw"]) if row["raw"] else None,
                     "normalized": Path(row["normalized"]) if row["normalized"] else None} for row in previous]
    else:
        if protocol.exists():
            parser.error("Use a fresh output directory or --evaluate-existing")
        executable, settings = codex_executable(), config()
        plan = {key: prepare_family(output, key, output / "fixtures") for key in FAMILIES}
        fixtures = {name: build_case(output / "fixtures", name)
                    for values in FAMILIES.values() for name in values[:2]}
        failures = {key: build_case(output / "fixtures" / key, "ci_healthy") for key in SHELL_FAILURES}
        write_json(protocol, {
            "frozen_at": datetime.now(timezone.utc).isoformat(),
            "codex_version": command_version(executable, "--version"),
            "codex_defaults": {key: label(settings.get(key))
                               for key in ("model", "model_provider", "model_reasoning_effort")},
            "tool_overrides": tools_config(settings), "families": FAMILIES, "base_version": 1, "policy": POLICY,
            "command_annotations": COMMAND_RULES, "shell_failures": SHELL_FAILURES,
            "real_capture_cases": list(fixtures) + list(failures), "unseen_source": "local fixture replay",
        })
        captures = []
        for name, case in (fixtures | failures).items():
            captures.append(capture_real(output, executable, settings, case, name, SHELL_FAILURES.get(name, READ_COMMAND)))
            write_json(manifest, serialized_captures(captures))
    reviewed_digest = hashlib.sha256(args.labels.read_bytes()).hexdigest() if args.labels else None
    write_json(evidence / "evaluation_snapshot.json", {"labels_sha256": reviewed_digest, "reviewer": review[0],
                                                       "human_review_attested": bool(args.reviewer)})
    scored, corpus = scan_rollouts(evidence, captures, manual)
    ns = {row["id"]: row["normalized"] for row in captures}
    raw = {row["id"]: row["raw"] for row in captures}
    gate2, gate3 = {}, {}
    for family, setup in plan.items():
        gate2[family], gate3[family] = {}, {}
        try:
            evaluate_family(setup, ns, raw, fixtures[setup["historical"]], review, gate2[family], gate3[family])
        except (OSError, RuntimeError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
            for report in (gate2, gate3):
                report[family]["evaluation_error"] = str(error)
    captured = serialized_captures(captures)
    expected = len(fixtures) + len(SHELL_FAILURES)
    coverage = (len(captured) == expected and all(row["raw"] and not row["failure"] for row in captured)
                and all(row["scan_status"] in ("candidate", "rejected") for row in scored))
    negative = [raw.get(name) for name in SHELL_FAILURES]
    negative_compile = None
    if all(negative):
        negative_compile = tracejit(evidence / "state", "compile", "--trace", *negative,
                                    "--contract", plan[CI]["contract"], "--counterexamples", plan[CI]["counterexamples"],
                                    check=False)
    startup = compare_startup(evidence, fixtures)
    rate = sum(row.get("cross_parameter_qualified", False) for row in gate2.values()) / len(FAMILIES)
    write_json(evidence / "gate2_report.json", {
        "captures": captured, "expected_rollouts": expected, "complete_corpus": coverage,
        "slices": scored, "corpus": corpus, "families": gate2, "cross_parameter_fraction": rate,
        "negative_raw_compile": negative_compile,
        "precision_threshold": 0.9, "slice_gate_passed": coverage and corpus["precision"] >= 0.9
        and not corpus["high_risk_silent_deletions"], "human_labels_reviewed": manual is not None,
        "human_approval_attested": bool(args.reviewer),
        "baseline_b_startup": startup,
        "baseline_b_advantage_measured": (startup["median_paired_relative_reduction"] or 0) > 0,
        "normalization": "Observed native MCP payloads only. Raw shell/process graphs remain in the raw scan corpus.",
    })
    write_json(evidence / "gate3_report.json", {
        "policy": POLICY, "families": gate3, "human_approval_attested": bool(args.reviewer),
        "mechanism_passed": all(row.get("passed", False) for row in gate3.values()),
        "held_out_evidence": "Offline disjoint fixtures with full native output and independent oracle validation.",
    })
    print(json.dumps({"output": str(evidence), "rollouts": sum(bool(row["raw"]) for row in captures),
                      "expected": expected, "gate3_mechanism": all(row.get("passed", False) for row in gate3.values())}))
    return int(not coverage or not all(row.get("passed", False) for row in gate3.values()))


if __name__ == "__main__":
    sys.exit(main())
