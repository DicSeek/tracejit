# Quality checks

Run these commands from the repository root. The push and pull request CI matrix
pins Rust 1.95.0 and runs on Windows and Ubuntu.

## Path properties and output snapshots

```sh
cargo test -p tracejit-vm --locked --lib reader::path_properties -- --nocapture
INSTA_UPDATE=no cargo test -p tracejit --locked --test check_output
```

Run the snapshot test in PowerShell with the following environment setting.

```powershell
$env:INSTA_UPDATE = 'no'
cargo test -p tracejit --locked --test check_output
```

CI sets `INSTA_UPDATE=no` on both platforms. For an intentional update, run the
test with `INSTA_UPDATE=new` and review the pending snapshots with `cargo insta review`.

The path properties replay 128 cases per property with a fixed seed. Keep any
minimized proptest regression seed generated for a fix and add a named fixture
when the failure can be expressed as a small deterministic case.

## Release performance budget

```sh
cargo test -p tracejit-vm --release --locked --test performance_budget -- --ignored --nocapture --test-threads=1
```

The test warms a fixed workspace fixture three times and prints all ten measured
samples, median, p95, and maximum. The fixture must pass every configured default
check and its p95 must be under 200 ms. Keep the raw samples when investigating a
failure.

## Linux parser fuzz smoke

On Ubuntu with Rustup and a C++ compiler, build both targets and run 100
iterations per target using the committed seeds.

```bash
set -e
rustup toolchain install nightly-2026-11-26 --profile minimal
cargo +nightly-2026-11-26 install cargo-fuzz --version '=0.13.2' --locked
cargo +nightly-2026-11-26 metadata --manifest-path fuzz/Cargo.toml --locked --format-version 1 > /dev/null
for target in cargo_manifest workflow_yaml; do
  cargo +nightly-2026-11-26 fuzz build "$target"
  mkdir -p "fuzz/corpus/$target"
  cargo +nightly-2026-11-26 fuzz run "$target" "fuzz/corpus/$target" "fuzz/seeds/$target" -- \
    -runs=100 -timeout=5 -rss_limit_mb=2048 -max_len=65536
done
git diff --exit-code -- fuzz/Cargo.lock
```

To replay an individual seed, pass its file as the sole input.

```bash
cargo +nightly-2026-11-26 fuzz run cargo_manifest fuzz/seeds/cargo_manifest/invalid.toml
cargo +nightly-2026-11-26 fuzz run workflow_yaml fuzz/seeds/workflow_yaml/invalid.yml
```

Add small valid and invalid parser regression seeds under `fuzz/seeds/<target>/`.
Keep generated corpora and crash artifacts local. Reduce a crash to the smallest
reproducing input and add a deterministic regression fixture with the fix.

## Stage verification

Local Windows validation covers the path properties, CLI snapshots, release
performance budget, and TraceJIT self-checks.

GitHub Actions verification passed for the Windows and Ubuntu `tracejit-ci`
matrix and for a manual `parser-fuzz` run on Ubuntu 24.04 with
`smoke_only=true`. The manual run built both targets and ran 100 iterations
per target. Scheduled weekly runs and manual runs with the default
`smoke_only=false` run the same smoke test followed by up to 300 seconds of
fuzzing per target.
