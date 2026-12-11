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
    let mut detected_license = None;
    let mut cargo_layout = None;
    let mut publishing_hint = None;
    if workspace.exists("Cargo.toml")? {
        let manifest = workspace.read("Cargo.toml")?;
        let document: toml::Value =
            toml::from_str(&manifest).context("Cargo.toml is not valid TOML")?;
        cargo_layout = Some(if document.get("workspace").is_some() {
            "Cargo workspace"
        } else if document.get("package").is_some() {
            "Cargo package"
        } else {
            "virtual or unsupported Cargo manifest"
        });
        let workspace_publish = document
            .get("workspace")
            .and_then(|workspace| workspace.get("package"))
            .and_then(|package| package.get("publish"))
            .and_then(toml::Value::as_bool);
        let package_publish = document
            .get("package")
            .and_then(|package| package.get("publish"))
            .and_then(toml::Value::as_bool);
        publishing_hint = match (workspace_publish, package_publish) {
            (Some(false), _) => Some("workspace package publishing defaults to disabled"),
            (_, Some(false)) => Some("root package is marked publish = false"),
            _ => None,
        };
        detected_license = document
            .get("workspace")
            .and_then(|workspace| workspace.get("package"))
            .and_then(|package| package.get("license"))
            .or_else(|| {
                document
                    .get("package")
                    .and_then(|package| package.get("license"))
            })
            .and_then(toml::Value::as_str)
            .map(str::to_owned);
        if let Some(license) = &detected_license {
            intended.license.spdx = license.clone();
        }
    }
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
    if let Some(layout) = cargo_layout {
        println!("Detected {layout}; publishing checks are resolved per crate.");
    } else {
        println!(
            "No Cargo.toml found; created generic defaults. Run init at the Cargo workspace root to detect its settings."
        );
    }
    if let Some(hint) = publishing_hint {
        println!("Detected {hint}.");
    }
    if let Some(license) = detected_license {
        println!("Using SPDX license {license} from Cargo.toml.");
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
