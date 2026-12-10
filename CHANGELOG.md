# Changelog

## Unreleased

### Added

- Moved the original `run`, `inspect`, and research commands and the `jit_*`
  MCP tools behind the `experimental` feature. In the default build,
  `tracejit serve` exposes a single read-only MCP tool, `tracejit_check`.
- Added `tracejit check` and `tracejit list` to run and discover checks.
  `tracejit init` creates `.tracejit.toml`, and `tracejit init --migrate`
  imports CI settings and literal rules from `.tracejit-ci.json`.
  `tracejit hook` manages the Git pre-push hook, and `tracejit stats`
  summarizes local run history.
- Added the `rust-personal`, `release`, and `ci` presets. The `release` preset
  adds a clean-worktree check to `rust-personal`, and `ci` selects CI checks.
- Expanded checks with `license.text_present`, `cargo.workspace_inherit`,
  `cargo.msrv_consistency`, `cargo.dep_drift`, `cargo.path_dep_publishable`,
  `release.metadata_complete`, `ci.locked_flag`, and
  `git.no_large_or_secret_files`. The `docs.readme_links` and `rust.leftovers`
  checks are opt-in.
- Added path property tests, CLI output snapshot tests, a release performance
  budget test, and `cargo-fuzz` targets `cargo_manifest` and `workflow_yaml`.

### Fixed

- `ci.required_triggers` honors the native Gate workflow scope opt-in when
  `ci.yml` runs alongside a scheduled `fuzz.yml`. The regression is covered by
  `ci_scopes_triggers_only_when_toml_opts_in`.
- `cargo.preflight` resolves workspace members on Windows when path dependencies
  use 8.3 aliases such as `RUNNER~1` or mixed casing. `strip_workspace_prefix`
  in `crates/tracejit-vm/src/cargo.rs` compares canonicalized path ancestors
  with the canonical workspace root. The regression test
  `workspace_members_resolve_windows_short_paths_and_mixed_case` in
  `crates/tracejit-vm/tests/workspace_members.rs` covers both cases.

### False-positive regressions

1. Add a minimal fixture that reproduces the false positive and fails before the fix.
2. Apply the fix and verify that the fixture passes and a genuine violation still fails.
3. Record the check ID, trigger conditions, and regression test name here.
