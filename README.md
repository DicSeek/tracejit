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
cargo build --release --locked
./target/release/tracejit check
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
`.tracejit-ci.json` into TOML. By default,
`rust-personal` checks Cargo workspace metadata and dependencies, the lockfile,
GPL-3.0-only license declarations, and GitHub Actions workflows with `push` and
`pull_request` triggers. It discovers workflow files when `ci.required_workflows`
is omitted. The `ci` preset selects only the workflow checks. The `release` preset
also requires a clean Git worktree. `--preset` overrides the configured preset.

```toml
preset = "rust-personal"

[license]
spdx = "GPL-3.0-only"

[cargo]
require_lockfile = true

[ci]
required_workflows = ["ci.yml"]
required_triggers = ["push", "pull_request"]

[checks]
disable = []
```

`tracejit stats` summarizes the last 30 days of local runs. Use `--days N`
for a window of 1 to 365 days. Set `TRACEJIT_STATS_PATH` to an absolute path
to select a different history file.

## Git pre-push hook

Run `tracejit hook install` at the Git worktree root. Each hook command
also accepts `--workspace-root PATH`. The installer uses the common Git
hooks directory for regular and linked worktrees. An explicit `core.hooksPath`
must resolve to that directory without crossing symbolic links.

Git invokes `tracejit hook run` in the worktree being pushed. It runs the
`release` preset, uses the same exit codes as `tracejit check`, and records
one run in local stats. Set `TRACEJIT_SKIP=1` for a push to bypass the checks
and record a skip.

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

See the [delivery measurements](docs/PERSONAL_TOOL_DELIVERY.md),
[Cargo support contract](docs/CARGO_SUPPORT.md), and [security notes](docs/SECURITY.md).

Licensed under [GPL-3.0-only](LICENSE). See the [third-party license audit](docs/THIRD_PARTY_LICENSES.md).
