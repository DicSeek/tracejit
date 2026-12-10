use std::io::{ErrorKind, Write};
use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use clap::{Args, ValueEnum};
use serde_json::json;
use tempfile::NamedTempFile;
use tracejit_vm::check::{
    CONFIG_FILE, CheckConfig, LEGACY_CONFIG_FILE, MigrationInput, load_migration_input,
    read_check_config,
};
use tracejit_vm::reader::ReadOnlyFs;

#[derive(Args)]
pub(crate) struct Init {
    /// Directory where .tracejit.toml will be created.
    #[arg(long, default_value = ".", value_name = "PATH")]
    workspace_root: PathBuf,
    /// Import CI settings from .tracejit-ci.json.
    #[arg(long)]
    migrate: bool,
    /// Print an MCP server entry for this client.
    #[arg(long, value_enum, conflicts_with = "migrate")]
    mcp: Option<McpClient>,
}

#[derive(Clone, Copy, ValueEnum)]
enum McpClient {
    Codex,
    Antigravity,
}

pub(crate) fn run(options: Init) -> Result<()> {
    if let Some(client) = options.mcp {
        return print_mcp_snippet(client);
    }

    let root = options.workspace_root.canonicalize().with_context(|| {
        format!(
            "cannot resolve workspace root {}",
            options.workspace_root.display()
        )
    })?;
    let mut workspace = ReadOnlyFs::open(&root)?;
    let mut intended = CheckConfig::default();
    let mut missing_legacy = false;
    if options.migrate {
        let MigrationInput {
            existing,
            legacy_ci,
        } = load_migration_input(&mut workspace)?;
        missing_legacy = legacy_ci.is_none();
        intended.ci = legacy_ci.unwrap_or_default();
        if let Some(existing) = existing {
            return confirm_migration(existing, &intended);
        }
    } else {
        ensure!(
            !workspace.exists(CONFIG_FILE)?,
            "{CONFIG_FILE} already exists"
        );
    }

    let serialized = toml::to_string(&intended).context("cannot serialize check configuration")?;
    let mut temporary =
        NamedTempFile::new_in(&root).context("cannot create temporary check configuration")?;
    temporary
        .write_all(serialized.as_bytes())
        .context("cannot write temporary check configuration")?;
    let temporary_name = temporary
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .context("invalid temporary configuration filename")?;
    // Apply the same file size limit and validation the published config will have.
    let validated = read_check_config(&mut workspace, temporary_name)
        .context("cannot validate serialized .tracejit.toml")?;
    ensure!(
        validated == intended,
        "serialized {CONFIG_FILE} changed the configuration"
    );
    temporary
        .as_file()
        .sync_all()
        .context("cannot sync temporary check configuration")?;

    match temporary.persist_noclobber(root.join(CONFIG_FILE)) {
        Ok(_) => {}
        Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
            drop(error);
            ensure!(options.migrate, "{CONFIG_FILE} already exists");
            return confirm_migration(read_check_config(&mut workspace, CONFIG_FILE)?, &intended);
        }
        Err(error) => return Err(error.error).context(format!("cannot publish {CONFIG_FILE}")),
    }

    if missing_legacy {
        println!("Created {CONFIG_FILE} with defaults because {LEGACY_CONFIG_FILE} is absent.");
    } else {
        println!("Created {CONFIG_FILE}.");
    }
    Ok(())
}

fn confirm_migration(existing: CheckConfig, intended: &CheckConfig) -> Result<()> {
    ensure!(
        &existing == intended,
        "configuration conflict in existing {CONFIG_FILE}: file differs from the intended migration"
    );
    println!("{CONFIG_FILE} already matches the intended migration.");
    Ok(())
}

fn print_mcp_snippet(client: McpClient) -> Result<()> {
    let executable = std::env::current_exe().context("cannot locate the tracejit executable")?;
    let command = executable
        .to_str()
        .context("tracejit executable path is not UTF-8")?;
    let server = json!({"command": command, "args": ["serve"]});
    let snippet = match client {
        McpClient::Codex => toml::to_string(&json!({"mcp_servers": {"tracejit": server}}))?,
        McpClient::Antigravity => {
            serde_json::to_string_pretty(&json!({"mcpServers": {"tracejit": server}}))?
        }
    };
    println!("{}", snippet.trim_end_matches('\n'));
    Ok(())
}
