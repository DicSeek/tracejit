"""Run the frozen Gate 1 matrix with native Codex and an isolated tracejit MCP."""

import argparse
from concurrent.futures import ThreadPoolExecutor, as_completed
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import re
import shutil
import subprocess
import sys
import time
import tomllib

from case_builders import CARGO, CI, FIXED_CASES, build_case
from harness_common import (
    BINARY, HERE, REPO, local_run, output_lock, read_json, read_jsonl, repair_jsonl_tail, require, write_json,
)
import oracle

ARMS = ("baseline_a", "baseline_b", "system", "recovery_no_checkpoint")
SEED = 19431
TIMEOUT_SECONDS = 300
TOKEN_FIELDS = ("input_tokens", "cached_input_tokens", "output_tokens", "reasoning_output_tokens")
DEFAULT_FIELDS = ("model", "model_provider", "model_reasoning_effort")
CONFIG = ("mcp_servers.node_repl.enabled=false", "mcp_servers.context7.enabled=false",
          'approval_policy="never"', 'web_search="disabled"', "features.plugins=false")
MCP_APPROVALS = tuple(f'mcp_servers.tracejit.tools.{tool}.approval_mode="approve"'
                      for tool in ("jit_execute", "jit_resume_deopt", "jit_complete_deopt"))
TASK = """Audit the Git repository at {workspace} for {skill}.
Parameters (JSON): {params}
Work read-only. Use only local repository reads. Do not build, install, edit, or access the network.
Return one JSON object as your final answer, without Markdown or commentary. Include schema_version (1)
and skill_id. Every check has id and status (pass or fail). Base checks on actual repository evidence.
{shape}
{method}"""
CARGO_SHAPE = """Include workspace with member_count, plus a separate top-level members array with name,
path, version, license for each package. Example JSON shape (fill it with real evidence):
{"schema_version":1,"skill_id":"rust_workspace_preflight","workspace":{"member_count":0},"members":[],"checks":[],"release_ready":false}.
Include these eight checks: lockfile_present, member_metadata, consistent_versions, consistent_licenses,
path_dependencies, external_dependencies, lockfile_consistency, clean_worktree.
release_ready is true exactly when all eight pass. An invalid registry version requirement cannot match
a lockfile entry. Unspecified expected version and license default to the workspace package fields."""
CARGO_RECOVERY_CHECKS = """For this Cargo dependency audit, external_dependencies checks git dependencies
and paths to packages outside the workspace membership. It fails when a git dependency needs review
or an external path is missing or outside the repository. Registry version requirements are evaluated
under lockfile_consistency. path_dependencies checks for missing path dependency manifests."""
CI_SHAPE = """Include top-level workflow_count and workflows with path (repository-relative, forward slashes) and triggers.
Use check IDs workflow:<required filename>, trigger:<path>:<required trigger> for each workflow,
and rule:<rule id>. compliant is true exactly when all checks pass. If a workflow has invalid
YAML syntax, instead return status=fallback_required, reason_code=invalid_workflow_yaml, its
repository-relative workflow path in workflow, and a short diagnostic."""
METHODS = {
    "baseline_a": "Inspect the repository directly with read-only native tools and complete the audit.",
    "system": """First call the tracejit MCP tool mcp__tracejit__jit_execute with this exact workspace, skill and parameters.
For fast_result, report its result using the fields above. For fallback_required, diagnose using
read-only repository tools. For deopt_issued, call jit_resume_deopt with that ticket_id in this
session and use its completed step summaries to scope the remaining audit. Run a read-only shell
command after resume to inspect the relevant manifests and lockfile before settling the ticket.
Then call jit_complete_deopt with that ticket_id, outcome=host_reported_completed and a short
result_summary. Return the final audit JSON after settlement.""",
    "recovery_no_checkpoint": """First call the tracejit MCP tool jit_execute with this exact workspace,
skill and parameters. Treat deopt_issued as a direct fallback. Ignore the ticket and any step
summaries, do not call jit_resume_deopt or jit_complete_deopt, and audit from scratch using
read-only repository tools to produce your report.""",
}


def codex_home():
    return Path(os.environ.get("CODEX_HOME") or Path.home() / ".codex")


def codex_executable():
    native = Path(os.environ.get("APPDATA", "")) / (
        "npm/node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/"
        "vendor/x86_64-pc-windows-msvc/bin/codex.exe"
    )
    if os.name == "nt" and native.is_file():
        return str(native.resolve())
    fallback = shutil.which("codex")
    if fallback:
        return fallback
    raise FileNotFoundError("Native codex.exe and codex on PATH are unavailable")


