# tracejit

English | [简体中文](README.zh-CN.md)

[![CI](https://github.com/DicSeek/tracejit/actions/workflows/ci.yml/badge.svg)](https://github.com/DicSeek/tracejit/actions/workflows/ci.yml)
[![License GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-blue)](LICENSE)
[![Rust 1.95+](https://img.shields.io/badge/Rust-1.95%2B-orange)](https://www.rust-lang.org/)

`tracejit` runs deterministic, read-only checks on Rust workspaces and GitHub
Actions workflows. The CLI and the default MCP server share the same engine.

## Build and run

Use Rust 1.95 or newer. From the repository root, run the following commands.

```sh
cargo build --release --locked -p tracejit
./target/release/tracejit check --preset rust-personal
./target/release/tracejit check --preset ci
./target/release/tracejit list
```

On Windows, use `target\release\tracejit.exe`. Use `check --workspace-root PATH`
for another repository. `--json` prints the complete report and `--verbose`
prints each check and its diagnostics. Repeat `--check ID` to select specific
checks.

| Exit code | Meaning |
| --- | --- |
| `0` | All selected checks passed |
| `1` | One or more checks failed |
| `2` | Invalid configuration or the engine could not check the input |

## Repository configuration

`tracejit init` creates an optional `.tracejit.toml` at the workspace root.
Use `tracejit init --migrate` to copy CI settings and literal rules from
`.tracejit-ci.json` into TOML. The default `rust-personal` preset covers Cargo
preflight, the lockfile, workspace inheritance, dependency drift, MSRV consistency,
publishable path dependencies, release metadata completeness, license SPDX metadata
and text, CI workflow presence, triggers, `--locked`, and configured literal rules.
It flags Git-tracked files that contain private key headers, exceed size limits,
or are named `.env`. The `ci` preset selects the `ci.*` checks. The `release`
preset adds `git.clean_worktree` to `rust-personal`, requiring a clean Git worktree.
`--preset` overrides the configured preset. `tracejit list` prints all 17 check IDs.

```toml
preset = "rust-personal"

[license]
spdx = "GPL-3.0-only"

[cargo]
require_lockfile = true
msrv_consistency = true

[ci]
required_workflows = ["ci.yml"]
required_triggers = ["push", "pull_request"]
gate_scope_required_workflows = true
require_locked_flag = true

[[ci.rules]]
id = "locked-tests"
file = ".github/workflows/ci.yml"
contains = ["cargo test --locked"]
not_contains = ["continue-on-error: true"]

[checks]
disable = []
```

Omitting `ci.required_workflows` discovers workflows under `.github/workflows`.
With `required_workflows = []`, any discovered workflow satisfies the presence
check. In both cases, trigger and `--locked` checks cover all discovered workflows.
A nonempty list scopes those checks to the listed files. Omitting
`ci.required_triggers` defaults to `push` and `pull_request`. Set
`required_triggers = []` to clear the trigger requirements.
`ci.require_locked_flag` defaults to requiring `--locked` for direct `cargo build`,
`cargo test`, and `cargo clippy` commands in workflow steps.

Set `ci.gate_scope_required_workflows = true` to scope native Gate trigger checks
to a nonempty effective workflow list. TraceJIT uses this with `ci.yml` for formal
CI and gives `fuzz.yml` its own weekly and manual triggers.

Each `[[ci.rules]]` entry has a unique `id`, a workspace-relative `file`, and
at least one required (`contains`) or forbidden (`not_contains`) literal string.
`checks.disable` omits the listed IDs from presets and rejects explicit
`--check` requests for them.

`docs.readme_links` checks relative links in `README.md`. `rust.leftovers`
looks for `dbg!`, `todo!`, and `unimplemented!` in production Rust code. Both
are opt-in. Run them with `tracejit check --check docs.readme_links --check rust.leftovers`.

## Run statistics

`tracejit check`, native Gate, the MCP `tracejit_check` tool, and `tracejit hook run`
append a local JSONL record per run. Records include the UTC timestamp, workspace
path, mode, source, outcome, elapsed time, and failed check IDs. A write error
emits a warning and preserves the check outcome.

On Windows the first choice is `%LOCALAPPDATA%\tracejit\runs.jsonl`. The fallbacks
on Windows and the defaults elsewhere are `$XDG_STATE_HOME/tracejit/runs.jsonl`
followed by `$HOME/.local/state/tracejit/runs.jsonl`. Set `TRACEJIT_STATS_PATH` to
a nonempty absolute path to override it. `tracejit stats` summarizes the last
30 days of runs. Use `--days N` for a window of 1 to 365 days.

## Git pre-push hook

Run `tracejit hook install` at the Git worktree root. Each hook command
also accepts `--workspace-root PATH`. The installer uses the common Git
hooks directory for regular and linked worktrees. An explicit `core.hooksPath`
must resolve to that directory without crossing symbolic links.

Git invokes `tracejit hook run` in the worktree being pushed. It runs the
`release` preset, uses the same exit codes as `tracejit check`, and records
one run in local stats. The exact value `TRACEJIT_SKIP=1` skips checks for that
push and records `skipped` with reason code `TRACEJIT_SKIP`.

Repeated installation succeeds if the script matches byte for byte.
`tracejit hook uninstall` removes that exact script and leaves the hooks
directory in place. Both commands refuse an existing user hook or an edited
managed hook. The script uses the absolute path of the installing executable.

## MCP

`tracejit serve` exposes `tracejit_check` over stdio. Pass an absolute
`workspace_root` and optionally a `checks` array of IDs from `tracejit list`.
Run `tracejit init --mcp codex` or `tracejit init --mcp antigravity` to print
the configuration snippet for your client.
See the [Codex MCP configuration](docs/codex-mcp.toml).

## Research archive

Build with `--features experimental` to use the original `run`, `inspect`,
research commands, and `jit_*` tools. Use a separate target directory to keep
both binaries available.

```sh
cargo build --release --locked -p tracejit --features experimental --target-dir target/experimental
cargo test --workspace --all-features --locked
```

The [benchmark harness](research/benchmarks/README.md) includes instructions
for the offline demo. The [pilot archive tag](https://github.com/DicSeek/tracejit/tree/research-pilot-2026-12)
contains the [pilot results](https://github.com/DicSeek/tracejit/tree/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06).
The [experiment report](docs/EXPERIMENTS_AND_FAILURES.md) documents the findings.

See the [changelog](CHANGELOG.md), [quality checks and replay commands](docs/QUALITY.md),
[delivery measurements](docs/PERSONAL_TOOL_DELIVERY.md),
[Cargo support contract](docs/CARGO_SUPPORT.md), and [security notes](docs/SECURITY.md).

Licensed under [GPL-3.0-only](LICENSE). See the [third-party license audit](docs/THIRD_PARTY_LICENSES.md).
