# tracejit

`tracejit` is a guarded, deterministic, read-only Agent
skill runtime for Codex CLI. It executes two manually audited Rust skills and
explicitly deopts when their applicability or execution contracts do not hold.
Gate 2 adds trace redaction, encrypted temporary storage, conservative slicing,
native-template replay and explicit candidate approval. It does **not** compile
arbitrary Agent sessions, execute shell commands, mutate
workspaces, or prove the correctness of a host's recovery response.

## P2 experiment archive

The December 2026 Codex pilot is archived for release review. Each applicable
case and arm has `N=5` runs (2 cold, 3 warm). The archive contains 110 Gate 1
samples, including 6 failures, and 6 real Codex rollouts for Gate 2/3.

- Environment, reproduction commands, and failure cases are in the
  [experiment report](docs/EXPERIMENTS_AND_FAILURES.md).
- Per-case distributions and amortized costs are in the
  [pilot summary](benchmarks/results/pilot-2026-12-06/summary.md).
- Run `python -B benchmarks/demo.py` with Git, Python 3.11+, and the locked
  release binary to exercise the runtime and lifecycle offline.
  [Demo source](benchmarks/demo.py)

## Build and run

Requires Rust 1.95 or newer. Windows and Unix are supported. SQLite is bundled.

```powershell
cargo test --workspace
cargo run -p tracejit -- run --skill rust_workspace_preflight --workspace-root . --params '{\"require_lockfile\":true}'
```

The workspace preflight covers workspace inheritance, member globs/excludes,
missing metadata, lockfile requirements, local path dependencies and declared
git dependencies. Non-Git repositories are reported explicitly. Business check
failures are valid `fast_result` reports, not deopts.

The CI skill checks GitHub Actions workflows, event triggers, and declarative
literal text rules. Example:

```powershell
cargo run -p tracejit -- run --skill repo_ci_compliance --workspace-root . --params @'
{
  "required_workflows": ["ci.yml"],
  "required_triggers": ["push", "pull_request"],
  "rules": [{"id":"test","file":".github/workflows/ci.yml","contains":["cargo test"]}]
}
'@
```

## Codex CLI MCP

Add the following to `.codex/config.toml`, replacing the executable path with an
absolute path produced by `cargo build -p tracejit`:

The same example is provided in `docs/codex-mcp.toml`.

```toml
[mcp_servers.tracejit]
command = 'D:\codex\tracejit\target\debug\tracejit.exe'
args = ['serve']
```

The server speaks MCP protocol `2025-06-18` over newline-delimited stdio
JSON-RPC. It exposes `jit_execute`, `jit_resume_deopt`, `jit_complete_deopt`,
`jit_health`, and `jit_quarantine`. Use `tracejit inspect` to print the complete
seed IR. Tickets, redacted telemetry, activation, health and quarantine default
to `%LOCALAPPDATA%\tracejit` on Windows
or `$XDG_STATE_HOME/tracejit` / `$HOME/.local/state/tracejit` elsewhere. Pass an
absolute `--data-dir` to use an isolated store. Set a fresh MCP server process
per Codex session; a ticket is bound to its initialize-scoped session.
CLI and MCP must use the same data directory to share deployment state.

```text
jit_execute -> fast_result | fallback_required | deopt_issued | execution_error
             | invalid_params | capability_denied
deopt_issued -> jit_resume_deopt -> host read-only recovery -> jit_complete_deopt
```

After a reviewed Gate 3 evolution, deploy and inspect it with:

```powershell
tracejit activate --record evolution/repo_ci_compliance/v2.json --approval approval.json --output activation.json
tracejit health repo_ci_compliance
tracejit quarantine repo_ci_compliance 2
```

`jit_health` accepts `{"skill_id":"repo_ci_compliance"}` and returns all
evolved versions. `jit_quarantine` additionally requires `version`; only
evolved versions can be quarantined. Manual and automatic quarantine persist,
and subsequent executions select the latest remaining active version or v1.

`resume` retries return the cached validated checkpoint for the same session.
`complete` is idempotent only for the same complete request body. A changed
request, another session, an invalid state, or an expired ticket is rejected.
Protocol errors have stable `code` values in `structuredContent`.

## Status and limits

- Gate 1 runtime, native skills, ticket persistence and integration tests,
  Gate 2 collection/candidate compilation, and Gate 3 evolution gates are
  implemented. Activation, health and quarantine are durable SQLite deployment
  state shared by independent CLI and MCP processes using one data directory;
  new native behavior still requires a source audit.
- `evolve` fully recompiles all historical and new traces. `activate` reruns
  those samples and counterexamples before admitting a version. Unseen variants
  must be disjoint from training samples; generalization and over-specialization
  rates are reported. Any capability expansion rejects activation. Evolved
  versions are quarantined at the configured Deopt threshold and sample window,
  exposing the latest healthy version instead.
- `scan` redacts a normalized trace or Codex JSONL and prints conservative
  slice suggestions. `compile` requires two distinct traces, a parameter
  contract and Guard counterexamples. `approve` requires a named reviewer.
  Only pre-audited native templates are executable; arbitrary tool graphs,
  shell commands, network access, writes and `SemanticHole` are rejected.
- `scan --store` uses an installation keyring and AES-256-GCM with a
  15-minute default TTL. Run `traces` with the same data directory to list
  unexpired summaries across CLI invocations and key rotations. See
  `docs/SECURITY.md` for the storage and cleanup policy.
- `RecoveryClosed` is not task success. Host outcome is stored separately;
  `oracle_validated` is only meaningful when an external benchmark Oracle ran.
- `cap-std` bounds VM file reads. `gix`, SQLite and key storage have separate
  path boundaries. This is not an operating-system security sandbox.
- Files larger than 4 MiB, unsafe paths, symlink traversal, invalid manifests,
  and unsupported dependency structures fail closed.
- Recovery detects recorded reads/globs and tracked Git status, not arbitrary
  changes or a host write performed after revalidation. TOCTOU remains.
- Existing tickets should be settled or abandoned before rotating HMAC keys.
- Gate 1 is recorded as `pilot_insufficient_n` against the formal `N=20`
  protocol. Its Guard suite passed, with 0 false Deopts across 12 normal
  variants and 0 silent incorrect results across 11 fault injections.
- Gates 2 and 3 are recorded as `failed`. Both audited templates exercised
  normalized replay and evolution. Gate 2 corpus labels and the Gate 2/3
  approval records lack human attestation.
- The pilot supports keeping the guarded runtime and deterministic read-only
  skills. Fast-path token savings on small workspaces remain unproven, and
  multi-turn checkpoint recovery had negative net token savings in this pilot.

## Development

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo build --release -p tracejit --locked
python -B benchmarks/check_licenses.py
python -B -m unittest discover -s benchmarks -p "test_*.py" -v
```

See `docs/ARCHITECTURE.md`, `docs/SECURITY.md`, and `docs/CARGO_SUPPORT.md` for
the precise contracts. The final engineering specification remains in
`tracejit-final-engineering-spec.md`.

Licensed under GNU GPL v3 only (`GPL-3.0-only`). See the
[project license](LICENSE) and [third-party license audit](docs/THIRD_PARTY_LICENSES.md).

