# Personal tool delivery

P0 reduces the default build and provides the current harness under
`research/benchmarks/`. The P1 scaffold exposes the native Cargo and GitHub
Actions checks through `tracejit check` and the read-only MCP tool
`tracejit_check`.

## Build measurements

The original P0 measurements used fresh target directories and cached registry
dependencies on Windows MSVC with Rust and Cargo 1.100.0. The baseline was
`0fc562f` and the P0 candidate was `1d96005`. Integration repeated the
dependency graph check on December 9, 2026.

| Measurement | Baseline | P0 candidate | Integrated |
| --- | ---: | ---: | ---: |
| Unique default build packages, including workspace crates | 247 | 179 | 180 |
| Unique third-party packages in that graph | 241 | 175 | 176 |

The package counts come from `cargo tree --offline --locked --edges normal,build
--prefix none --format '{p}'` after removing the repeat markers and deduplicating
package versions and sources. Integration added `glob 0.3.4` for Cargo-compatible
matching. The default graph excludes
`tracejit-ingest`, `tracejit-compiler`, `rusqlite`, `libsqlite3-sys`, `aes-gcm`,
`hkdf`, and `jsonschema`. The experimental CLI build includes those seven
packages and has 247 unique packages in its normal/build graph.

The original clean build timings for `cargo build --release --locked --offline`
were 149.50 s at the baseline and 62.22 s for the P0 candidate. The candidate's
warm median was 24.41 ms for `tracejit check --json` and 250.33 ms for the
baseline `tracejit-gate preflight` plus `tracejit-gate ci`. Each median used seven
samples after one warm-up and included process startup.

## Integration verification

On December 9, 2026, `git diff --binary` from `0fc562f` to `1d96005` passed
`git apply --check` and applied cleanly. Before the Cargo changes, comparison
through a temporary index matched candidate tree
`e135910da544efd5ee924cdefaf2f263f01ec1a9` with zero unexpected paths. HEAD
and the shared Git index matched the baseline after integration.

The candidate deleted 104 tracked files under `benchmarks/` as part of the
research move. All 104 files were restored to their baseline contents to meet
the integration path allowlist. CI and the current harness use the copies
under `research/benchmarks/`.

The locked, offline default and all-features workspace test runs passed on
Cargo 1.95.0 with 7 and 54 tests respectively. Formatting passed on 1.95.0
and 1.100.0. Default and all-features workspace Clippy passed on 1.95.0 with
`--all-targets -- -D warnings`. The locked, offline default and experimental release builds
passed on Cargo 1.100.0 using separate copies of the executables.

The workspace fixtures invoke `cargo metadata --offline --no-deps --format-version 1`
on Cargo 1.95.0 and 1.100.0. They compare member sets and cover literal
precedence and excludes, directory globbing, missing manifests, and transitive
path dependencies, including workspace-inherited and Windows absolute paths.
The experimental fixture verifies that a newly matched empty directory
invalidates the checkpoint read set.

The default binary exposed `check`, `list`, `init`, `serve`, and `hook`.
The default check passed 5/5. The release preset returned exit `1` for the dirty
worktree, with `git.clean_worktree` as its only failed check. The MCP stdio
server listed the single read-only `tracejit_check` tool and its five results
matched the CLI. The experimental server listed the five `jit_*` tools.

The existing `tracejit-gate preflight --license GPL-3.0-only` and
`tracejit-gate ci` both exited `0`. Preflight passed seven checks across six
members with the clean-worktree requirement disabled. CI passed the workflow
check and both trigger checks. The comparison script matched all five default
CLI results with the legacy gates.

The benchmark suite passed all 18 Python tests using the experimental release
binary. The locked license audit passed for six workspace crates and 276
third-party crate versions and scanned 17 Python files. See the
[third-party license audit](THIRD_PARTY_LICENSES.md).

Local verification ran on Windows MSVC. The CI workflow also targets Ubuntu.
Cargo remains authoritative for feature resolution, target availability, and
workspace selection outside the supplied root. Bounded traversal and
fail-closed inputs are detailed in the [Cargo support contract](CARGO_SUPPORT.md).

## Default checks

These notes reflect the December 9, 2026 P0/P1 integration baseline.

| Preset | Checks |
| --- | --- |
| `rust-personal` | Cargo preflight, lockfile presence and consistency, SPDX metadata, required workflow files and triggers |
| `ci` | Required workflow files and triggers |
| `release` | `rust-personal` checks plus `git.clean_worktree` |

`check` defaults to the current directory. Optional UTF-8 `.tracejit.toml`
configuration is limited to 4 MiB. Unknown fields, unknown check IDs, and
unreadable or unsupported inputs return exit `2`. A completed check with
policy failures returns `1`. A passing check returns `0`.

`tracejit list` prints the registered IDs. `tracejit init` and `tracejit hook`
print templates. The Git worktree check uses repository-local configuration
and returns exit `2` for repositories with configured Git filters or submodules.

P2-P4 subsequently added `cargo.msrv_consistency`, `ci.locked_flag`,
`license.text_present`, companion checks, and the quality suite. See the
[changelog](../CHANGELOG.md) and [quality guide](QUALITY.md).

## Research transition

The [pilot archive tag](https://github.com/DicSeek/tracejit/tree/research-pilot-2026-12)
points to `0fc562f` and contains all 79 archived result files. The
[benchmark harness](../research/benchmarks/README.md) contains the scripts,
fixtures, and protocols.

`cargo build --release --locked -p tracejit --features experimental --target-dir
target/experimental` builds the original CLI operations and five `jit_*` MCP
tools. Set `TRACEJIT_BIN` to that binary when running the existing
`tracejit-gate` wrapper. The [comparison script](../research/benchmarks/compare_gate.py)
compares the five default check results with the legacy `preflight` and `ci`
reports on this repository.
