"""Offline integration tests for the benchmark scripts and release binary."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from baseline_b import audit
from case_builders import FIXED_CASES, NORMAL_VARIANTS, build_case
from compute_cost_model import break_even, cost_model, distribution, gate1
from harness_common import BINARY, HERE, Mcp, read_jsonl
from oracle import validate
from run_gate1 import usage
from run_guard_suite import run_suite


class HarnessTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="tracejit-harness-test-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def test_fixed_cases_baseline_and_native_status(self):
        with Mcp(self.root / "state") as host:
            for name in FIXED_CASES:
                with self.subTest(case=name):
                    case = build_case(self.root / "fixtures", name)
                    status = subprocess.run(
                        ["git", "-C", str(case.root), "status", "--porcelain"],
                        stdin=subprocess.DEVNULL, capture_output=True, check=True,
                    )
                    self.assertEqual(status.stdout, b"")
                    baseline = audit(case.skill, case.root, case.params)
                    self.assertEqual(validate(baseline, case.root, case.params), [])
                    verdict = baseline.get("release_ready", baseline.get("compliant"))
                    self.assertIs(verdict, case.expected_verdict)
                    response = host.call("jit_execute", case.request())
                    self.assertEqual(response["status"], case.expected_status)
                    if response["status"] == "fast_result":
                        self.assertEqual(validate(response["result"], case.root, case.params), [])
                    if name == "cargo_late_deopt":
                        ticket = response["ticket_id"]
                        self.assertRegex(ticket, r"^[0-9a-f]{32}$")
                        self.assertEqual(response["reason"]["guard_id"], "cargo.semantics")
                        checkpoint = host.call("jit_resume_deopt", {"ticket_id": ticket})["checkpoint"]
                        self.assertGreater(checkpoint["read_bytes"], 1024)
                        self.assertGreaterEqual(len(checkpoint["completed_steps"]), 3)
                        self.assertGreaterEqual(len(checkpoint["fingerprint"]["read_set"]), 2)

    def test_normal_variants_baseline(self):
        for name in NORMAL_VARIANTS:
            with self.subTest(case=name):
                case = build_case(self.root, name)
                self.assertEqual(validate(audit(case.skill, case.root, case.params), case.root, case.params), [])

    def test_guard_suite(self):
        report = run_suite(self.root)
        self.assertTrue(report["passed"], report)
        self.assertEqual(report["false_deopt_rate"], 0)
        self.assertEqual(report["silent_incorrect_results"], 0)

    def test_proxy_preserves_ndjson_bytes_and_times_both_categories(self):
        requests = (b' { "jsonrpc": "2.0", "id": 1, "method": "initialize" }\r\n'
                    b'{"id":"same","method":"tools/call","params":{"name":"jit_resume_deopt",'
                    b'"arguments":{"ticket_id":"abcdef"}}}\n'
                    b'{"method":"notifications/initialized"}\n')
        child = (
            "import sys,json\n"
            "for line in sys.stdin.buffer:\n"
            " r=json.loads(line)\n"
            " sys.stdout.buffer.write(line)\n"
            " if 'id' in r:\n"
            "  result={'structuredContent': {'state':'resume_validated'}} if r['id']=='same' else {}\n"
            "  sys.stdout.buffer.write(json.dumps({'id':r['id'],'result':result}).encode()+b'\\n')\n"
            " sys.stdout.buffer.flush()\n"
        )
        path = self.root / "mcp.jsonl"
        run = subprocess.run(
            [sys.executable, "-B", str(HERE / "mcp_timing_proxy.py"), "--log", str(path), "--",
             sys.executable, "-B", "-c", child],
            input=requests, capture_output=True, timeout=30, check=True,
        )
        self.assertEqual(b"".join(run.stdout.splitlines(keepends=True)[::2]), requests)
        exchange, recovery = read_jsonl(path)
        self.assertEqual(exchange["tool"], None)
        self.assertGreater(exchange["mcp_ms"], 0)
        self.assertEqual(exchange["recovery_ms"], 0)
        self.assertEqual(recovery["status"], "resume_validated")
        self.assertEqual(recovery["ticket_id"], "abcdef")
        self.assertGreater(recovery["recovery_ms"], 0)
        self.assertEqual(recovery["mcp_ms"], 0)

    def test_native_mcp_discovery_and_tool_results(self):
        case = build_case(self.root, "cargo_healthy")
        requests = [
            {"jsonrpc": "2.0", "id": 1, "method": "initialize"},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
            {"jsonrpc": "2.0", "id": 3, "method": "tools/call",
             "params": {"name": "jit_execute", "arguments": case.request()}},
            {"jsonrpc": "2.0", "id": 4, "method": "tools/call",
             "params": {"name": "jit_health", "arguments": {"skill_id": case.skill}}},
        ]
        serialized = "".join(json.dumps(row) + "\n" for row in requests).encode("utf-8")
        child = [str(BINARY), "--data-dir", str(self.root / "state"), "serve"]
        run = subprocess.run(child, input=serialized, capture_output=True, check=True, timeout=30)
        initialize, listing, execution, health = (json.loads(line) for line in run.stdout.splitlines())
        self.assertEqual(initialize["result"]["protocolVersion"], "2025-06-18")
        tools = {tool["name"]: tool for tool in listing["result"]["tools"]}
        self.assertEqual(set(tools), {
            "jit_execute", "jit_resume_deopt", "jit_complete_deopt", "jit_health", "jit_quarantine",
        })
        for tool in tools.values():
            self.assertEqual(tool["inputSchema"]["type"], "object")
            self.assertNotIn("input_schema", tool)
            self.assertNotIn("output_schema", tool)
            if tool["name"] == "jit_health":
                self.assertNotIn("outputSchema", tool)
            else:
                self.assertEqual(tool["outputSchema"]["type"], "object")
        params = tools["jit_execute"]["inputSchema"]["properties"]["params"]
        self.assertEqual(params["type"], "object")
        self.assertNotIn("oneOf", params)
        self.assertNotIn("structuredContent", health["result"])
        self.assertEqual(json.loads(health["result"]["content"][0]["text"]), [])
        report = execution["result"]["structuredContent"]["result"]
        self.assertEqual(validate(report, case.root, case.params), [])

    def test_cost_calculation_keeps_failures_and_enforces_pilot(self):
        self.assertEqual(distribution([9, 1, 5, 3]), {"median": 4, "q1": 2.5, "q3": 6, "iqr": 3.5, "min": 1, "max": 9})
        self.assertEqual(break_even(100, 5, 10, 8)["n"], 30)
        self.assertEqual(break_even(10, 9, 100, 6)["system_at_or_below_baseline_through"], 30)
        self.assertIsNone(break_even(100, 10, 20, 9)["n"])
        base = {"case": "cargo_healthy", "repetition": 0, "cache": "cold", "vm_ms": 0,
                "mcp_ms": 0, "recovery_ms": 0, "tokens": 0, "oracle_validated": True, "success": True}
        rows = [
            {**base, "arm": "system", "status": "fast_result", "elapsed_ms": 5},
            {**base, "arm": "system", "status": "deopt_issued", "elapsed_ms": 15},
            {**base, "arm": "system", "status": "codex_error", "elapsed_ms": 7, "success": False},
            {**base, "arm": "baseline_a", "status": "host_completed", "elapsed_ms": 20},
        ]
        costs = cost_model(rows, {"families": {"cargo": {"compile_ms": 20}}}, 10, pdeopt=0.25,
                           system_review=0, system_tune=0, system_maintain=0)
        self.assertEqual(costs["fast_ms"], 6)
        self.assertEqual(costs["expected_execution_ms"], 8.25)
        self.assertEqual(costs["system_total_at_n_ms"], 102.5)
        self.assertEqual(costs["baselines"]["baseline_a"]["break_even"]["n"], 2)
        self.assertEqual(gate1(rows, {})["status"], "pilot_insufficient_n")

    def test_usage_counts_cached_input_and_reasoning_once(self):
        fields = {"input_tokens": 7, "cached_input_tokens": 3, "output_tokens": 5, "reasoning_output_tokens": 2}
        result = usage([{"type": "turn.completed", "usage": fields}])
        self.assertEqual(result["tokens"], 12)
        self.assertEqual({key: result[key] for key in fields}, fields)
        self.assertFalse(usage([])["usage_available"])

    def test_demo_end_to_end(self):
        run = subprocess.run([sys.executable, "-B", str(HERE / "demo.py")], stdin=subprocess.DEVNULL,
                             capture_output=True, encoding="utf-8", timeout=90)
        self.assertEqual(run.returncode, 0, run.stderr)
        result = json.loads(run.stdout)
        self.assertEqual(result["gate1"]["cargo_late_deopt"][-1], "recovery_closed")
        self.assertEqual(result["gate2"]["approve"], "approved")
        self.assertEqual(result["gate3"]["health"], "quarantined")


if __name__ == "__main__":
    unittest.main()
