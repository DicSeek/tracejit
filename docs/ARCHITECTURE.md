# Architecture

`tracejit check` and the default MCP tool, `tracejit_check`, share the check
engine in `tracejit-vm`. It reads `.tracejit.toml` and runs the native Cargo and
GitHub Actions checks. The research runtime below is built with `experimental`.

## Gate 1 execution

`tracejit-core` owns auditable `SkillIR`, protocol DTOs, result states, guards,
outcome-check declarations and recovery contracts. `tracejit-vm` implements the
two static seed programs; it does not load arbitrary executable IR. Each skill's
IR describes its support boundary, declared reads, permissions, checks, and the
thresholds used to decide whether a checkpoint warrants two extra MCP calls.

`rust_workspace_preflight` executes Git state, root manifest, member manifest,
lock audit and report assembly. TOML parsing and supported Cargo semantics are
applicability checks. Missing versions, inconsistent licenses, absent required
lockfiles, dirty worktrees and external dependency findings are outcome checks.
Internal read/schema/VM errors are execution errors.

`repo_ci_compliance` discovers GitHub Actions workflows, parses their root
mappings and triggers, and evaluates user-declared literal text rules. It does
not execute workflows or evaluate arbitrary YAML expressions.

## Recovery

`tracejit-mcp` owns the stdio protocol and SQLite state. Ticket ids are random
128-bit hex values, scoped to workspace, skill and an initialize-scoped session.
State changes are conditional SQLite updates. Successful resume responses are
cached for retry. Completion requests are authenticated by an HMAC of their
canonical serialized DTO, allowing exact retries and rejecting changed bodies.

Before both resume and settlement, the runtime re-reads the recorded dependency
set and compares current HMAC-SHA256 values with the ticket's key id. Expired
tickets have their checkpoint and resume data cleared. `RecoveryClosed` records
protocol settlement and a separately reported host outcome only.

The `skill_health` SQLite table shares the recovery database but has no ticket
TTL. Its `(skill_id, version)` primary key stores active/quarantined lifecycle,
execution and Deopt counters, threshold and sample window. Immediate SQLite
transactions serialize counter updates and automatic quarantine. MCP reloads
the registry before execution and after lifecycle writes, so independent CLI
and server processes observe the same durable state. Only configured data
directories share state; there is no implicit global path for process-local
compiler and replay tests.

Checkpoints contain minimum data-flow summaries, not raw file contents or a
snapshot. Their value policy requires at least three completed steps, 1 KiB of
reads, two files and a non-empty remaining goal for the Cargo seed. Benchmarks
must include the policy and the fixed two-call recovery overhead.

## Gate 2 collection and compilation

`tracejit-ingest` normalizes Codex JSONL and a strict, versioned trace DTO. It
redacts structured secrets recursively and classifies capabilities. Slices are
suggestions only: model calls, failed calls, unsupported capabilities,
inferred dependencies and unknown dependencies are retained. Codex shell calls
are conservatively rejected rather than treated as proof of a read-only step.

`TraceVault` uses AES-256-GCM, a random nonce per trace, authenticated trace ID,
key ID, and expiry, and private local files. The persistent vault derives its
encryption key from the shared installation keyring using a distinct HKDF
purpose. The session-key mode keeps its key in memory. Expired envelopes are
filtered and removed on access where possible. Unreadable or malformed
envelopes are skipped and reported through aggregate diagnostics.

`tracejit-compiler` supports only the two existing audited native templates.
It requires distinct same-family successful traces, an explicit reviewed input
contract, exact recorded-output replay when supplied, Guard counterexamples,
read-only capability audit and explicit human approval. No generated code,
arbitrary tool execution or background activation exists. Approval is a
process-local registry checked by direct VM calls; the original version-1 seeds remain
enabled as manually audited Gate 1 skills.

The CLI exposes `scan`, `compile`, `approve`, and `traces`. `scan --store` is
optional. A later CLI invocation using the same data directory can list the
stored trace summaries during their TTL. See `research/benchmarks/GATE2_PROTOCOL.md` for
human-labeled slicing metrics and the separate Baseline B cost decision.

## Gate 3 evolution

`tracejit-compiler::evolution` recompiles from the complete historical and new
trace sets. It never retains a prefix of a failed IR or installs a hot patch.
The record binds the complete samples, counterexamples, reviewed parameter
contract, policy and next immutable template version to candidate/evolution
hashes. Activation reruns compilation, replay, counterexamples, schema checks,
capability diffs and unseen-variant evaluation; the persisted report must match
that recomputation exactly. Regression failures, incomplete evidence, expanded
capabilities, invalid policies and prior activation reject release.

Generalization and over-specialization are held-out metrics, not implicit
success gates. An empty held-out set produces `null` rates. Inputs shared with
training reject the record. A failed unseen variant remains visible in the
report; experiments must freeze an acceptable threshold before evaluation.

Only the existing audited native operators execute. Evolved IR changes are
checked against those native declarations, so this workflow cannot manufacture
new operators, shell commands, writes or network access. The process-local
registry selects the latest active version. Persistent CLI and MCP execution count
Deopts; once the minimum sample count and configured threshold are reached,
that version becomes `quarantined` and is no longer exposed. Quarantine is not
automatically reversible. Activation, counters and quarantine survive process
and service restarts. Direct `run_fast` calls remain process-local for compiler
evaluation and unit tests.

The CLI adds `evolve`, `activate`, `health` and `quarantine`. An evolution record
contains redacted traces and must be treated as review data, not a public
artifact. MCP also exposes `jit_health` and `jit_quarantine`; activation remains
an explicit CLI operation requiring the record and named human approval. See
`research/benchmarks/GATE3_PROTOCOL.md` for evaluation requirements.

