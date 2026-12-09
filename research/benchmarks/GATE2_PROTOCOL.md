# Gate 2 evaluation protocol

Freeze task families, source Codex versions, normalized trace fixtures, human
step labels, severity ratings, parameter contracts and counterexamples before
scoring. Do not use normalized synthetic traces as evidence for real-trace
coverage. Redact credentials before sharing fixtures.

## Per-trace evidence

`tracejit scan --trace <path>` accepts the normalized schema in
`crates/tracejit-ingest/src/lib.rs` or Codex rollout JSONL with
`payload.type` values `user_message`, `function_call`, `function_call_output`,
and `agent_message`. Raw Codex logs do not reveal model-internal data flow:
only explicit structured references may be `observed_ref`. Value matches and
HMAC matches are `inferred_dep`; ambiguous effects are `unknown_dep`. Both are
retained and block compilation.

Human labels and proposed deletion lists use sequence numbers:

```json
{"trace_id":"ci-001","removable":[1,2],"high_risk":[3]}
```

```json
{"trace_id":"ci-001","proposed_removable":[1]}
```

Run `python research/benchmarks/gate2_metrics.py labels.json suggestions.json` for each
frozen trace. Aggregate counts before calculating corpus precision and recall;
report per-severity false deletions. A high-risk silent deletion or precision
below 0.90 fails the slicing gate. Do not delete failures or rejected traces
from the denominator.

## Candidate gates

`tracejit compile --trace a.json --trace b.json --contract contract.json
--counterexamples counterexamples.json --output candidate.json` requires two
distinct, successful same-family traces. Gate 2 currently maps only the two
pre-audited native templates; arbitrary tool graphs, subprocesses, writes,
network access and model calls are not compiled. Replay output equality is
required when `final_output` is present; `null` is allowed only for explicitly
intermediate/partial capture and is not proof of end-to-end equivalence.

Contracts list every reviewed input field, including required fields. A
counterexample specifies a workspace, parameters, expected result status and
rationale. The compiler checks all supplied examples but does not synthesize or
claim semantic coverage. A validated candidate is not active until
`tracejit approve --candidate candidate.json --approval approval.json --output
activation.json` records a non-empty reviewer and rationale. The registry is
process-local and admits only existing audited native implementations; it never
loads generated executable code.

## Decision

Separately freeze Baseline B implementation, review, maintenance and startup
costs and the System compile/review/tuning costs. Report the fraction of
pre-registered repeated tasks that produce cross-parameter skills. Proceed only
when at least half qualify, slicing passes, and a measured cost or maintenance
advantage over Baseline B exists. The implementation and unit tests do not
constitute a Gate 2 experimental pass.
