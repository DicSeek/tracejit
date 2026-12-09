# tracejit

English | [简体中文](README.zh-CN.md)

[![CI](https://github.com/DicSeek/tracejit/actions/workflows/ci.yml/badge.svg)](https://github.com/DicSeek/tracejit/actions/workflows/ci.yml)
[![License GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-blue)](LICENSE)
[![Rust 1.95+](https://img.shields.io/badge/Rust-1.95%2B-orange)](https://www.rust-lang.org/)

`tracejit` is a guarded, deterministic, read-only repository preflight and MCP
execution runtime for coding agents such as Codex CLI. It executes two audited
native Rust skills, `rust_workspace_preflight` and `repo_ci_compliance`.

Execution fails closed when a skill's applicability or execution checks fail.
The skill interface excludes shell execution and workspace mutation, and the
compiler rejects arbitrary tool graphs. An experimental pipeline adds trace
redaction, an encrypted vault, template-only evolution, and automatic quarantine.

## Architecture & Workspace

```mermaid
flowchart TD
    Agent["Coding agent"] --> Execute["jit_execute"]
    Execute -.-> VM["Read-only VM<br/>cap-std file reads and gix Git checks"]
    Execute --> Fast["fast_result"]
    Execute --> Fallback["fallback_required"]
    Execute --> Issued["deopt_issued"]
    Issued --> Resume["jit_resume_deopt"]
    Resume --> Host["Host read-only recovery"]
    Host --> Complete["jit_complete_deopt"]
    Complete --> Closed["recovery_closed"]
    Execute -.-> State[("SQLite<br/>Tickets, telemetry and deployment")]
    Resume -.-> State
    Complete -.-> State
```

`fast_result` carries a report even when a policy check fails.
`fallback_required` asks the host to start the check afresh. If a logical
checkpoint meets the reuse policy, `deopt_issued` opens ticketed recovery.

| Workspace member | Responsibility |
| --- | --- |
| [`tracejit-core`](crates/tracejit-core/) | Skill IR, protocol and recovery contracts, keyring, and deployment state |
| [`tracejit-vm`](crates/tracejit-vm/) | Native skill execution, bounded file reads, and workspace fingerprints |
| [`tracejit-mcp`](crates/tracejit-mcp/) | stdio MCP server, ticket recovery, and SQLite telemetry |
| [`tracejit-ingest`](crates/tracejit-ingest/) | Trace normalization, redaction, slice suggestions, and the encrypted vault |
| [`tracejit-compiler`](crates/tracejit-compiler/) | Audited-template compilation, replay, approval, and evolution checks |
| [`bins/tracejit`](bins/tracejit/) | CLI and MCP server entry point |

## Build & Quickstart

Build from the repository root with Rust 1.95 or newer. SQLite is bundled.

```sh
cargo build --workspace --locked --release
cargo test --workspace --locked
```

The release binary is `target/release/tracejit.exe` on Windows and
`target/release/tracejit` on Unix.

| Built-in skill | What it checks |
| --- | --- |
| `rust_workspace_preflight` | Git worktree state, Cargo member globs and excludes, inherited versions and licenses, lockfile policy, and declared path and Git dependencies |
| `repo_ci_compliance` | GitHub Actions workflow files, required triggers, and literal text rules |

On Unix, run both checks and inspect the built-in skill definitions.

```sh
./target/release/tracejit run --skill rust_workspace_preflight --workspace-root . \
  --params '{"require_lockfile":true}'
./target/release/tracejit run --skill repo_ci_compliance --workspace-root . \
  --params '{"required_workflows":["ci.yml"],"required_triggers":["push","pull_request"],"rules":[]}'
./target/release/tracejit inspect
```

In Windows PowerShell, use `--%` to preserve the JSON quotes.

```powershell
.\target\release\tracejit.exe --% run --skill rust_workspace_preflight --workspace-root . --params "{\"require_lockfile\":true}"
.\target\release\tracejit.exe --% run --skill repo_ci_compliance --workspace-root . --params "{\"required_workflows\":[\"ci.yml\"],\"required_triggers\":[\"push\",\"pull_request\"],\"rules\":[]}"
.\target\release\tracejit.exe inspect
```

With Git and Python 3.11+, run `python -B benchmarks/demo.py` after the release
build for an offline demo of execution, recovery, and the template lifecycle.

## Codex CLI MCP Integration

Add a server entry to Codex CLI's `.codex/config.toml` and replace the
placeholder with the absolute path to your release binary. The Windows
example also shows how to set `--data-dir`. [MCP configuration](docs/codex-mcp.toml)

```toml
[mcp_servers.tracejit]
command = '/path/to/tracejit/target/release/tracejit'
args = ['serve']
```

`tracejit serve` speaks MCP `2025-06-18` over newline-delimited stdio JSON-RPC.

| MCP tool | Behavior |
| --- | --- |
| `jit_execute` | Runs a built-in skill using `skill_id`, an absolute `workspace_root`, and skill-specific `params` |
| `jit_resume_deopt` | Validates a `ticket_id` and returns a logical checkpoint and remaining goals when the recorded dependencies still match |
| `jit_complete_deopt` | Rechecks recorded dependencies and settles the ticket with the host's reported outcome |
| `jit_health` | Lists persistent health and quarantine state for every evolved version of a `skill_id` as a JSON array in text content |
| `jit_quarantine` | Persistently quarantines an evolved `version` of a `skill_id` |

Start a fresh server process per Codex session. Each ticket is bound to
its `initialize`-scoped session, workspace, and skill. Eligible resume retries
return the cached validated checkpoint. Completion is idempotent for the same
request body after canonical serialization. Tool errors expose stable
`structuredContent.code` values such as `wrong_session`, `ticket_expired`,
`invalid_state`, and `conflicting_request`.

Use the same data directory for CLI and MCP to share SQLite state, keys, and
stored traces. An explicit `--data-dir` takes precedence over
`TRACEJIT_DATA_DIR`. The selected path must be absolute. By default, Windows uses
`%LOCALAPPDATA%\tracejit`. Unix uses `$XDG_STATE_HOME/tracejit` when
`XDG_STATE_HOME` is absolute, otherwise `$HOME/.local/state/tracejit`.
`LOCALAPPDATA` and the fallback `HOME` must be absolute when used.

## Trace Ingestion, Evolution & Quarantine (Experimental)

| Command | Purpose |
| --- | --- |
| `scan` | Normalizes and redacts a trace or Codex JSONL and suggests conservative slices. `--store` also saves an encrypted trace. |
| `traces` | Lists unexpired trace summaries from the same data directory. |
| `compile` | Replays at least two distinct successful traces from one task family against a pre-audited native template, with a reviewed parameter contract and guard counterexamples. |
| `approve` | Records named reviewer approval for a validated candidate. |
| `evolve` | Recompiles all historical and new samples into a new template version and can evaluate disjoint held-out variants. |
| `activate` | Revalidates the record, replay, and counterexamples and requires named approval before deployment. |
| `health` | Shows persistent execution counts, deopt rates, and evolved version state. |
| `quarantine` | Disables a specific evolved version in the shared store. |

The vault uses AES-256-GCM with a key derived from the installation keyring
and a default TTL of 15 minutes. Only pre-audited native templates can execute.
Capability expansion rejects activation. Once an evolved version reaches the
configured minimum sample count and deopt-rate threshold, automatic quarantine
makes subsequent runs select the latest remaining active version or the v1 seed.

## Security & Trust Boundary

- `cap-std` directory handles bound VM file reads to the workspace. `gix`
  discovers and checks the Git worktree separately. Its status checks can
  invoke external filters from trusted Git configuration. SQLite opens the
  configured local store, and the keyring keeps private key files separate
  from the database. These controls provide no OS sandbox.
- The VM enforces a 4 MiB limit per file and fails closed on unsafe paths,
  including path traversal and symlink escapes. It rejects symlinked file
  targets and skips symlink directories during discovery.
- Recovery revalidates recorded file reads, glob matches, and tracked Git
  status. A time-of-check/time-of-use (TOCTOU) window remains. The host must
  keep recovery read-only.
- `RecoveryClosed` records protocol settlement. Task success must be checked
  separately against the host's result. The host-reported `oracle_validated`
  outcome is meaningful only when an external benchmark oracle verified it.
- Settle or abandon outstanding tickets before rotating HMAC keys. Rotation
  retains historical keys. Revalidation fails closed if a ticket's key is
  unavailable.

## Pilot Results & Documentation

The December 2026 Codex pilot ran `N=5` per applicable case and arm (2 cold +
3 warm). It retained 110 Gate 1 samples, including 6 failures, and archived
6 real Codex rollouts for Gates 2 and 3.

- The Guard suite recorded 0 false deopts across 12 normal variants and
  0 silent incorrect results across 11 fault injections.
- Gate 1 was `pilot_insufficient_n` against the formal `N=20` protocol.
  Gates 2 and 3 were both `failed` and lacked human attestation of their
  approvals. Gate 2 also lacked human-reviewed corpus labels. The pilot
  exercised normalized replay and evolution for both audited templates.
- Fast-path token savings on small workspaces remain unproven. Multi-turn
  checkpoint recovery had negative net token savings in this pilot.

| Documentation | References |
| --- | --- |
| Pilot methods, results, and failures | [Experiment report](docs/EXPERIMENTS_AND_FAILURES.md) · [Pilot summary](benchmarks/results/pilot-2026-12-06/summary.md) |
| Runtime and support contracts | [Architecture](docs/ARCHITECTURE.md) · [Cargo support](docs/CARGO_SUPPORT.md) · [Security](docs/SECURITY.md) |
| Engineering and delivery | [Delivery report](docs/DELIVERY.md) · [Engineering specification](tracejit-final-engineering-spec.md) |

## Development & License

CI runs on Windows and Ubuntu with Rust 1.95.0 and Python 3.11. Use Bash for
the Python file glob. [CI workflow](.github/workflows/ci.yml)

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo build --release -p tracejit --locked
python -m py_compile benchmarks/*.py
python -B benchmarks/check_licenses.py
python -B -m unittest discover -s benchmarks -p "test_*.py" -v
```

Licensed under GNU GPL v3 only (`GPL-3.0-only`).
[Project license](LICENSE) · [Third-party license audit](docs/THIRD_PARTY_LICENSES.md)

