# Gate 3 evaluation protocol

Freeze the base version, historical regression corpus, new samples, held-out
variants, parameter contract, Guard counterexamples, Deopt threshold and
minimum sample count before evolving. Do not place training samples in the
held-out set or discard failures after scoring.

Run:

```powershell
tracejit evolve --historical old-a.json old-b.json --new new.json `
  --unseen variant.json --contract contract.json `
  --counterexamples counterexamples.json --output evolution
```

The resulting record requires 100% historical and new replay for activation.
`generalization_rate` is passed held-out variants divided by all held-out
variants. `over_specialization_rate` is its complement in this binary replay
metric, including output mismatches, schema violations and Deopts; it is not a
causal diagnosis. Empty held-out sets produce `null` rather than a perfect
score. Inspect all variant errors and the capability `added`, `removed`,
filesystem and permission fields.

After named human review, run:

```powershell
tracejit activate --record evolution/<skill>/v2.json `
  --approval approval.json --output activation.json
```

Activation recomputes all evidence and refuses tampered or failed records.
Capability expansion is rejected because the current implementation admits
only unchanged audited native manifests; supporting a new capability requires
source changes, a new audit and approval. The implementation is a Gate 3
mechanism, not an experimental pass.

For fault injection, execute enough post-activation requests to reach the
frozen minimum sample count and Deopt threshold. Confirm `quarantined` health
and that automatic exposure stops. Activation and health currently live only
in the selected `--data-dir` (or the per-user default), shared by independent
CLI and MCP processes. Verify persistence with separate invocations:

```powershell
tracejit health <skill>
tracejit quarantine <skill> 2
tracejit health <skill>
```

The MCP tools `jit_health` and `jit_quarantine` read and mutate the same table.
Run the MCP server and CLI with an identical absolute `--data-dir`. Activation
still requires the offline CLI review flow; MCP does not activate candidates.
Tests cover independent CLI activation, execution, health, quarantine and
seed fallback, plus Store reopen and MCP health/quarantine persistence.
