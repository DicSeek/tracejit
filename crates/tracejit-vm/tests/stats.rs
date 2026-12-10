use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::json;
use time::{Duration, OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
use tracejit_vm::stats::{
    MAX_STATS_DAYS, RunRecord, RunRecorder, RunSource, RunStatus, StatsError, StatsSummary,
};

const WORKER_COUNT: usize = 4;
const ROWS_PER_WORKER: usize = 24;

fn now() -> OffsetDateTime {
    OffsetDateTime::parse("2026-12-10T12:30:00.250000001Z", &Rfc3339).unwrap()
}

fn record(root: &Path, status: RunStatus, at: OffsetDateTime) -> RunRecord {
    RunRecord::new(root, "release", RunSource::Cli, status, 42, at).unwrap()
}

#[test]
fn injected_time_and_record_fields_match_the_wire_schema() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let mut row = RunRecord::new(
        root,
        "release",
        RunSource::Hook,
        RunStatus::Skipped,
        42,
        now().to_offset(UtcOffset::from_hms(5, 30, 0).unwrap()),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&row).unwrap(),
        json!({
            "schema_version": 1,
            "timestamp": "2026-12-10T12:30:00.250000001Z",
            "repository": root.display().to_string(),
            "mode": "release",
            "source": "hook",
            "status": "skipped",
            "failed_check_ids": [],
            "elapsed_ms": 42,
        })
    );
    row.reason_code = Some("TRACEJIT_SKIP".into());
    row.elapsed_ms = u128::MAX;
    let encoded = serde_json::to_vec(&row).unwrap();
    assert_eq!(serde_json::from_slice::<RunRecord>(&encoded).unwrap(), row);

    let path = root.join("nested/state/runs.jsonl");
    let recorder = RunRecorder::at(&path);
    recorder.append(&row).unwrap();
    let mut expected = encoded;
    expected.push(b'\n');
    assert_eq!(fs::read(path).unwrap(), expected);
    assert_eq!(recorder.summarize(1, now()).unwrap().skipped, 1);
}

#[test]
fn append_keeps_unterminated_history_byte_for_byte() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let prior = record(root, RunStatus::Passed, now());
    let encoded_prior = serde_json::to_vec(&prior).unwrap();
    let next = record(root, RunStatus::Error, now());
    let encoded_next = serde_json::to_vec(&next).unwrap();

    for (index, (tail, passed, malformed)) in [
        (encoded_prior.as_slice(), 1, 0),
        (b"{\"repository\":\"\xff".as_slice(), 0, 1),
    ]
    .into_iter()
    .enumerate()
    {
        let path = root.join(format!("runs-{index}.jsonl"));
        fs::write(&path, tail).unwrap();
        let recorder = RunRecorder::at(&path);
        recorder.append(&next).unwrap();
        let expected = [tail, b"\n", encoded_next.as_slice(), b"\n"].concat();
        assert_eq!(fs::read(&path).unwrap(), expected);
        assert_eq!(
            recorder.summarize(1, now()).unwrap(),
            StatsSummary {
                passed,
                errors: 1,
                malformed,
                ..StatsSummary::default()
            }
        );
        assert_eq!(fs::read(&path).unwrap(), expected);
    }
}

