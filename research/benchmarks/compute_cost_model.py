"""Summarize frozen Gate thresholds, distributions and amortized benchmark costs."""

import argparse
from collections import Counter, defaultdict
import json
import math
from pathlib import Path
import statistics
import sys

from baseline_b import IMPLEMENTATION_MINUTES, MAINTENANCE_MINUTES_PER_100_RUNS, REVIEW_MINUTES
from case_builders import FIXED_CASES
from harness_common import read_json, read_jsonl, write_json

FAST = tuple(case for case in FIXED_CASES if case not in ("cargo_late_deopt", "ci_invalid_yaml"))
DEOPTS = ("cargo_late_deopt", "ci_invalid_yaml")
FIELDS = ("tokens", "elapsed_ms", "vm_ms", "mcp_ms", "recovery_ms")
MIN_COLD, MIN_WARM = 5, 15


def distribution(values):
    if not values:
        return None
    lo, _, hi = statistics.quantiles(values, n=4, method="inclusive") if len(values) > 1 else (values[0],) * 3
    return {"median": statistics.median(values), "q1": lo, "q3": hi, "iqr": hi - lo,
            "min": min(values), "max": max(values)}


def group_stats(rows):
    return {
        "n": len(rows), "success_rate": sum(row["success"] for row in rows) / len(rows),
        "oracle_validation_rate": sum(row["oracle_validated"] for row in rows) / len(rows),
        "status_counts": dict(Counter(row["status"] for row in rows)),
        "metrics": {key: distribution([row[key] for row in rows if row.get(key) is not None])
                    for key in (*FIELDS, "input_tokens", "cached_input_tokens",
                                "output_tokens", "reasoning_output_tokens")},
    }


def reduction(system, baseline):
    return (baseline - system) / baseline if baseline else None


def compare(system, baseline):
    if not system or not baseline:
        return None
    left, right = group_stats(system), group_stats(baseline)
    deltas = {field: reduction(left["metrics"][field]["median"], right["metrics"][field]["median"])
              for field in FIELDS}
    return {"system_n": len(system), "baseline_n": len(baseline), "relative_reduction": deltas,
            "system_success_rate": left["success_rate"], "baseline_success_rate": right["success_rate"],
            "all_usage_available": all(row.get("usage_available", True) for row in system + baseline)}


def target_met(comparison, targets):
    return (comparison is not None and comparison["all_usage_available"]
            and comparison["system_success_rate"] >= comparison["baseline_success_rate"]
            and all(comparison["relative_reduction"][key] is not None
                    and comparison["relative_reduction"][key] >= threshold
                    for key, threshold in targets.items()))


def gate1(rows, guards):
    groups = defaultdict(list)
    for row in rows:
        groups[row["case"], row["arm"]].append(row)
    required = [(case, arm) for case in FIXED_CASES for arm in ("baseline_a", "baseline_b", "system")]
    required.append(("cargo_late_deopt", "recovery_no_checkpoint"))
    counts = {}
    for case, arm in required:
        counts[f"{case}/{arm}"] = {
            cache: len({row["repetition"] for row in groups[case, arm] if row["cache"] == cache})
            for cache in ("cold", "warm")
        }
    sufficient = all(count["cold"] >= MIN_COLD and count["warm"] >= MIN_WARM for count in counts.values())
    fast = {case: compare(groups[case, "system"], groups[case, "baseline_a"]) for case in FAST}
    checkpoint = compare(groups["cargo_late_deopt", "system"], groups["cargo_late_deopt", "recovery_no_checkpoint"])
    all_deopt = compare([row for case in DEOPTS for row in groups[case, "system"]],
                        [row for case in DEOPTS for row in groups[case, "baseline_a"]])
    fast_passed = all(target_met(result, {"tokens": 0.5, "elapsed_ms": 0.3}) for result in fast.values())
    recovery_passed = target_met(checkpoint, {"tokens": 0.25})
    task_success = {}
    for case in FIXED_CASES:
        comparable = compare(groups[case, "system"], groups[case, "baseline_a"])
        task_success[case] = (comparable is not None
                              and comparable["system_success_rate"] >= comparable["baseline_success_rate"])
    guards_passed = (bool(guards.get("passed")) and guards.get("complete_coverage") is True
                     and 0 <= guards.get("false_deopt_rate", 1) <= 0.1
                     and guards.get("silent_incorrect_results") == 0 and all(task_success.values()))
    passed = sufficient and fast_passed and recovery_passed and guards_passed
    return {
        "status": "pilot_insufficient_n" if not sufficient else "passed" if passed else "failed",
        "passed": passed, "repetition_counts": counts, "fast": fast, "checkpoint_recovery": checkpoint,
        "all_deopts_vs_native_from_scratch": all_deopt, "task_success_noninferiority": task_success,
        "fast_threshold_met": fast_passed, "recovery_threshold_met": recovery_passed,
        "guard_threshold_met": guards_passed, "minimum_repetitions": {"cold": MIN_COLD, "warm": MIN_WARM},
        "task_success_margin": 0,
    }


