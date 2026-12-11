use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand};
use tempfile::NamedTempFile;
use tracejit_vm::check::{Preset, check_and_record};
use tracejit_vm::git::{hook_worktree_root, pre_push_hooks_dir};
use tracejit_vm::stats::{RunSource, RunStatus, record_run};

const HOOK_NAME: &str = "pre-push";
const MODE: &str = "hook";

#[derive(Subcommand)]
pub(crate) enum Hook {
    /// Install the TraceJIT pre-push hook.
    Install(Workspace),
    /// Upgrade an exact older TraceJIT-managed pre-push hook.
    Upgrade(Workspace),
    /// Remove an exact copy of the installed TraceJIT hook.
    Uninstall(Workspace),
    /// Run the daily checks in the current Git worktree.
    Run(RunOptions),
}

#[derive(Args)]
pub(crate) struct RunOptions {
    /// Root of the Git worktree.
    #[arg(long, default_value = ".", value_name = "PATH")]
    workspace_root: PathBuf,
    /// Override the daily rust-personal preset (for example, release).
    #[arg(long, default_value = "rust-personal")]
    preset: Preset,
}

#[derive(Args)]
pub(crate) struct Workspace {
    /// Root of the Git worktree.
    #[arg(long, default_value = ".", value_name = "PATH")]
    workspace_root: PathBuf,
}

impl Hook {
    pub(crate) fn execute(self) -> Result<ExitCode> {
        match self {
            Self::Install(workspace) => install(&workspace.workspace_root)?,
            Self::Upgrade(workspace) => upgrade(&workspace.workspace_root)?,
            Self::Uninstall(workspace) => uninstall(&workspace.workspace_root)?,
            Self::Run(options) => return Ok(run(&options.workspace_root, options.preset)),
        }
        Ok(ExitCode::SUCCESS)
    }
}

fn install(root: &Path) -> Result<()> {
    let directory = pre_push_hooks_dir(root).map_err(anyhow::Error::msg)?;
    let hook = directory.join(HOOK_NAME);
    let script = managed_script()?;
    if hook_matches(&hook, &script)? {
        return Ok(());
    }

    match fs::create_dir(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error).context("cannot create the Git hooks directory"),
    }
    // Another installer may have just created the directory. Verify that the
    // destination is still safe before staging a file in it.
    ensure!(
        pre_push_hooks_dir(root).map_err(anyhow::Error::msg)? == directory,
        "Git hooks directory changed during installation"
    );
    let mut temporary =
        NamedTempFile::new_in(&directory).context("cannot stage the pre-push hook")?;
    temporary.write_all(&script)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    temporary.as_file().sync_all()?;

    match temporary.persist_noclobber(&hook) {
        Ok(_) => println!("Installed the TraceJIT pre-push hook."),
        Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
            ensure!(
                hook_matches(&hook, &script)?,
                "pre-push hook changed during installation"
            );
        }
        Err(error) => return Err(error.error).context("cannot publish the pre-push hook"),
    }
    Ok(())
}

fn upgrade(root: &Path) -> Result<()> {
    let directory = pre_push_hooks_dir(root).map_err(anyhow::Error::msg)?;
    let hook = directory.join(HOOK_NAME);
    let current = managed_script()?;
    let Some(existing) = existing_hook_bytes(&hook)? else {
        anyhow::bail!("no pre-push hook is installed");
    };
    if existing == current {
        println!("The TraceJIT pre-push hook is already current.");
        return Ok(());
    }
    let previous = managed_script_version(1)?;
    ensure!(
        existing == previous,
        "refusing to upgrade: pre-push is not an exact v1 TraceJIT-managed hook"
    );
    let permissions = fs::metadata(&hook)?.permissions();
    let mut temporary =
        NamedTempFile::new_in(&directory).context("cannot stage the upgraded pre-push hook")?;
    temporary.write_all(&current)?;
    temporary.as_file().set_permissions(permissions)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist(&hook)
        .map_err(|error| error.error)
        .context("cannot replace the managed pre-push hook")?;
    println!("Upgraded the TraceJIT pre-push hook.");
    Ok(())
}