#[test]
fn summary_uses_inclusive_utc_bounds_and_counts_failed_runs_by_id() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let recorder = RunRecorder::at(root.join("runs.jsonl"));
    let start = now() - Duration::days(30);

    for (at, status, ids) in [
        (
            start - Duration::NANOSECOND,
            RunStatus::Failed,
            &["expired"][..],
        ),
        (
            start,
            RunStatus::Failed,
            &["ci.literal_rules", "cargo.lockfile", "ci.literal_rules"],
        ),
        (
            now() - Duration::HOUR,
            RunStatus::Failed,
            &["ci.literal_rules"],
        ),
        (now(), RunStatus::Passed, &[]),
        (now(), RunStatus::Error, &[]),
        (now(), RunStatus::Skipped, &[]),
        (now() + Duration::NANOSECOND, RunStatus::Failed, &["future"]),
    ] {
        let mut row = record(root, status, at);
        row.failed_check_ids = ids.iter().map(|id| id.to_string()).collect();
        recorder.append(&row).unwrap();
    }

    let now_in_other_offset = now().to_offset(UtcOffset::from_hms(-4, 0, 0).unwrap());
    assert_eq!(
        recorder.summarize(30, now_in_other_offset).unwrap(),
        StatsSummary {
            passed: 1,
            failed: 2,
            errors: 1,
            skipped: 1,
            malformed: 0,
            failed_check_counts: BTreeMap::from([
                ("cargo.lockfile".into(), 1),
                ("ci.literal_rules".into(), 2),
            ]),
        }
    );
}

#[test]
fn summary_streams_past_malformed_records_without_modifying_history() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let path = root.join("runs.jsonl");
    let row = record(root, RunStatus::Passed, now());
    let row_json = serde_json::to_value(&row).unwrap();
    let mut rows = Vec::new();
    for (key, value) in [
        ("schema_version", json!(2)),
        ("timestamp", json!("2026-02-30T12:30:00Z")),
        ("timestamp", json!("2026-12-10T13:30:00.250000001+01:00")),
        ("timestamp", json!("2026-12-10T12:30:00.250000001-00:00")),
        ("diagnostics", json!(["local diagnostic"])),
        ("source", json!("unknown")),
    ] {
        let mut malformed = row_json.clone();
        malformed[key] = value;
        serde_json::to_writer(&mut rows, &malformed).unwrap();
        rows.push(b'\n');
    }
    let positional = json!([
        1,
        row.timestamp,
        row.repository,
        "release",
        "cli",
        "passed",
        [],
        42,
        null
    ]);
    serde_json::to_writer(&mut rows, &positional).unwrap();
    rows.extend_from_slice(b"\n\n{invalid json}\n");

    let mut invalid_utf8 = serde_json::to_vec(&row).unwrap();
    let offset = invalid_utf8
        .windows(7)
        .position(|bytes| bytes == b"release")
        .unwrap();
    invalid_utf8[offset] = 0xff;
    rows.extend_from_slice(&invalid_utf8);
    rows.push(b'\n');

    // An otherwise valid JSON object with a very long tail is one malformed line.
    serde_json::to_writer(&mut rows, &row).unwrap();
    rows.resize(rows.len() + 1024 * 1024, b' ');
    rows.push(b'\n');
    let mut explicit_utc = row;
    explicit_utc.timestamp = "2026-12-10T12:30:00.250000001+00:00".into();
    serde_json::to_writer(&mut rows, &explicit_utc).unwrap();
    rows.extend_from_slice(b"\r\n{\"schema_version\":");
    fs::write(&path, &rows).unwrap();

    let summary = RunRecorder::at(&path).summarize(30, now()).unwrap();
    assert_eq!(
        summary,
        StatsSummary {
            passed: 1,
            malformed: 12,
            ..StatsSummary::default()
        }
    );
    assert_eq!(fs::read(&path).unwrap(), rows);
}

#[test]
fn missing_paths_unwritable_paths_and_invalid_windows() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let missing = root.join("missing/runs.jsonl");
    let recorder = RunRecorder::at(&missing);
    assert_eq!(
        recorder.summarize(MAX_STATS_DAYS, now()).unwrap(),
        StatsSummary::default()
    );
    assert!(!missing.parent().unwrap().exists());
    for days in [0, MAX_STATS_DAYS + 1, u32::MAX] {
        assert!(
            matches!(recorder.summarize(days, now()), Err(StatsError::InvalidDays(value)) if value == days)
        );
    }

    let expected = record(root, RunStatus::Passed, now());
    let blocked_parent = root.join("file");
    fs::write(&blocked_parent, b"preserve me").unwrap();
    assert!(matches!(
        RunRecorder::at(blocked_parent.join("runs.jsonl")).append(&expected),
        Err(StatsError::Io(_))
    ));
    assert_eq!(fs::read(blocked_parent).unwrap(), b"preserve me");
    assert!(matches!(
        RunRecorder::at(root).summarize(1, now()),
        Err(StatsError::Io(_))
    ));
}

