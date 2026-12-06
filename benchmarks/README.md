# Tracejit benchmark harness

Use Python 3.11+, Git, and the locked release binary.

```powershell
cargo build --release -p tracejit --locked
python -B benchmarks/check_licenses.py
python -B -m unittest discover -s benchmarks -p "test_*.py" -v
python -B benchmarks/demo.py
```

The demo uses disposable local fixtures and exercises the compiler and lifecycle with offline evidence. The real-run scripts load the existing Codex configuration and inherit its model, provider, and reasoning effort. Use absolute output directories outside the checkout.

```powershell
python -B benchmarks/run_gate1.py --cold 1 --warm 0 --cases cargo_healthy --arms system --dry-run --output-dir <gate1>
python -B benchmarks/run_gate1.py --cold 1 --warm 0 --cases cargo_healthy --arms system --output-dir <gate1>
python -B benchmarks/run_guard_suite.py --output-dir <gate1>
python -B benchmarks/run_gate2_gate3.py --output-dir <gate23>
```

Gate 1 defaults to five cold and fifteen warm repetitions. The smoke command selects one sample. Reuse the same arguments and output directory to resume a frozen matrix. Committed failure rows remain in `samples.jsonl`. The runner verifies the configured model, provider, and reasoning effort against the snapshot for each attempt. Cold and warm refer to local priming. Provider cache state is observed through cached input tokens. The independent VM measurement includes the CLI launch and Store initialization. MCP timing measures round trips, with resume and completion recorded separately. The timing proxy forwards bytes unchanged between Codex and native `tracejit serve`. The `jit_health` tool returns its JSON array in text content.

The unattended runner explicitly approves `jit_execute`, `jit_resume_deopt`, and `jit_complete_deopt` for its local tracejit server. These tools read the fixture and manage recovery state in the sample's isolated data directory. Shell commands remain in Codex's read-only sandbox.

The Gate 2/3 runner records six Codex rollouts. It saves the redacted rollout records used by the slicer and preserves native MCP report payloads for exact normalized replay. The raw corpus and the normalized evidence have separate provenance. The two disjoint held-out cases are local fixtures. Default labels apply frozen command annotations, and default review records exercise the approval flow in a benchmark-specific Store. To score human-reviewed labels and record named approval against the captured corpus, supply the reviewed `labels.json` and the reviewer's rationale.

```powershell
python -B benchmarks/run_gate2_gate3.py --output-dir <gate23> --evaluate-existing --labels <reviewed-labels> --reviewer "<reviewer>" --review-rationale "<rationale>"
```

Place `samples.jsonl`, `guard_report.json`, `gate2_report.json`, and `gate3_report.json` in one input directory for the analyzer.

```powershell
python -B benchmarks/compute_cost_model.py --input-dir <combined-evidence> --output-dir <summary> --n 20
```

`--n` sets the amortization horizon. Gate 1 adequacy follows the observed cold and warm counts for each case and arm. Labor costs are declared estimates and the CLI accepts measured System labor inputs. Keep the Gate 2/3 output directory at its original location for exact replay, which uses absolute fixture paths.
