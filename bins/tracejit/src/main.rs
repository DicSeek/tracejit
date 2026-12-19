#[cfg(not(feature = "experimental"))]
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};
use serde_json::json;
use tracejit_vm::check::{Preset, check_and_record, check_ids};
use tracejit_vm::stats::RunSource;

#[cfg(feature = "experimental")]
mod experimental;
mod gate_compat;
mod hook;
mod init;
mod stats_cli;

#[derive(Parser)]
#[command(
    name = "tracejit",
    version,
    about = "Deterministic, read-only Rust repository checks",
    disable_help_subcommand = !cfg!(feature = "experimental")
)]
struct Cli {
    #[cfg(feature = "experimental")]
    #[arg(
        long,
        global = true,
        env = "TRACEJIT_DATA_DIR",
        help = "Absolute storage directory for tickets, telemetry, keys, and traces; defaults to the per-user state directory"
    )]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check a repository with its .tracejit.toml configuration.
    Check {
        #[arg(long, default_value = ".")]
        workspace_root: PathBuf,
        /// Override the configured preset (rust-personal, release, or ci).
        #[arg(long)]
        preset: Option<Preset>,
        /// Write the complete report as JSON.
        #[arg(long)]
        json: bool,
        /// Print every check and its diagnostics.
        #[arg(long)]
        verbose: bool,
        /// Run only this check ID. May be repeated.
        #[arg(long = "check", value_name = "ID")]
        checks: Vec<String>,
    },
    /// List available check IDs.
    List,
    /// Create .tracejit.toml or print an MCP configuration snippet.
    Init(init::Init),
    /// Serve MCP tools over stdio.
    Serve,
    /// Manage the TraceJIT Git pre-push hook.
    #[command(subcommand)]
    Hook(hook::Hook),
    /// Summarize local check run history.
    Stats(stats_cli::Stats),
    #[command(hide = true)]
    Gate(Box<gate_compat::Gate>),
    #[cfg(feature = "experimental")]
    #[command(flatten)]
    Experimental(experimental::Command),
}

fn main() -> Result<ExitCode> {
    if let Some(code) = gate_compat::run_shim() {
        return Ok(code);
    }
    let cli = Cli::parse();
    match cli.command {
        Command::Check {
            workspace_root,
            preset,
            json,
            verbose,
            checks,
        } => return check(&workspace_root, preset, &checks, json, verbose),
        Command::List => {
            for id in check_ids() {
                println!("{id}");
            }
        }
        Command::Init(options) => init::run(options)?,
        Command::Serve => {
            #[cfg(not(feature = "experimental"))]
            tracejit_mcp::serve_check_stdio(&mut io::stdin().lock(), &mut io::stdout().lock())
                .map_err(anyhow::Error::msg)?;
            #[cfg(feature = "experimental")]
            experimental::serve(cli.data_dir.as_deref())?;
        }
        Command::Hook(command) => return command.execute(),
        Command::Stats(options) => stats_cli::run(options)?,
        Command::Gate(gate) => return Ok(gate.run()),
        #[cfg(feature = "experimental")]
        Command::Experimental(command) => experimental::run(command, cli.data_dir.as_deref())?,
    }
    Ok(ExitCode::SUCCESS)
}

fn check(
    root: &Path,
    preset: Option<Preset>,
    checks: &[String],
    json: bool,
    verbose: bool,
) -> Result<ExitCode> {
    let selected = (!checks.is_empty()).then_some(checks);
    match check_and_record(root, preset, selected, "check", RunSource::Cli, None) {
        Ok(report) => {
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("{}", report.text(verbose));
            }
            Ok(ExitCode::from(if report.has_errors() {
                2
            } else if report.has_blocking() {
                1
            } else {
                0
            }))
        }
        Err(error) => {
            if json {
                println!("{}", json!({"status": "error", "error": error.to_string()}));
            } else {
                eprintln!("tracejit check: ERROR {error}");
            }
            Ok(ExitCode::from(2))
        }
    }
}
