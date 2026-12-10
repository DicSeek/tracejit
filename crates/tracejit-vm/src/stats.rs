//! Local, append-only run history shared by TraceJIT adapters.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

const SCHEMA_VERSION: u8 = 1;
const MAX_LINE_BYTES: usize = 256 * 1024;
// Reserved placeholder for an error before a canonical workspace was opened.
const UNRESOLVED_WORKSPACE: &str = if cfg!(windows) {
    r"\\tracejit\<unresolved-workspace>"
} else {
    "/<unresolved-workspace>"
};

/// Largest summary window, measured in 24-hour days.
pub const MAX_STATS_DAYS: u32 = 365;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunSource {
    Cli,
    Gate,
    Mcp,
    Hook,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Passed,
    Failed,
    Error,
    Skipped,
}

/// A versioned JSONL record with a UTC RFC 3339 timestamp and a local workspace path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunRecord {
    pub schema_version: u8,
    pub timestamp: String,
    pub repository: String,
    pub mode: String,
    pub source: RunSource,
    pub status: RunStatus,
    pub failed_check_ids: Vec<String>,
    pub elapsed_ms: u128,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
}

impl RunRecord {
    /// Build a version 1 record for an absolute workspace path. The supplied instant
    /// is converted to UTC and formatted as RFC 3339. Set failed check IDs and a
    /// stable reason code on the returned record as applicable.
    pub fn new(
        repository: impl AsRef<Path>,
        mode: impl Into<String>,
        source: RunSource,
        status: RunStatus,
        elapsed_ms: u128,
        now: OffsetDateTime,
    ) -> Result<Self, StatsError> {
        let timestamp = now
            .checked_to_offset(UtcOffset::UTC)
            .and_then(|utc| utc.format(&Rfc3339).ok())
            .ok_or(StatsError::InvalidTimestamp)?;
        Ok(Self {
            schema_version: SCHEMA_VERSION,
            timestamp,
            repository: repository.as_ref().display().to_string(),
            mode: mode.into(),
            source,
            status,
            failed_check_ids: Vec::new(),
            elapsed_ms,
            reason_code: None,
        })
    }

