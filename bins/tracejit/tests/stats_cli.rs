use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use time::{Duration, OffsetDateTime};
use tracejit_vm::stats::{MAX_STATS_DAYS, RunRecord, RunRecorder, RunSource, RunStatus};

fn stats(path: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tracejit"))
        .env("TRACEJIT_STATS_PATH", path)
        .arg("stats")
        .args(args)
        .output()
        .unwrap()
}

fn stdout(output: Output) -> String {
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .replace("\r\n", "\n")
}

#[test]
fn stats_defaults_to_30_days_and_reports_sorted_counts_without_writing() {
    let workspace = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let path = state.path().join("runs.jsonl");
    let recorder = RunRecorder::at(&path);
    let now = OffsetDateTime::now_utc();
    for (age, status, ids) in [
        (2, RunStatus::Passed, &[][..]),
        (
            2,
            RunStatus::Failed,
            &["ci.literal_rules", "cargo.lockfile", "ci.literal_rules"][..],
        ),
        (29, RunStatus::Failed, &["ci.literal_rules"][..]),
        (2, RunStatus::Error, &[][..]),
        (2, RunStatus::Skipped, &[][..]),
        (31, RunStatus::Passed, &[][..]),
        (-2, RunStatus::Passed, &[][..]),
    ] {
        let mut record = RunRecord::new(
            workspace.path(),
            "check",
            RunSource::Cli,
            status,
            0,
            now - Duration::days(age),
        )
        .unwrap();
        record.failed_check_ids = ids.iter().map(|id| (*id).into()).collect();
        recorder.append(&record).unwrap();
    }
    let mut original = fs::read(&path).unwrap();
    original.extend_from_slice(b"{unknown json}\n{\"schema_version\":2}\n");
    fs::write(&path, &original).unwrap();

    let default = stdout(stats(&path, &[]));
    assert_eq!(default, stdout(stats(&path, &["--days", "30"])));
    assert_eq!(
        default,
        concat!(
            "TraceJIT runs in the last 30 days\n",
            "  Passed: 1\n",
            "  Failed: 2\n",
            "  Errors: 1\n",
            "  Skipped: 1\n",
            "  Malformed records (all time): 2\n",
            "Failed checks by ID\n",
            "  cargo.lockfile: 1\n",
            "  ci.literal_rules: 2\n",
        )
    );
    let one_day = stdout(stats(&path, &["--days", "1"]));
    assert!(
        one_day.contains("Passed: 0\n  Failed: 0\n  Errors: 0\n  Skipped: 0"),
        "{one_day}"
    );
    assert!(one_day.contains("Malformed records (all time): 2"));
    assert!(!one_day.contains("ci.literal_rules"));
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn stats_validates_days_and_handles_absent_history() {
    let state = tempfile::tempdir().unwrap();
    let path = state.path().join("not-created/runs.jsonl");
    let max = MAX_STATS_DAYS.to_string();
    let too_large = (MAX_STATS_DAYS + 1).to_string();
    for days in ["-1", "0", &too_large, "999999999999999999999"] {
        let output = stats(&path, &[&format!("--days={days}")]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8(output.stderr).unwrap().contains("--days"));
    }

    let empty = stdout(stats(&path, &["--days", &max]));
    assert!(empty.contains(&format!("last {max} days")));
    assert!(empty.contains("Malformed records (all time): 0"));
    assert!(!path.parent().unwrap().exists());
}