def config():
    path = codex_home() / "config.toml"
    return tomllib.loads(path.read_text(encoding="utf-8-sig")) if path.is_file() else {}


def tools_config(settings):
    servers = settings.get("mcp_servers", {})
    return [*CONFIG, *(f"mcp_servers.{json.dumps(name)}.enabled=false" for name in sorted(servers)
                       if name not in ("node_repl", "context7"))]


def same_codex_defaults(settings):
    current = config()
    return (all(current.get(field) == settings.get(field) for field in DEFAULT_FIELDS)
            and tools_config(current) == tools_config(settings))


def prompt(case, arm):
    shape = CARGO_SHAPE if case.skill == CARGO else CI_SHAPE
    if case.name == "cargo_late_deopt":
        shape += "\n" + CARGO_RECOVERY_CHECKS
    return TASK.format(workspace=case.root, skill=case.skill, params=json.dumps(case.params),
                       shape=shape, method=METHODS[arm])


def parse_final(value):
    value = value.strip()
    fenced = re.fullmatch(r"```(?:json)?\s*(.*?)\s*```", value, flags=re.DOTALL)
    result = json.loads(fenced[1] if fenced else value)
    require(isinstance(result, dict), "The final response is not a JSON object")
    return result


def event_rows(text):
    events = []
    for line in text.splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if isinstance(event, dict):
            events.append(event)
    return events


def usage(events):
    turns = [event.get("usage", {}) for event in events if event.get("type") == "turn.completed"]
    fields = {}
    for key in TOKEN_FIELDS:
        values = [turn.get(key) for turn in turns]
        fields[key] = sum(values) if values and all(type(value) is int and value >= 0 for value in values) else None
    available = fields["input_tokens"] is not None and fields["output_tokens"] is not None
    fields["tokens"] = (fields["input_tokens"] or 0) + (fields["output_tokens"] or 0)
    fields["usage_available"] = available
    return fields


def mcp_config(data, log):
    args = ["-B", str(HERE / "mcp_timing_proxy.py"), "--log", str(log), "--",
            str(BINARY), "--data-dir", str(data), "serve"]
    return ["mcp_servers.tracejit.enabled=true", "mcp_servers.tracejit.required=true",
            f"mcp_servers.tracejit.command={json.dumps(sys.executable, ensure_ascii=False)}",
            f"mcp_servers.tracejit.args={json.dumps(args, ensure_ascii=False)}",
            "mcp_servers.tracejit.startup_timeout_sec=30", *MCP_APPROVALS]


def run_codex(executable, case, text, artifacts, settings, *, arm="baseline_a", ephemeral=True):
    require(same_codex_defaults(settings), "Codex defaults changed after the experiment was frozen")
    artifacts.mkdir(parents=True, exist_ok=True)
    last = artifacts / "last_message.txt"
    log = artifacts / "mcp.jsonl"
    overrides = tools_config(settings)
    if arm in ("system", "recovery_no_checkpoint"):
        overrides = [item for item in overrides if item != 'mcp_servers."tracejit".enabled=false']
        overrides += mcp_config(artifacts / "mcp-state", log)
    command = [executable, "exec", "--json", "--color", "never", "--sandbox", "read-only",
               "--cd", str(case.root), "--output-last-message", str(last)]
    if ephemeral:
        command.append("--ephemeral")
    for item in overrides:
        command.extend(("-c", item))
    environment = os.environ.copy()
    environment["PYTHONIOENCODING"] = "utf-8"
    started = time.perf_counter()
    failure = None
    stderr = ""
    try:
        windows_shim = os.name == "nt" and Path(executable).suffix.lower() in (".cmd", ".bat")
        if windows_shim:
            # A cmd shim cannot safely round-trip an arbitrary prompt argument.
            # Send the complete prompt via stdin and close the pipe.
            completed = subprocess.run(
                command + ["-"], input=text.encode("utf-8"), cwd=case.root, env=environment,
                capture_output=True, timeout=TIMEOUT_SECONDS,
            )
        else:
            completed = subprocess.run(
                command + [text], stdin=subprocess.DEVNULL, cwd=case.root, env=environment,
                capture_output=True, timeout=TIMEOUT_SECONDS,
            )
        stdout = completed.stdout.decode("utf-8", "replace")
        stderr = completed.stderr.decode("utf-8", "replace")
        if completed.returncode:
            failure = f"codex exited {completed.returncode}"
    except subprocess.TimeoutExpired as error:
        stdout = (error.stdout or b"").decode("utf-8", "replace")
        stderr = (error.stderr or b"").decode("utf-8", "replace")
        failure = f"codex timed out after {TIMEOUT_SECONDS} seconds"
    elapsed = (time.perf_counter() - started) * 1000
    events = event_rows(stdout)
    last_message = last.read_text(encoding="utf-8-sig") if last.is_file() else ""
    last.unlink(missing_ok=True)
    if not same_codex_defaults(settings):
        failure = "Codex defaults changed during this attempt"
    return {"events": events, "final": last_message, "elapsed_ms": elapsed, "failure": failure,
            "stderr": stderr, "mcp": read_jsonl(log), **usage(events)}