def break_even(system_fixed, system_per_run, baseline_fixed, baseline_per_run):
    if None in (system_fixed, system_per_run, baseline_fixed, baseline_per_run):
        return {"n": None, "status": "insufficient_evidence"}
    advantage = baseline_per_run - system_per_run
    premium = system_fixed - baseline_fixed
    if advantage < 0:
        last = math.floor(-premium / -advantage) if premium < 0 else 0
        return {"n": None, "status": "no_sustained_break_even",
                "system_at_or_below_baseline_through": last}
    if advantage == 0 and premium > 0:
        return {"n": None, "status": "never_break_even"}
    return {"n": max(1, math.ceil(premium / advantage)) if advantage else 1, "status": "computed"}


def cost_model(rows, gate2_report, n, pdeopt=None, system_review=30.0, system_tune=15.0, system_maintain=10.0):
    system = [row for row in rows if row["arm"] == "system"]
    if pdeopt is None and system:
        pdeopt = sum(row["status"] in ("deopt_issued", "fallback_required") for row in system) / len(system)
    fast_rows = [row for row in system if row["status"] == "fast_result"]
    deopt_rows = [row for row in system if row["status"] in ("deopt_issued", "fallback_required")]
    # Retain failed attempts in the execution-class denominator and mix.
    failed_other = [row for row in system if row not in fast_rows and row not in deopt_rows]
    observed_deopt_rate = len(deopt_rows) / len(system) if system else 0
    fast_rows += failed_other
    family_reports = gate2_report.get("families", {})
    measurements = [row.get("compile_ms") for row in family_reports.values()]
    compile_ms = sum(measurements) if measurements and all(value is not None for value in measurements) else None
    baseline_costs = {
        "baseline_a": {"implementation_ms": 0, "review_ms": 0, "maintenance_ms_per_run": 0},
        "baseline_b": {"implementation_ms": IMPLEMENTATION_MINUTES * 60_000, "review_ms": REVIEW_MINUTES * 60_000,
                       "maintenance_ms_per_run": MAINTENANCE_MINUTES_PER_100_RUNS * 600},
    }
    operations = {"fast": group_stats(fast_rows) if fast_rows else None,
                  "deopt": group_stats(deopt_rows) if deopt_rows else None, "other_failures": len(failed_other)}
    fast = statistics.median(row["elapsed_ms"] for row in fast_rows) if fast_rows else None
    deopt = statistics.median(row["elapsed_ms"] for row in deopt_rows) if deopt_rows else None
    fast_weight = 1 - pdeopt if pdeopt is not None else None
    weighted = None
    if pdeopt is not None and (fast is not None or not fast_weight) and (deopt is not None or not pdeopt):
        weighted = fast_weight * (fast or 0) + pdeopt * (deopt or 0)
    fixed = None if compile_ms is None else compile_ms + (system_review + system_tune) * 60_000
    slope = None if weighted is None else weighted + system_maintain * 600
    for arm, values in baseline_costs.items():
        observed = [row["elapsed_ms"] for row in rows if row["arm"] == arm]
        values["startup_and_execution_median_ms"] = statistics.median(observed) if observed else None
        arm_fixed = values["implementation_ms"] + values["review_ms"]
        per_run = None if not observed else statistics.median(observed) + values["maintenance_ms_per_run"]
        values.update(total_at_n_ms=None if per_run is None else arm_fixed + n * per_run,
                      break_even=break_even(fixed, slope, arm_fixed, per_run))
    return {
        "n": n, "units": "time-equivalent milliseconds (one human minute equals 60000 ms; no monetary prices assumed)",
        "formula": "Total(N) = Compile + Review + TuneAndMaintain(N) + N * [(1 - Pdeopt) * Fast + Pdeopt * Deopt]",
        "pdeopt": pdeopt, "observed_deopt_rate": observed_deopt_rate, "operations": operations,
        "fast_ms": fast, "deopt_ms": deopt, "expected_execution_ms": weighted, "compile_ms": compile_ms,
        "review_ms": system_review * 60_000, "initial_tuning_ms": system_tune * 60_000,
        "maintenance_ms_per_run": system_maintain * 600,
        "system_total_at_n_ms": None if fixed is None or slope is None else fixed + n * slope,
        "baselines": baseline_costs,
        "assumptions": ["Labor inputs are declared estimates unless replaced with measured values.",
                        "Use the experimental mixture unless a deployment Pdeopt is supplied.",
                        "Deopt wall time includes observed host work, revalidation and retried work within runs."],
    }


