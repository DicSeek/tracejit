# Cargo support contract

## Supported seed subset

- Root `[workspace]` with `members`, `exclude`, `[workspace.package]` version and
  license, and `[workspace.dependencies]` registry/path/git declarations.
- Root packages and member packages; member globs use `globset` syntax. Excludes
  are applied after member expansion. An empty virtual workspace deopts.
- `version.workspace = true` and `license.workspace = true`.
- Normal, development, build, target-specific and renamed dependencies.
- Semver matching against registry lock packages, including workspace-inherited
  dependency declarations.
- Local workspace members and declared local path packages have no `source` in
  the lockfile. They are not classified as registry or git dependencies merely
  because `source` is absent.

## Deliberate deopt cases

Malformed TOML, absent workspace configuration, unsupported tables, unsafe
member patterns, ambiguous source declarations, non-string source fields,
workspace dependency source overrides and invalid semver requirements all stop
the fast path. The implementation does not guess about unsupported syntax.

This seed is a release-policy preflight, not a replacement for Cargo's resolver:
it does not activate features, resolve a new dependency graph, evaluate target
availability, call the network, or decide which declared git dependency is
allowed by an organization. External git/path entries are reported for review.