def label(value):
    if value is None:
        return None
    if isinstance(value, str) and re.fullmatch(r"[a-zA-Z0-9._/-]{1,100}", value):
        return value
    return "<redacted>"


def safe_diagnostic(text):
    # Keep diagnostic classes without persisting arbitrary provider bodies or credentials.
    text = re.sub(r"(?i)\b(?:https?://|(?:bearer|sk-)[ \t]*)\S+", "<redacted>", text)
    text = re.sub(r'(?i)(authorization|password|secret|(?:api[_-]?)?token|api[_-]?key)["\']?\s*[:=]\s*["\']?[^"\s,}\']+',
                  r"\1=<redacted>", text)
    return text[:800]


def command_version(*command):
    try:
        result = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, timeout=20, check=True)
    except (OSError, subprocess.SubprocessError):
        return None
    return result.stdout.decode("utf-8", "replace").strip()


def snapshot(args, executable, settings):
    return {
        "commit": command_version("git", "-C", str(REPO), "rev-parse", "HEAD"),
        "codex_version": command_version(executable, "--version") if executable else None,
        "codex_defaults": {key: label(settings.get(key)) for key in DEFAULT_FIELDS},
        "os": platform.platform(), "cpu": os.environ.get("PROCESSOR_IDENTIFIER") or platform.processor() or platform.machine(),
        "cpu_count": os.cpu_count(), "python": platform.python_version(), "rust": command_version("rustc", "--version"),
        "protocol_digest": {name: hashlib.sha256((HERE / name).read_bytes()).hexdigest()
                            for name in ("PROTOCOL.md", "schema.json", "case_builders.py", "baseline_b.py",
                                         "mcp_timing_proxy.py", "oracle.py",
                                         "run_gate1.py", "harness_common.py")},
        "prompt": TASK, "shapes": {CARGO: CARGO_SHAPE, CI: CI_SHAPE}, "arm_instructions": METHODS,
        "case_instructions": {"cargo_late_deopt": CARGO_RECOVERY_CHECKS},
        "tools": {"config_overrides": tools_config(settings), "sandbox": "read-only", "ephemeral": True,
                  "system_mcp": "python -B mcp_timing_proxy.py --log <sample>/mcp.jsonl -- tracejit "
                                "--data-dir <sample>/mcp-state serve",
                  "system_mcp_approvals": list(MCP_APPROVALS),
                  "recovery_no_checkpoint": "Same tools as System; prompt and scoring forbid ticket recovery"},
        "network": "Codex configured provider only. Provider-side cache is uncontrolled and cached tokens are recorded.",
        "cache_definition": {"cold": "fresh deterministic Git fixture and isolated Store, no priming",
                             "warm": "local read and Store priming before timed call; fresh Codex session",
                             "vm_ms": "independent tracejit run wall time, including process/Store overhead"},
        "repetitions": {"cold": args.cold, "warm": args.warm}, "concurrency": args.concurrency,
        "pilot": args.cold < 5 or args.warm < 15 or set(args.cases) != set(FIXED_CASES)
        or set(args.arms) != set(ARMS), "random_seed": SEED, "cases": args.cases, "arms": args.arms,
    }


def sample_keys(cases, arms, cold, warm):
    rng = random.Random(SEED)
    for cache, count in (("cold", cold), ("warm", warm)):
        for repetition in range(count):
            batch = [(case, arm, cache, repetition) for case in cases for arm in arms
                     if arm != "recovery_no_checkpoint" or case == "cargo_late_deopt"]
            rng.shuffle(batch)
            yield batch


