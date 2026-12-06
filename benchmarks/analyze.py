#!/usr/bin/env python3
import argparse
import collections
import json
import statistics


def median(rows, key):
    return statistics.median(row[key] for row in rows)


def relative_change(new, old):
    return None if old == 0 else (old - new) / old


def main():
    parser = argparse.ArgumentParser(description="Analyze pre-registered Gate 1 samples without dropping failures")
    parser.add_argument("samples")
    args = parser.parse_args()
    with open(args.samples, encoding="utf-8") as source:
        rows = [json.loads(line) for line in source if line.strip()]
    groups = collections.defaultdict(list)
    for row in rows:
        groups[row["case"], row["arm"], row["cache"]].append(row)
    result = []
    for (case, arm, cache), samples in sorted(groups.items()):
        result.append({
            "case": case,
            "arm": arm,
            "cache": cache,
            "n": len(samples),
            "success_rate": sum(row["success"] for row in samples) / len(samples),
            "tokens_median": median(samples, "tokens"),
            "elapsed_ms_median": median(samples, "elapsed_ms"),
            "vm_ms_median": median(samples, "vm_ms"),
            "mcp_ms_median": median(samples, "mcp_ms"),
            "recovery_ms_median": median(samples, "recovery_ms"),
            "status_counts": dict(collections.Counter(row["status"] for row in samples)),
            "oracle_validation_rate": sum(row["oracle_validated"] for row in samples) / len(samples),
        })
    print(json.dumps({"samples": result, "gate_1_passed": False, "note": "Aggregate medians are descriptive. Apply the frozen per-case protocol and independent Oracle before making a Gate 1 decision."}, indent=2))


if __name__ == "__main__":
    main()

