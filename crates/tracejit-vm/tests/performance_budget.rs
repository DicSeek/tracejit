use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use tracejit_vm::check::{CheckReport, Preset, check_ids, check_workspace};

const WARMUPS: usize = 3;
const SAMPLES: usize = 10;
const P95_BUDGET: Duration = Duration::from_millis(200);

#[test]
#[ignore = "run in Release with --ignored --nocapture --test-threads=1"]
fn rust_personal_performance_budget() {
    if cfg!(debug_assertions) {
        panic!("run the performance budget with --release");
    }
    let workspace = committed_workspace();
    let root = workspace.path();
    // The fixture configures a literal rule. The Release preset includes the
    // clean-worktree check. README links and Rust leftovers are opt-in.
    let mut expected: Vec<_> = check_ids()
        .filter(|id| {
            !matches!(
                *id,
                "docs.readme_links" | "git.clean_worktree" | "rust.leftovers"
            )
        })
        .collect();
    expected.sort_unstable();

    for _ in 0..WARMUPS {
        let report = check_workspace(root, None, None).expect("warmup check could not run");
        assert_all_passed(&report, &expected);
    }

    let measured = std::array::from_fn::<_, SAMPLES, _>(|_| {
        let started = Instant::now();
        let report = check_workspace(root, None, None);
        (started.elapsed(), report)
    });
    let samples = measured.each_ref().map(|(elapsed, _)| *elapsed);
    let mut sorted = samples;
    sorted.sort_unstable();
    let median = (sorted[SAMPLES / 2 - 1] + sorted[SAMPLES / 2]) / 2;
    // Nearest-rank p95 is the value at the one-based rank ceil(0.95 * n).
    let p95 = sorted[(95 * SAMPLES).div_ceil(100) - 1];
    let max = sorted[SAMPLES - 1];
    let ms = |duration: Duration| duration.as_secs_f64() * 1_000.0;
    println!("raw samples (ms): {:?}", samples.map(ms));
    println!(
        "median={:.6} ms, p95={:.6} ms, max={:.6} ms",
        ms(median),
        ms(p95),
        ms(max),
    );

    for (index, (_, report)) in measured.into_iter().enumerate() {
        let report = report.unwrap_or_else(|error| panic!("sample {}: {error}", index + 1));
        assert_all_passed(&report, &expected);
    }
    assert!(p95 < P95_BUDGET, "p95 {p95:?} must be under {P95_BUDGET:?}");
}

fn assert_all_passed(report: &CheckReport, expected: &[&str]) {
    assert_eq!(report.preset, Preset::RustPersonal);
    assert_eq!(report.checks_run, expected.len());
    let actual: Vec<_> = report.results.iter().map(|check| check.id).collect();
    assert_eq!(actual, expected);
    assert!(
        report.passed() && report.results.iter().all(|check| check.passed),
        "{}",
        report.text(true),
    );
}

fn committed_workspace() -> TempDir {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    for (path, contents) in [
        (
            "Cargo.toml",
            r#"[workspace]
members = ["crates/member"]
resolver = "3"

[workspace.package]
version = "0.1.0"
edition = "2024"
rust-version = "1.95"
license = "GPL-3.0-only"
repository = "https://example.invalid/budget-workspace"
readme = "README.md"
keywords = ["fixture"]
categories = ["development-tools"]

[workspace.dependencies]
budget-member = { path = "crates/member", version = "0.1.0" }

[package]
name = "budget-app"
description = "Performance fixture root package"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
repository.workspace = true
readme.workspace = true
keywords.workspace = true
categories.workspace = true

[dependencies]
budget-member.workspace = true
"#,
        ),
        (
            "crates/member/Cargo.toml",
            r#"[package]
name = "budget-member"
description = "Performance fixture member package"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
repository.workspace = true
readme.workspace = true
keywords.workspace = true
categories.workspace = true
"#,
        ),
        (
            "src/lib.rs",
            "pub fn value() -> u8 { budget_member::value() }\n",
        ),
        ("crates/member/src/lib.rs", "pub fn value() -> u8 { 1 }\n"),
        (
            "Cargo.lock",
            r#"version = 4

[[package]]
name = "budget-app"
version = "0.1.0"
dependencies = ["budget-member"]

[[package]]
name = "budget-member"
version = "0.1.0"
"#,
        ),
        ("LICENSE", include_str!("../../../LICENSE")),
        (
            "README.md",
            "# Budget fixture\n\nSee the [guide](docs/usage.md).\n",
        ),
        ("docs/usage.md", "# Usage\n\nRun `cargo test --locked`.\n"),
        ("rust-toolchain.toml", "[toolchain]\nchannel = '1.95.0'\n"),
        (
            ".github/workflows/ci.yml",
            r#"name: Verify
on: [push, pull_request]
jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          toolchain: '1.95.0'
      - run: cargo test --locked
"#,
        ),
        (
            ".tracejit.toml",
            r#"[ci]
required_workflows = ["ci.yml"]

[[ci.rules]]
id = "checkout"
file = ".github/workflows/ci.yml"
contains = ["uses: actions/checkout@v4"]
"#,
        ),
    ] {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    git(root, &["init", "--template="]);
    git(root, &["add", "--all"]);
    git(
        root,
        &[
            "-c",
            "user.name=Budget Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--no-gpg-sign",
            "-m",
            "Add performance fixture",
        ],
    );
    workspace
}

fn git(root: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    command
        .current_dir(root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join("nonexistent-gitconfig"))
        .env("GIT_ATTR_NOSYSTEM", "1")
        .args(args);
    for key in [
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        command.env_remove(key);
    }
    let output = command.output().unwrap();
    assert!(output.status.success(), "{command:?}: {output:?}");
}