def classifications(case, arm, log, events):
    execute = [line for line in log if line["tool"] == "jit_execute"]
    require(execute, "No jit_execute response was observed by the timing proxy")
    first = execute[0]
    require(first["status"] == case.expected_status, f"Observed {first['status']}; expected {case.expected_status}")
    recovery = [line for line in log if line["tool"] in ("jit_resume_deopt", "jit_complete_deopt")]
    if case.name == "cargo_late_deopt":
        ticket = first["ticket_id"]
        require(isinstance(ticket, str) and re.fullmatch(r"[0-9a-f]{32}", ticket), "No valid deopt ticket")
        if arm == "system":
            states = [line["status"] for line in recovery if line["ticket_id"] == ticket]
            require("resume_validated" in states and "recovery_closed" in states and
                    states.index("resume_validated") < states.index("recovery_closed"),
                    "Recovery did not resume then close the same ticket")
            completed = event_summary(events)
            actions = [item.get("tool", item.get("type")) for item in completed]
            require("jit_resume_deopt" in actions and "jit_complete_deopt" in actions, "Missing Codex recovery events")
            between = completed[actions.index("jit_resume_deopt") + 1:actions.index("jit_complete_deopt")]
            require(any(item.get("type") == "command_execution" and item.get("exit_code") == 0 for item in between),
                    "Codex completed no successful read-only shell command during checkpoint recovery")
        else:
            require(not recovery, "Checkpoint tools were called in the no-checkpoint arm")
            require(any(item.get("type") == "command_execution" for item in event_summary(events)),
                    "Codex performed no repository reads in the no-checkpoint arm")


def event_summary(events):
    output = []
    for event in events:
        item = event.get("item")
        if event.get("type") in ("turn.failed", "error"):
            output.append({"type": event["type"], "status": "error"})
        elif event.get("type") == "item.completed" and isinstance(item, dict):
            entry = {key: item[key] for key in ("type", "server", "tool", "status", "exit_code")
                     if key in item}
            if item.get("server") == "tracejit" and item.get("status") == "failed":
                error = item.get("error")
                diagnostic = error.get("message") if isinstance(error, dict) else error
                if isinstance(diagnostic, str):
                    entry["error"] = safe_diagnostic(diagnostic)
            output.append(entry)
    return output


def run_baseline(case):
    command = [sys.executable, "-B", str(HERE / "baseline_b.py"), "--skill", case.skill,
               "--workspace-root", str(case.root), "--params", json.dumps(case.params)]
    started = time.perf_counter()
    run = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, encoding="utf-8",
                         errors="replace", timeout=60)
    elapsed = (time.perf_counter() - started) * 1000
    return elapsed, run


