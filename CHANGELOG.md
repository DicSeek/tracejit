# Changelog

## Unreleased

### Fixed

- `ci.required_triggers` honors the native Gate workflow scope opt-in when
  `ci.yml` runs alongside a scheduled `fuzz.yml`. The regression is covered by
  `ci_scopes_triggers_only_when_toml_opts_in`.

### False-positive regressions

1. Add a minimal fixture that reproduces the false positive and fails before the fix.
2. Apply the fix and verify that the fixture passes and a genuine violation still fails.
3. Record the check ID, trigger conditions, and regression test name here.