def summarize(rows, guard_report, gate2_report, gate3_report, **cost_args):
    groups = defaultdict(list)
    for row in rows:
        groups[row["case"], row["arm"], row["cache"]].append(row)
    g2 = (gate2_report.get("complete_corpus") is True and gate2_report.get("human_labels_reviewed") is True
          and gate2_report.get("human_approval_attested") is True
          and gate2_report.get("corpus", {}).get("precision", 0) >= 0.9
          and gate2_report.get("corpus", {}).get("high_risk_silent_deletions") == 0
          and gate2_report.get("cross_parameter_fraction", 0) >= 0.5
          and gate2_report.get("baseline_b_advantage_measured") is True)
    families = gate3_report.get("families", {})
    g3 = (bool(families) and gate3_report.get("human_approval_attested") is True
          and gate3_report.get("mechanism_passed") is True
          and all(item.get("passed") is True
                  and item.get("evolution", {}).get("historical_regression_rate") == 1
                  and item.get("evolution", {}).get("new_replay_rate") == 1
                  and item.get("evolution", {}).get("capability_diff", {}).get("approval_required") is False
                  for item in families.values()))
    return {
        "sample_count": len(rows), "sample_failures": sum(not row["success"] for row in rows),
        "groups": [{"case": case, "arm": arm, "cache": cache, **group_stats(group)}
                   for (case, arm, cache), group in sorted(groups.items())],
        "gate1": gate1(rows, guard_report),
        "gate2": {"passed": g2, "status": "passed" if g2 else "failed" if gate2_report else "missing_evidence",
                  "evidence": gate2_report},
        "gate3": {"passed": g3, "status": "passed" if g3 else "failed" if gate3_report else "missing_evidence",
                  "evidence": gate3_report},
        "cost_model": cost_model(rows, gate2_report, **cost_args),
    }


def markdown(summary):
    def number(value):
        return "—" if value is None else f"{value:,.3f}"

    lines = ["# Tracejit benchmark summary", "",
             f"Samples {summary['sample_count']}. Failed samples {summary['sample_failures']}.", ""]
    lines.extend(f"- Gate {index} `{summary[f'gate{index}']['status']}`" for index in (1, 2, 3))
    lines.extend(["", "## Gate 1 distributions", "",
                  "Cells show median, IQR, and minimum–maximum. Startup is included in elapsed time.", "",
                  "| Case | Arm | Cache | N | Success | Tokens | Elapsed ms | VM ms | MCP ms | Recovery ms |",
                  "| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"])
    for group in summary["groups"]:
        stats = [group["metrics"][metric] for metric in FIELDS]
        cells = [f"{number(d['median'])}, {number(d['iqr'])}, {number(d['min'])}–{number(d['max'])}" for d in stats]
        lines.append("| " + " | ".join([group["case"], group["arm"], group["cache"], str(group["n"]),
                                         f"{group['success_rate']:.1%}", *cells]) + " |")
    lines.extend(["", "## Gate 1 relative reductions", "",
                  "| Comparison | Tokens | Elapsed |", "| --- | ---: | ---: |"])
    gate = summary["gate1"]
    for case, values in {**gate["fast"], "Checkpoint vs no checkpoint": gate["checkpoint_recovery"],
                         "All deopts vs Baseline A": gate["all_deopts_vs_native_from_scratch"]}.items():
        changes = values["relative_reduction"] if values else {}
        cells = ["—" if changes.get(key) is None else f"{changes[key]:.1%}" for key in ("tokens", "elapsed_ms")]
        lines.append(f"| {case} | {cells[0]} | {cells[1]} |")
    cost = summary["cost_model"]
    lines.extend(["", "## Amortized cost", "", f"`{cost['formula']}`", "", cost["units"] + ".", "",
                  f"N = {cost['n']}, Pdeopt = {number(cost['pdeopt'])}, "
                  f"System total = {number(cost['system_total_at_n_ms'])} ms.", ""])
    for arm, value in cost["baselines"].items():
        crossing = value["break_even"]
        lines.append(f"- {arm} total {number(value['total_at_n_ms'])} ms. Break-even "
                     f"{crossing['n'] if crossing['n'] is not None else crossing['status']}.")
    lines.extend(["", *cost["assumptions"], ""])
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input-dir", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path)
    parser.add_argument("--n", type=int, default=20)
    parser.add_argument("--pdeopt", type=float)
    parser.add_argument("--system-review-minutes", type=float, default=30)
    parser.add_argument("--system-tuning-minutes", type=float, default=15)
    parser.add_argument("--system-maintenance-minutes-per-100", type=float, default=10)
    args = parser.parse_args()
    costs = (args.system_review_minutes, args.system_tuning_minutes, args.system_maintenance_minutes_per_100)
    if (args.n < 1 or (args.pdeopt is not None and not 0 <= args.pdeopt <= 1)
            or any(value < 0 or not math.isfinite(value) for value in costs)):
        parser.error("Use positive N, a probability in [0, 1], and nonnegative finite labor costs")
    def data(name):
        path = args.input_dir / name
        return read_json(path) if path.is_file() else {}
    summary = summarize(
        read_jsonl(args.input_dir / "samples.jsonl"), data("guard_report.json"), data("gate2_report.json"),
        data("gate3_report.json"), n=args.n, pdeopt=args.pdeopt, system_review=costs[0],
        system_tune=costs[1], system_maintain=costs[2],
    )
    output = args.output_dir or args.input_dir
    path = write_json(output / "summary.json", summary)
    (output / "summary.md").write_text(markdown(summary), encoding="utf-8")
    print(json.dumps({"summary": str(path), "gate1": summary["gate1"]["status"]}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
