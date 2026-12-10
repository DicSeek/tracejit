#[cfg(not(feature = "experimental"))]
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};
use serde_json::json;
use tracejit_vm::check::{Preset, check_ids, check_workspace};

#[cfg(feature = "experimental")]
mod experimental;
mod gate_compat;

const CONFIG_TEMPLATE: &str = r#"preset = "rust-personal"

[license]
spdx = "GPL-3.0-only"

[cargo]
require_lockfile = true

[ci]
# An empty list discovers workflows under .github/workflows.
required_workflows = []
required_triggers = ["push", "pull_request"]

[checks]
disable = []
"#;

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
    /// Print a starter .tracejit.toml configuration.
    Init,
    /// Serve MCP tools over stdio.
    Serve,
    /// Print a Git pre-push hook that runs tracejit check.
    Hook,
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
        Command::Init => print!("{CONFIG_TEMPLATE}"),
        Command::Serve => {
            #[cfg(not(feature = "experimental"))]
            tracejit_mcp::serve_check_stdio(&mut io::stdin().lock(), &mut io::stdout().lock())
                .map_err(anyhow::Error::msg)?;
            #[cfg(feature = "experimental")]
            experimental::serve(cli.data_dir.as_deref())?;
        }
        Command::Hook => println!("#!/bin/sh\nexec tracejit check"),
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
    match check_workspace(root, preset, selected) {
        Ok(report) => {
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("{}", report.text(verbose));
            }
            Ok(ExitCode::from(u8::from(!report.passed())))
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
