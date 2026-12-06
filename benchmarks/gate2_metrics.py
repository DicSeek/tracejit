"""Score frozen Gate 2 slicing labels without treating suggestions as successes."""
import argparse
import json
from pathlib import Path


def score(labels_path, suggestions_path):
    labels = json.loads(Path(labels_path).read_text(encoding="utf-8"))
    suggestions = json.loads(Path(suggestions_path).read_text(encoding="utf-8"))
    removable = set(labels["removable"])
    high_risk = set(labels.get("high_risk", []))
    proposed = set(suggestions["proposed_removable"])
    true_positive = len(proposed & removable)
    false_positive = len(proposed - removable)
    false_negative = len(removable - proposed)
    silent_high_risk = sorted(proposed & high_risk)
    precision = true_positive / len(proposed) if proposed else 0.0
    recall = true_positive / len(removable) if removable else 1.0
    false_deletion = false_positive / len(proposed) if proposed else 0.0
    return {
        "trace_id": labels["trace_id"],
        "true_positive": true_positive,
        "false_positive": false_positive,
        "false_negative": false_negative,
        "precision": precision,
        "recall": recall,
        "false_deletion_rate": false_deletion,
        "high_risk_silent_deletions": silent_high_risk,
        "slice_gate_passed": precision >= 0.9 and not silent_high_risk,
        "note": "Gate 2 also requires replay, cross-parameter reuse, counterexamples, human approval, and a separately measured Baseline B cost comparison. These labels alone cannot pass Gate 2.",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("labels", help="Frozen human labels JSON")
    parser.add_argument("suggestions", help="Proposed_removable sequence numbers JSON")
    args = parser.parse_args()
    print(json.dumps(score(args.labels, args.suggestions), indent=2))


if __name__ == "__main__":
    main()