    fn utc_timestamp(&self) -> Result<OffsetDateTime, StatsError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(StatsError::UnsupportedSchemaVersion(self.schema_version));
        }
        let timestamp = OffsetDateTime::parse(&self.timestamp, &Rfc3339)
            .map_err(|_| StatsError::InvalidTimestamp)?;
        if !timestamp.offset().is_utc() || self.timestamp.ends_with("-00:00") {
            return Err(StatsError::InvalidTimestamp);
        }
        Ok(timestamp)
    }
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct StatsSummary {
    pub passed: u64,
    pub failed: u64,
    pub errors: u64,
    pub skipped: u64,
    /// Malformed lines anywhere in the file.
    pub malformed: u64,
    /// Number of failed runs containing each stable check ID.
    pub failed_check_counts: BTreeMap<String, u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum StatsError {
    #[error("TRACEJIT_STATS_PATH must be a nonempty absolute path")]
    InvalidOverride,
    #[error("could not resolve the stats file path; set TRACEJIT_STATS_PATH")]
    MissingDefaultPath,
    #[error("stats days must be between 1 and {MAX_STATS_DAYS} inclusive (got {0})")]
    InvalidDays(u32),
    #[error("unsupported run record schema version {0}")]
    UnsupportedSchemaVersion(u8),
    #[error("run record timestamp must be UTC RFC 3339")]
    InvalidTimestamp,
    #[error("run record repository must be an absolute workspace path")]
    InvalidRepository,
    #[error("run record exceeds {MAX_LINE_BYTES} bytes")]
    OversizedRecord,
    #[error("could not serialize run record: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("stats file I/O failed: {0}")]
    Io(#[from] io::Error),
}

pub struct RunRecorder {
    path: PathBuf,
}

/// Record an adapter's completed run without changing its outcome. `None` uses
/// the per-user recorder. A missing workspace is recorded without copying the
/// unvalidated path from the invocation.
pub fn record_run(
    recorder: Option<&RunRecorder>,
    workspace: Option<&Path>,
    mode: &'static str,
    source: RunSource,
    status: RunStatus,
    elapsed_ms: u128,
    failed_check_ids: impl IntoIterator<Item = &'static str>,
) {
    let result = (|| {
        let mut record = RunRecord::new(
            workspace.unwrap_or_else(|| Path::new(UNRESOLVED_WORKSPACE)),
            mode,
            source,
            status,
            elapsed_ms,
            OffsetDateTime::now_utc(),
        )?;
        if status == RunStatus::Failed {
            record.failed_check_ids = failed_check_ids.into_iter().map(str::to_owned).collect();
            record.failed_check_ids.sort_unstable();
            record.failed_check_ids.dedup();
        }
        if source == RunSource::Hook && status == RunStatus::Skipped {
            record.reason_code = Some("TRACEJIT_SKIP".into());
        }
        match recorder {
            Some(recorder) => recorder.append(&record),
            None => RunRecorder::user_default()?.append(&record),
        }
    })();
    if let Err(error) = result {
        let _ = writeln!(
            io::stderr().lock(),
            "tracejit: warning: could not record run stats: {error}"
        );
    }
}

impl RunRecorder {
    /// Use an explicit path. The file is opened when an operation is requested.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Resolve the per-user JSONL path. A set `TRACEJIT_STATS_PATH` must be
    /// a nonempty absolute path. Otherwise use `tracejit/runs.jsonl` under the
    /// first available absolute directory among `%LOCALAPPDATA%` on Windows,
    /// `$XDG_STATE_HOME`, and `$HOME/.local/state`.
    pub fn user_default() -> Result<Self, StatsError> {
        resolve_path(cfg!(windows), |name| std::env::var_os(name).map(Into::into)).map(Self::at)
    }

    /// Append one validated record under an exclusive file lock. The parent
    /// directory is created as needed. Existing bytes are preserved, with an LF
    /// added if necessary to separate the new record from the prior line.
    /// Adapters can handle errors here independently of the run's outcome.
    pub fn append(&self, record: &RunRecord) -> Result<(), StatsError> {
        record.utc_timestamp()?;
        if !Path::new(&record.repository).is_absolute() {
            return Err(StatsError::InvalidRepository);
        }
        let mut line = serde_json::to_vec(record)?;
        if line.len() > MAX_LINE_BYTES {
            return Err(StatsError::OversizedRecord);
        }
        line.push(b'\n');

        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = File::options()
            .read(true)
            .append(true)
            .create(true)
            .open(&self.path)?;
        file.lock()?;
        if file.metadata()?.len() != 0 {
            file.seek(SeekFrom::End(-1))?;
            let mut last_byte = [0];
            file.read_exact(&mut last_byte)?;
            if last_byte[0] != b'\n' {
                file.write_all(b"\n")?;
            }
        }
        file.write_all(&line)?;
        Ok(())
    }

    /// Stream locked history for the inclusive UTC window `[now - days * 24h, now]`.
    /// `days` is in `1..=MAX_STATS_DAYS`. An absent file yields a zero summary.
    /// Lines longer than 256 KiB (excluding LF) are skipped without buffering the
    /// rest of the line. Those lines and lines with invalid UTF-8, JSON, schema,
    /// or UTC timestamps count as malformed.
    pub fn summarize(&self, days: u32, now: OffsetDateTime) -> Result<StatsSummary, StatsError> {
        if !(1..=MAX_STATS_DAYS).contains(&days) {
            return Err(StatsError::InvalidDays(days));
        }
        let mut summary = StatsSummary::default();
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(summary),
            Err(error) => return Err(error.into()),
        };
        file.lock_shared()?;
        let end = now.unix_timestamp_nanos();
        let window = end - Duration::days(i64::from(days)).whole_nanoseconds()..=end;
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        loop {
            line.clear();
            let len = reader
                .by_ref()
                .take((MAX_LINE_BYTES + 1) as u64)
                .read_until(b'\n', &mut line)?;
            if len == 0 {
                return Ok(summary);
            }
            if len > MAX_LINE_BYTES && !line.ends_with(b"\n") {
                reader.skip_until(b'\n')?;
                summary.malformed += 1;
                continue;
            }
            let Some((mut record, timestamp)) = parse_line(&line) else {
                summary.malformed += 1;
                continue;
            };
            if !window.contains(&timestamp.unix_timestamp_nanos()) {
                continue;
            }
            match record.status {
                RunStatus::Passed => summary.passed += 1,
                RunStatus::Failed => {
                    summary.failed += 1;
                    record.failed_check_ids.sort_unstable();
                    record.failed_check_ids.dedup();
                    for id in record.failed_check_ids {
                        *summary.failed_check_counts.entry(id).or_default() += 1;
                    }
                }
                RunStatus::Error => summary.errors += 1,
                RunStatus::Skipped => summary.skipped += 1,
            }
        }
    }
}

fn parse_line(line: &[u8]) -> Option<(RunRecord, OffsetDateTime)> {
    let text = std::str::from_utf8(line).ok()?;
    // Serde can deserialize structs from positional arrays as well as objects.
    if !text.trim_start().starts_with('{') {
        return None;
    }
    let record: RunRecord = serde_json::from_str(text).ok()?;
    let timestamp = record.utc_timestamp().ok()?;
    Some((record, timestamp))
}

fn resolve_path(
    windows: bool,
    env_path: impl Fn(&str) -> Option<PathBuf>,
) -> Result<PathBuf, StatsError> {
    if let Some(path) = env_path("TRACEJIT_STATS_PATH") {
        return if path.is_absolute() {
            Ok(path)
        } else {
            Err(StatsError::InvalidOverride)
        };
    }

    let absolute = |name| env_path(name).filter(|path| path.is_absolute());
    let local_app_data = if windows {
        absolute("LOCALAPPDATA")
    } else {
        None
    };
    let directory = local_app_data
        .or_else(|| absolute("XDG_STATE_HOME"))
        .or_else(|| absolute("HOME").map(|home| home.join(".local/state")))
        .ok_or(StatsError::MissingDefaultPath)?;
    Ok(directory.join("tracejit/runs.jsonl"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_path_resolution_uses_injected_values() {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("local");
        let xdg = dir.path().join("xdg");
        let home = dir.path().join("home");
        let values = |name: &str| match name {
            "LOCALAPPDATA" => Some(local.clone()),
            "XDG_STATE_HOME" => Some(xdg.clone()),
            "HOME" => Some(home.clone()),
            _ => None,
        };
        assert_eq!(
            resolve_path(true, values).unwrap(),
            local.join("tracejit/runs.jsonl")
        );
        assert_eq!(
            resolve_path(false, values).unwrap(),
            xdg.join("tracejit/runs.jsonl")
        );
        assert_eq!(
            resolve_path(true, |name| match name {
                "LOCALAPPDATA" => Some(PathBuf::new()),
                _ => values(name),
            })
            .unwrap(),
            xdg.join("tracejit/runs.jsonl")
        );
        assert_eq!(
            resolve_path(true, |name| match name {
                "XDG_STATE_HOME" => Some(PathBuf::from("relative")),
                "HOME" => Some(home.clone()),
                _ => None,
            })
            .unwrap(),
            home.join(".local/state/tracejit/runs.jsonl")
        );
        assert!(matches!(
            resolve_path(true, |_| None),
            Err(StatsError::MissingDefaultPath)
        ));

        let override_path = dir.path().join("isolated.jsonl");
        assert_eq!(
            resolve_path(true, |name| match name {
                "TRACEJIT_STATS_PATH" => Some(override_path.clone()),
                _ => values(name),
            })
            .unwrap(),
            override_path
        );
        for invalid in [PathBuf::new(), PathBuf::from("relative.jsonl")] {
            assert!(matches!(
                resolve_path(true, |name| match name {
                    "TRACEJIT_STATS_PATH" => Some(invalid.clone()),
                    _ => values(name),
                }),
                Err(StatsError::InvalidOverride)
            ));
        }
    }
}
