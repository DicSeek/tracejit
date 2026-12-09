# Cargo support contract

The default `tracejit check` engine reuses the seed workspace parser and reports
unsupported Cargo input as exit `2`. The experimental runtime returns the
corresponding applicability guard.

## Supported seed subset

- Root `[workspace]` with `members`, `exclude`, `[workspace.package]` version and
  license, and `[workspace.dependencies]` registry/path/git declarations.
- The root package participates implicitly. Literal `members` entries take
  precedence over `exclude`, whose entries are literal path prefixes. Member
  globs expand to directories, and each unexcluded match requires a `Cargo.toml`.
- Workspace membership follows local path dependencies transitively from the
  root package and each discovered member. Direct paths are relative to the
  declaring package. Inherited paths are relative to the workspace root.
- `version.workspace = true` and `license.workspace = true`.
- Normal, development, build, target-specific and renamed dependencies.
- Semver matching against registry lock packages, including workspace-inherited
  dependency declarations.
- Local workspace members and declared local path packages have no `source` in
  the lockfile. They are not classified as registry or git dependencies merely
  because `source` is absent.

## Deliberate deopt cases

Missing member manifests, member globs with no directory matches, empty virtual
workspaces and a second workspace root stop the fast path. Malformed TOML, absent
workspace configuration, unsupported tables, unsafe member paths and symlinks,
ambiguous source declarations, non-string source fields, workspace dependency
source overrides and invalid semver requirements also stop the fast path.

The preflight considers declared optional and target-specific path edges without
evaluating feature activation or target availability. Cargo remains responsible
for resolving dependencies. The preflight reports Git dependencies, excluded path
dependencies and paths outside the supplied root for review. The preflight
bounds directory walks and restricts manifest reads to the supplied root.

