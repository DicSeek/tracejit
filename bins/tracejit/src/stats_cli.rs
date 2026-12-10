use anyhow::Result;
use clap::Args;
use time::OffsetDateTime;
use tracejit_vm::stats::{MAX_STATS_DAYS, RunRecorder};

#[derive(Args)]
pub(crate) struct Stats {
    /// Number of 24-hour days to include.
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_STATS_DAYS)))]
    days: u32,
}

pub(crate) fn run(options: Stats) -> Result<()> {
    let days = options.days;
    let summary = RunRecorder::user_default()?.summarize(days, OffsetDateTime::now_utc())?;
    println!(
        "TraceJIT runs in the last {days} days\n  Passed: {}\n  Failed: {}\n  Errors: {}\n  Skipped: {}\n  Malformed records (all time): {}",
        summary.passed, summary.failed, summary.errors, summary.skipped, summary.malformed,
    );
    if !summary.failed_check_counts.is_empty() {
        println!("Failed checks by ID");
        for (id, count) in summary.failed_check_counts {
            println!("  {id}: {count}");
        }
    }
    Ok(())
}