def one_sample(output, key, executable, settings):
    name, arm, cache, repetition = key
    row = dict(zip(("case", "arm", "cache", "repetition"), key))
    row.update(success=False, tokens=0, elapsed_ms=0, vm_ms=0, mcp_ms=0, recovery_ms=0,
               oracle_validated=False, status="runner_error", usage_available=False)
    row.update(dict.fromkeys(TOKEN_FIELDS, None))
    started = time.perf_counter()
    location = output / "runs" / f"{cache}-{repetition:03d}" / arm / name
    try:
        # An interrupted run may have left files but no committed sample. Keep each attempt.
        attempt = 0
        while (location / str(attempt)).exists():
            attempt += 1
        location = location / str(attempt)
        case = build_case(location / "repo", name)
        arm_uses_mcp = arm in ("system", "recovery_no_checkpoint")
        if cache == "warm":
            for path in case.root.rglob("*"):
                if path.is_file() and ".git" not in path.relative_to(case.root).parts:
                    path.read_bytes()
            if arm_uses_mcp:
                local_run(location / "mcp-state", case)
        if arm == "baseline_b":
            elapsed, with_error = run_baseline(case)
            row.update(elapsed_ms=elapsed, usage_available=True)
            row.update(dict.fromkeys(TOKEN_FIELDS, 0))
            require(with_error.returncode == 0, f"Baseline B failed: {with_error.stderr.strip()}")
            report = parse_final(with_error.stdout)
        else:
            result = run_codex(executable, case, prompt(case, arm), location, settings, arm=arm)
            write_json(location / "codex_event_summary.json", event_summary(result["events"]))
            row.update({field: result[field] for field in (*TOKEN_FIELDS, "tokens", "usage_available", "elapsed_ms")})
            rows = result["mcp"]
            execute = next((line for line in rows if line["tool"] == "jit_execute"), {})
            row.update(mcp_ms=sum(line["mcp_ms"] for line in rows), recovery_ms=sum(line["recovery_ms"] for line in rows),
                       status=execute.get("status", "codex_error" if result["failure"] else "host_completed"))
            if execute.get("ticket_id"):
                row["ticket_id"] = execute["ticket_id"]
            if result["failure"]:
                event_types = [event.get("type") for event in result["events"]]
                diagnostic = next((event.get("message") or (event.get("error") or {}).get("message", "")
                                   for event in reversed(result["events"]) if event.get("type") in ("turn.failed", "error")
                                   and isinstance(event.get("error"), (dict, type(None)))), "")
                row["codex_event_types"] = event_types
                require(False, f"{result['failure']}: {diagnostic or result['stderr'][-500:]}")
            report = parse_final(result["final"])
        if not arm_uses_mcp:
            row["status"] = ("fallback_required" if report.get("status") == "fallback_required" else "host_completed")
        write_json(location / "report.json", report)
        errors = oracle.validate(report, case.root, case.params)
        row["oracle_validated"] = not errors
        require(not errors, "; ".join(errors))
        if arm_uses_mcp:
            classifications(case, arm, result["mcp"], result["events"])
        require(row["usage_available"], "Codex did not emit input/output usage")
        row["success"] = True
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError, KeyError, TypeError) as error:
        row["error"] = safe_diagnostic(str(error))
        if not row["elapsed_ms"]:
            row["elapsed_ms"] = (time.perf_counter() - started) * 1000
    if arm in ("system", "recovery_no_checkpoint") and "case" in locals():
        try:
            row["vm_ms"] = local_run(location / "vm-state", case)["elapsed_ms"]
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            row["success"] = False
            row["error"] = safe_diagnostic(f"{row.get('error', '')} VM timing: {error}".strip())
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cold", type=int, default=5)
    parser.add_argument("--warm", type=int, default=15)
    parser.add_argument("--cases", nargs="+", choices=FIXED_CASES, default=list(FIXED_CASES))
    parser.add_argument("--arms", nargs="+", choices=ARMS, default=list(ARMS))
    parser.add_argument("--output-dir", type=Path, required=True)
    parser.add_argument("--concurrency", type=int, default=1)
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()
    args.cases = list(dict.fromkeys(args.cases))
    args.arms = list(dict.fromkeys(args.arms))
    if min(args.cold, args.warm) < 0 or args.cold + args.warm == 0 or args.concurrency < 1:
        parser.error("Use nonnegative repetitions with a positive total and positive concurrency")
    batches = list(sample_keys(args.cases, args.arms, args.cold, args.warm))
    if not any(batches):
        parser.error("No selected cases are applicable to the selected arms")
    output = args.output_dir.resolve()
    if args.dry_run:
        try:
            executable = codex_executable()
        except FileNotFoundError:
            executable = None
    else:
        executable = codex_executable() if any(arm != "baseline_b" for arm in args.arms) else None
        if set(args.arms) & {"system", "recovery_no_checkpoint"} and not BINARY.is_file():
            parser.error(f"Release binary missing: {BINARY}")
    settings = config()
    frozen = snapshot(args, executable, settings)
    if args.dry_run:
        print(json.dumps({"protocol_snapshot": frozen, "rounds": batches}, indent=2))
        return 0
    output.mkdir(parents=True, exist_ok=True)
    try:
        with output_lock(output / ".gate1.lock"):
            snapshot_path = output / "protocol_snapshot.json"
            if snapshot_path.exists() and read_json(snapshot_path) != frozen:
                parser.error("Frozen protocol does not match this output directory")
            write_json(snapshot_path, frozen)
            samples = output / "samples.jsonl"
            repair_jsonl_tail(samples)
            old = read_jsonl(samples)
            done = {tuple(row[field] for field in ("case", "arm", "cache", "repetition")) for row in old}
            failures = sum(not row["success"] for row in old)
            with samples.open("a", encoding="utf-8") as stream, ThreadPoolExecutor(args.concurrency) as pool:
                for batch in batches:
                    jobs = [pool.submit(one_sample, output, key, executable, settings) for key in batch if key not in done]
                    for job in as_completed(jobs):
                        row = job.result()
                        stream.write(json.dumps(row, ensure_ascii=False) + "\n")
                        stream.flush()
                        os.fsync(stream.fileno())
                        failures += not row["success"]
                        print(json.dumps(row, ensure_ascii=True), flush=True)
    except BlockingIOError:
        parser.error(f"Another Gate 1 runner has locked {output}")
    return int(bool(failures))


if __name__ == "__main__":
    sys.exit(main())