#[test]
fn invalid_records_do_not_create_or_touch_history() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let path = root.join("runs.jsonl");
    let recorder = RunRecorder::at(&path);
    let mut row = record(root, RunStatus::Passed, now());
    row.schema_version = 2;
    assert!(matches!(
        recorder.append(&row),
        Err(StatsError::UnsupportedSchemaVersion(2))
    ));
    assert!(!path.exists());

    row.schema_version = 1;
    recorder.append(&row).unwrap();
    let old_bytes = fs::read(&path).unwrap();
    let timestamp = std::mem::replace(&mut row.timestamp, "2026-12-10T13:30:00+01:00".into());
    assert!(matches!(
        recorder.append(&row),
        Err(StatsError::InvalidTimestamp)
    ));
    row.timestamp = timestamp;
    let repository = std::mem::replace(&mut row.repository, "relative".into());
    assert!(matches!(
        recorder.append(&row),
        Err(StatsError::InvalidRepository)
    ));
    row.repository = repository;
    row.mode = "x".repeat(1024 * 1024);
    assert!(matches!(
        recorder.append(&row),
        Err(StatsError::OversizedRecord)
    ));
    assert_eq!(fs::read(path).unwrap(), old_bytes);
}

#[test]
fn parallel_appends_from_separate_processes_are_complete() {
    let fixture = tempfile::tempdir().unwrap();
    let path = fixture.path().join("runs.jsonl");
    let prefix = b"{\"schema_version\":";
    fs::write(&path, prefix).unwrap();
    let lock = File::options().read(true).write(true).open(&path).unwrap();
    lock.lock().unwrap();
    let executable = std::env::current_exe().unwrap();
    let children: Vec<_> = (0..WORKER_COUNT)
        .map(|index| {
            Command::new(&executable)
                .args(["--ignored", "--exact", "append_worker"])
                .env("TRACEJIT_TEST_APPEND_PATH", &path)
                .env("TRACEJIT_TEST_APPEND_WORKER", index.to_string())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    drop(lock);

    for child in children {
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "child {}\n{}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }
    let bytes = fs::read(&path).unwrap();
    let rows = bytes
        .strip_prefix(prefix)
        .unwrap()
        .strip_prefix(b"\n")
        .unwrap();
    assert!(rows.ends_with(b"\n"));
    let mut elapsed: Vec<_> = std::str::from_utf8(rows)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<RunRecord>(line).unwrap().elapsed_ms)
        .collect();
    elapsed.sort_unstable();
    let expected_count = WORKER_COUNT * ROWS_PER_WORKER;
    assert_eq!(elapsed, (0..expected_count as u128).collect::<Vec<_>>());
    assert_eq!(
        RunRecorder::at(path).summarize(1, now()).unwrap(),
        StatsSummary {
            passed: expected_count as u64,
            malformed: 1,
            ..StatsSummary::default()
        }
    );
}

#[test]
#[ignore = "invoked in child processes by the parallel append test"]
fn append_worker() {
    let Some(path) = std::env::var_os("TRACEJIT_TEST_APPEND_PATH").map(PathBuf::from) else {
        return;
    };
    let worker: usize = std::env::var("TRACEJIT_TEST_APPEND_WORKER")
        .unwrap()
        .parse()
        .unwrap();
    let mut row = record(path.parent().unwrap(), RunStatus::Passed, now());
    let recorder = RunRecorder::at(path);
    for index in 0..ROWS_PER_WORKER {
        row.elapsed_ms = (worker * ROWS_PER_WORKER + index) as u128;
        recorder.append(&row).unwrap();
    }
}
