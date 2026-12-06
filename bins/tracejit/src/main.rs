use std::io::{self, BufReader};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use tracejit_compiler::GuardCounterexample;
use tracejit_core::{CompleteRequest, ExecuteRequest, TicketRequest};
use tracejit_ingest::{TraceStoreConfig, TraceVault, ingest_file, slice};
use tracejit_mcp::Store;
use tracejit_mcp::security::Keyring;
use tracejit_vm::ir;

#[derive(Parser)]
#[command(
    name = "tracejit",
    version,
    about = "Guarded, read-only Agent trajectory runtime and audited compiler"
)]
struct Cli {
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
    #[command(about = "Execute a seed skill locally without issuing recovery tickets")]
    Run {
        #[arg(long)]
        skill: String,
        #[arg(long, default_value = ".")]
        workspace_root: PathBuf,
        #[arg(
            long,
            default_value = "{}",
            help = "JSON object matching the skill input schema"
        )]
        params: String,
    },
    #[command(about = "Serve MCP 2025-06-18 tools over newline-delimited stdio JSON-RPC")]
    Serve,
    #[command(about = "List the two built-in SkillIR definitions or print one complete IR")]
    Inspect { skill: Option<String> },
    #[command(about = "Inspect non-sensitive ticket metadata")]
    Ticket { ticket_id: String },
    #[command(about = "Run jit_resume_deopt for an explicitly supplied local session id")]
    Resume {
        ticket_id: String,
        session_id: String,
    },
    #[command(about = "Settle recovery using an explicitly supplied local session id")]
    Complete {
        ticket_id: String,
        session_id: String,
        outcome: String,
        result_summary: String,
    },
    #[command(about = "List redacted execution and recovery telemetry")]
    Telemetry,
    #[command(about = "Redact and conservatively slice a normalized trace or Codex JSONL")]
    Scan {
        #[arg(long)]
        trace: PathBuf,
        #[arg(
            long,
            help = "Also store an encrypted, TTL-bound trace for later invocations"
        )]
        store: bool,
    },
    #[command(about = "Compile at least two traces into an audited native-template candidate")]
    Compile {
        #[arg(long, required = true, num_args = 1..)]
        trace: Vec<PathBuf>,
        #[arg(long)]
        contract: PathBuf,
        #[arg(long)]
        counterexamples: PathBuf,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    #[command(about = "Fully recompile a skill from historical and new regression samples")]
    Evolve {
        #[arg(long, required = true, num_args = 1..)]
        historical: Vec<PathBuf>,
        #[arg(long, required = true, num_args = 1..)]
        new: Vec<PathBuf>,
        #[arg(long, num_args = 0..)]
        unseen: Vec<PathBuf>,
        #[arg(long)]
        contract: PathBuf,
        #[arg(long)]
        counterexamples: PathBuf,
        #[arg(long)]
        policy: Option<PathBuf>,
        #[arg(long)]
        output: PathBuf,
    },
    #[command(about = "Revalidate and activate a fully recompiled evolution candidate")]
    Activate {
        #[arg(long)]
        record: PathBuf,
        #[arg(long)]
        approval: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    #[command(about = "Report persistent evolved-version activation and execution health")]
    Health { skill: String },
    #[command(about = "Persistently stop exposing an evolved version to CLI and MCP")]
    Quarantine { skill: String, version: u32 },
    #[command(about = "Record explicit human approval for a validated candidate")]
    Approve {
        #[arg(long)]
        candidate: PathBuf,
        #[arg(long)]
        approval: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    #[command(about = "List unexpired encrypted traces in the local data directory")]
    Traces,
    #[command(about = "Rotate the active key for new fingerprints and stored traces")]
    RotateKey,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Run {
            skill,
            workspace_root,
            params,
        } => {
            let params =
                serde_json::from_str(&params).context("--params must be a valid JSON object")?;
            let mut store =
                Store::open(&data_dir(cli.data_dir.as_deref())?).map_err(anyhow::Error::msg)?;
            let result = store.execute(
                "cli-local",
                ExecuteRequest {
                    skill_id: skill,
                    workspace_root: workspace_root.to_string_lossy().into_owned(),
                    params,
                },
            );
            print_json(&serde_json::to_value(result)?)?;
        }
        Command::Serve => {
            let data_dir = data_dir(cli.data_dir.as_deref())?;
            let mut store = Store::open(&data_dir).map_err(anyhow::Error::msg)?;
            let stdin = io::stdin();
            let stdout = io::stdout();
            tracejit_mcp::serve_stdio(
                &mut store,
                &mut BufReader::new(stdin.lock()),
                &mut stdout.lock(),
            )
            .map_err(anyhow::Error::msg)?;
        }
        Command::Inspect { skill } => {
            let value = match skill {
                Some(skill) => serde_json::to_value(
                    tracejit_vm::registry::approved_skill(&skill)
                        .context("Unknown or unapproved skill")?,
                )?,
                None => serde_json::to_value(ir::all_skills())?,
            };
            print_json(&value)?;
        }
        Command::Ticket { ticket_id } => print_json(
            &Store::open(&data_dir(cli.data_dir.as_deref())?)
                .map_err(anyhow::Error::msg)?
                .inspect(&ticket_id)
                .map_err(anyhow::Error::msg)?,
        )?,
        Command::Resume {
            ticket_id,
            session_id,
        } => {
            let request = TicketRequest { ticket_id };
            let result = Store::open(&data_dir(cli.data_dir.as_deref())?)
                .map_err(anyhow::Error::msg)?
                .resume(&session_id, &request.ticket_id)
                .map_err(anyhow::Error::msg)?;
            print_json(&serde_json::to_value(result)?)?;
        }
        Command::Complete {
            ticket_id,
            session_id,
            outcome,
            result_summary,
        } => {
            let outcome = serde_json::from_value(Value::String(outcome)).context("outcome must be host_reported_completed, oracle_validated, host_reported_failed, or abandoned")?;
            let result = Store::open(&data_dir(cli.data_dir.as_deref())?)
                .map_err(anyhow::Error::msg)?
                .complete(
                    &session_id,
                    CompleteRequest {
                        ticket_id,
                        outcome,
                        result_summary,
                    },
                )
                .map_err(anyhow::Error::msg)?;
            print_json(&serde_json::to_value(result)?)?;
        }
        Command::Telemetry => print_json(&Value::Array(
            Store::open(&data_dir(cli.data_dir.as_deref())?)
                .map_err(anyhow::Error::msg)?
                .telemetry_rows()
                .map_err(anyhow::Error::msg)?,
        ))?,
        Command::Scan { trace, store } => {
            let trace = ingest_file(&trace).map_err(anyhow::Error::msg)?;
            let mut output = serde_json::to_value(slice(&trace))?;
            if store {
                let vault = open_trace_vault(&data_dir(cli.data_dir.as_deref())?)?;
                let summary = vault.insert(&trace).map_err(anyhow::Error::msg)?;
                output["encrypted_trace"] = serde_json::to_value(summary)?;
                output["storage_note"] = json!(
                    "Use traces with the same data directory to list the encrypted trace before it expires."
                );
            }
            print_json(&output)?;
        }
        Command::Compile {
            trace,
            contract,
            counterexamples,
            output,
        } => {
            let traces = trace
                .iter()
                .map(|path| ingest_file(path).map_err(anyhow::Error::msg))
                .collect::<Result<Vec<_>>>()?;
            let contract: tracejit_compiler::ParameterContract = read_json(&contract)?;
            let counterexamples: Vec<tracejit_compiler::GuardCounterexample> =
                read_json(&counterexamples)?;
            let candidate = tracejit_compiler::compile(&traces, contract, &counterexamples)
                .map_err(anyhow::Error::msg)?;
            if let Some(output) = output {
                tracejit_compiler::write_candidate(&candidate, &output)
                    .map_err(anyhow::Error::msg)?;
            }
            print_json(&serde_json::to_value(candidate)?)?;
        }
        Command::Approve {
            candidate,
            approval,
            output,
        } => {
            let activation = tracejit_compiler::approve(&candidate, &approval, &output)
                .map_err(anyhow::Error::msg)?;
            print_json(&serde_json::to_value(activation)?)?;
        }
        Command::Evolve {
            historical,
            new,
            unseen,
            contract,
            counterexamples,
            policy,
            output,
        } => {
            let outcome = tracejit_compiler::evolution::evolve_with_data_dir(
                &load_traces(&historical)?,
                &load_traces(&new)?,
                &load_traces(&unseen)?,
                read_json(&contract)?,
                &read_json::<Vec<GuardCounterexample>>(&counterexamples)?,
                policy
                    .as_deref()
                    .map(read_json)
                    .transpose()?
                    .unwrap_or_default(),
                &output,
                &data_dir(cli.data_dir.as_deref())?,
            )
            .map_err(anyhow::Error::msg)?;
            print_json(&json!({
                "record": outcome.path,
                "candidate": outcome.candidate,
                "report": outcome.report,
            }))?;
        }
        Command::Activate {
            record,
            approval,
            output,
        } => {
            let activation = tracejit_compiler::evolution::activate_evolution(
                &record,
                &approval,
                &output,
                &data_dir(cli.data_dir.as_deref())?,
            )
            .map_err(anyhow::Error::msg)?;
            print_json(&serde_json::to_value(activation)?)?;
        }
        Command::Health { skill } => {
            let health = tracejit_compiler::evolution::health_persistent(
                &skill,
                &data_dir(cli.data_dir.as_deref())?,
            )
            .map_err(anyhow::Error::msg)?;
            print_json(&serde_json::to_value(health)?)?;
        }
        Command::Quarantine { skill, version } => {
            let health = tracejit_compiler::evolution::quarantine(
                &skill,
                version,
                &data_dir(cli.data_dir.as_deref())?,
            )
            .map_err(anyhow::Error::msg)?;
            print_json(&serde_json::to_value(health)?)?;
        }
        Command::Traces => {
            let vault = open_trace_vault(&data_dir(cli.data_dir.as_deref())?)?;
            let listing = vault.list_with_diagnostics().map_err(anyhow::Error::msg)?;
            if listing.skipped != 0 {
                eprintln!(
                    "Skipped {} unreadable, malformed, or unauthenticated trace file(s).",
                    listing.skipped
                );
            }
            if listing.expiry_cleanup_failures != 0 {
                eprintln!(
                    "Could not remove {} expired trace file(s).",
                    listing.expiry_cleanup_failures
                );
            }
            print_json(&serde_json::to_value(listing.traces)?)?;
        }
        Command::RotateKey => {
            let directory = data_dir(cli.data_dir.as_deref())?.join("keys");
            let mut keys = Keyring::load_or_create(&directory).map_err(anyhow::Error::msg)?;
            let id = keys.rotate().map_err(anyhow::Error::msg)?;
            print_json(&json!({
                "active_key_id": id,
                "warning": "Settle or abandon outstanding tickets before rotating keys."
            }))?;
        }
    }
    Ok(())
}

fn data_dir(path: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = path {
        if !path.is_absolute() {
            anyhow::bail!("--data-dir must be an absolute path");
        }
        return Ok(path.into());
    }
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .context("LOCALAPPDATA must be absolute; pass --data-dir to override it")?;

    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local/state"))
        })
        .context("HOME or XDG_STATE_HOME must be absolute; pass --data-dir to override them")?;

    Ok(base.join("tracejit"))
}

fn open_trace_vault(data: &Path) -> Result<TraceVault> {
    TraceVault::open_with_keyring(
        &data.join("compile-traces"),
        &data.join("keys"),
        TraceStoreConfig::default().ttl,
    )
    .map_err(anyhow::Error::msg)
}

fn print_json(value: &Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = std::fs::read(path).with_context(|| format!("Cannot read {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("Invalid JSON in {}", path.display()))
}

fn load_traces(paths: &[PathBuf]) -> Result<Vec<tracejit_ingest::Trace>> {
    paths
        .iter()
        .map(|path| ingest_file(path).map_err(anyhow::Error::msg))
        .collect()
}