fn uninstall(root: &Path) -> Result<()> {
    let directory = pre_push_hooks_dir(root).map_err(anyhow::Error::msg)?;
    let hook = directory.join(HOOK_NAME);
    if hook_matches(&hook, &managed_script()?)? {
        match fs::remove_file(hook) {
            Ok(()) => println!("Removed the TraceJIT pre-push hook."),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("cannot remove the pre-push hook"),
        }
    }
    Ok(())
}

// An exact byte match includes the shebang, version marker and executable path.
fn hook_matches(hook: &Path, expected: &[u8]) -> Result<bool> {
    let Some(actual) = existing_hook_bytes(hook)? else {
        return Ok(false);
    };
    ensure!(
        actual == expected,
        "pre-push hook conflict; the existing entry differs from the TraceJIT hook"
    );
    Ok(true)
}

fn existing_hook_bytes(hook: &Path) -> Result<Option<Vec<u8>>> {
    let metadata = match fs::symlink_metadata(hook) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("cannot inspect the existing pre-push hook"),
    };
    ensure!(
        !metadata.is_symlink(),
        "refusing a symbolic link at pre-push"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        ensure!(
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "refusing a reparse point at pre-push"
        );
    }
    ensure!(
        metadata.is_file(),
        "pre-push hook conflict; the existing entry differs from the TraceJIT hook"
    );
    let mut actual = Vec::with_capacity(metadata.len().min(1024 * 1024) as usize);
    File::open(hook)
        .context("cannot open the existing pre-push hook")?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut actual)?;
    ensure!(
        actual.len() <= 1024 * 1024,
        "pre-push hook conflict; the existing entry differs from the TraceJIT hook"
    );
    Ok(Some(actual))
}

fn managed_script() -> Result<Vec<u8>> {
    managed_script_version(2)
}

fn managed_script_version(version: u8) -> Result<Vec<u8>> {
    let executable = std::env::current_exe()
        .context("cannot locate the tracejit executable")?
        .into_os_string();
    let executable = shell_path(executable)?;
    let mut script = format!("#!/bin/sh\n# tracejit-managed-hook:v{version}\nexec '").into_bytes();
    for byte in executable {
        if byte == b'\'' {
            script.extend_from_slice(b"'\\''");
        } else {
            script.push(byte);
        }
    }
    script.extend_from_slice(b"' hook run\n");
    Ok(script)
}

fn shell_path(executable: OsString) -> Result<Vec<u8>> {
    #[cfg(windows)]
    let bytes = {
        let path = executable
            .to_str()
            .context("tracejit executable path cannot be represented in the Git shell")?;
        let normalized = if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
            format!("//{}", unc.replace('\\', "/"))
        } else {
            path.strip_prefix(r"\\?\")
                .unwrap_or(path)
                .replace('\\', "/")
        };
        normalized.into_bytes()
    };
    #[cfg(not(windows))]
    let bytes = executable.into_encoded_bytes();
    ensure!(
        !bytes.iter().any(|byte| matches!(byte, b'\r' | b'\n')),
        "tracejit executable path contains a line break"
    );
    Ok(bytes)
}

fn run(root: &Path, preset: Preset) -> ExitCode {
    let root = match hook_worktree_root(root) {
        Ok(root) => root,
        Err(error) => {
            record_run(None, None, MODE, RunSource::Hook, RunStatus::Error, 0, []);
            eprintln!("tracejit hook run: ERROR {error}");
            return ExitCode::from(2);
        }
    };
    if std::env::var_os("TRACEJIT_SKIP").as_deref() == Some(OsStr::new("1")) {
        record_run(
            None,
            Some(&root),
            MODE,
            RunSource::Hook,
            RunStatus::Skipped,
            0,
            [],
        );
        return ExitCode::SUCCESS;
    }

    match check_and_record(&root, Some(preset), None, MODE, RunSource::Hook, None) {
        Ok(report) => {
            println!("{}", report.text(false));
            ExitCode::from(if report.has_errors() {
                2
            } else if report.has_blocking() {
                1
            } else {
                0
            })
        }
        Err(error) => {
            eprintln!("tracejit hook run: ERROR {error}");
            ExitCode::from(2)
        }
    }
}
