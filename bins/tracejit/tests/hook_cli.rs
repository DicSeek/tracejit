use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;
use tracejit_vm::check::check_ids;
use tracejit_vm::stats::{RunRecord, RunSource, RunStatus};

const BIN: &str = env!("CARGO_BIN_EXE_tracejit");
const MARKER: &str = "# tracejit-managed-hook:v2";

struct Fixture {
    directory: TempDir,
    root: PathBuf,
    stats: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("work tree");
        fs::create_dir(&root).unwrap();
        let stats = directory.path().join("runs.jsonl");
        let fixture = Self {
            directory,
            root,
            stats,
        };
        success(fixture.git(&fixture.root).args(["init", "--template="]));
        fixture
    }

    fn command(&self, program: impl AsRef<std::ffi::OsStr>, cwd: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(cwd)
            .env("TRACEJIT_STATS_PATH", &self.stats)
            .env_remove("TRACEJIT_SKIP")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.directory.path().join("gitconfig"));
        for key in [
            "GIT_CONFIG",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_PARAMETERS",
            "GIT_DIR",
            "GIT_COMMON_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        ] {
            command.env_remove(key);
        }
        command
    }

    fn git(&self, cwd: &Path) -> Command {
        self.command("git", cwd)
    }

    fn hook(&self, action: &str) -> Command {
        let mut command = self.command(BIN, &self.root);
        command.args(["hook", action]);
        command
    }

    fn hook_path(&self) -> PathBuf {
        self.root.join(".git/hooks/pre-push")
    }

    fn prepare_release(&self) {
        let workflow = self.root.join(".github/workflows/ci.yml");
        fs::create_dir_all(workflow.parent().unwrap()).unwrap();
        fs::write(workflow, "on: [push, pull_request]\njobs: {}\n").unwrap();
        let checked = [
            "ci.required_workflows",
            "ci.required_triggers",
            "git.clean_worktree",
        ];
        let disabled = check_ids()
            .filter(|id| !checked.contains(id))
            .collect::<Vec<_>>();
        fs::write(
            self.root.join(".tracejit.toml"),
            format!("preset = 'ci'\n[checks]\ndisable = {disabled:?}\n"),
        )
        .unwrap();
        success(self.git(&self.root).args(["add", "."]));
        success(self.git(&self.root).args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-m",
            "Initial fixture",
        ]));
    }

    fn records(&self) -> Vec<RunRecord> {
        fs::read_to_string(&self.stats)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

fn success(command: &mut Command) -> Output {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{command:?}: {output:?}");
    output
}

fn rejected(command: &mut Command, message: &str) {
    let output = command.output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && stderr.contains(message),
        "{command:?}: {output:?}"
    );
}

fn snapshot(path: &Path) -> (Vec<u8>, fs::Permissions, std::time::SystemTime) {
    let metadata = fs::metadata(path).unwrap();
    (
        fs::read(path).unwrap(),
        metadata.permissions(),
        metadata.modified().unwrap(),
    )
}

#[test]
fn lifecycle_is_idempotent_and_git_runs_the_quoted_executable() {
    let fixture = Fixture::new();
    fixture.prepare_release();
    let folder = if cfg!(windows) {
        "tools with 'quotes' and $ café"
    } else {
        r#"tools with 'quotes', \ " and $ café"#
    };
    let tool_dir = fixture.directory.path().join(folder);
    fs::create_dir(&tool_dir).unwrap();
    let exe = tool_dir.join(Path::new(BIN).file_name().unwrap());
    fs::copy(BIN, &exe).unwrap();
    let manage = |action: &str| {
        let mut command = fixture.command(&exe, fixture.directory.path());
        command.args(["hook", action, "--workspace-root", "work tree/."]);
        command
    };
    let hook = fixture.hook_path();
    success(&mut manage("uninstall"));
    assert!(!hook.parent().unwrap().exists());
    success(&mut manage("install"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&hook).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }
    let installed = snapshot(&hook);
    let script = std::str::from_utf8(&installed.0).unwrap();
    assert!(script.starts_with(&format!("#!/bin/sh\n{MARKER}\nexec '")));
    assert!(script.ends_with("' hook run\n") && !script.contains('\r'));
    assert_eq!(script.lines().count(), 3);
    #[cfg(windows)]
    assert!(!script.contains(r"\tools"), "{script}");

    success(&mut manage("install"));
    assert_eq!(snapshot(&hook), installed);
    let output = success(fixture.git(&fixture.root).args(["hook", "run", "pre-push"]));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("TraceJIT ·")
            || String::from_utf8_lossy(&output.stdout).contains("TraceJIT ·"),
        "{output:?}"
    );
    let records = fixture.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].status, RunStatus::Passed);
    assert_eq!(
        Path::new(&records[0].repository),
        fixture.root.canonicalize().unwrap()
    );

    success(&mut manage("uninstall"));
    success(&mut manage("uninstall"));
    assert!(hook.parent().unwrap().is_dir());
    assert!(!hook.exists());
    assert_eq!(fixture.records(), records);
}

#[test]
fn existing_hooks_keep_their_contents_permissions_and_mtime() {
    let fixture = Fixture::new();
    let hook = fixture.hook_path();
    success(&mut fixture.hook("install"));
    let managed = fs::read_to_string(&hook).unwrap();
    let edited = managed.replace("hook run", "hook xxx");
    let different_version = managed.replace("tracejit-managed-hook:v2", "tracejit-managed-hook:v3");
    for script in ["#!/bin/sh\nexit 0\n", &edited, &different_version] {
        fs::write(&hook, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o640)).unwrap();
        }
        let original = snapshot(&hook);
        for action in ["install", "uninstall"] {
            rejected(&mut fixture.hook(action), "pre-push hook conflict");
            assert_eq!(snapshot(&hook), original);
        }
    }
    assert!(!fixture.stats.exists());
}

#[test]
fn explicit_upgrade_replaces_only_the_exact_previous_managed_hook() {
    let fixture = Fixture::new();
    success(&mut fixture.hook("install"));
    let hook = fixture.hook_path();
    let current = fs::read_to_string(&hook).unwrap();
    let previous = current.replace("tracejit-managed-hook:v2", "tracejit-managed-hook:v1");
    fs::write(&hook, previous).unwrap();
    success(&mut fixture.hook("upgrade"));
    assert_eq!(fs::read_to_string(hook).unwrap(), current);

    let edited = current.replace("hook run", "hook changed");
    fs::write(fixture.hook_path(), edited).unwrap();
    rejected(&mut fixture.hook("upgrade"), "not an exact v1");
}

#[test]
fn linked_worktree_uses_the_common_hook_and_checks_its_own_root() {
    let fixture = Fixture::new();
    fixture.prepare_release();
    let linked = fixture.directory.path().join("linked worktree");
    success(
        fixture
            .git(&fixture.root)
            .args(["worktree", "add", "--detach"])
            .arg(&linked),
    );
    let manage = |action: &str| {
        let mut command = fixture.command(BIN, &linked);
        command.args(["hook", action]);
        command
    };
    success(
        fixture
            .git(&linked)
            .args(["config", "extensions.worktreeConfig", "true"]),
    );
    success(
        fixture
            .git(&linked)
            .args(["config", "--worktree", "core.hooksPath", "custom-hooks"]),
    );
    rejected(&mut manage("install"), "Unsupported core.hooksPath");
    success(
        fixture
            .git(&linked)
            .args(["config", "--worktree", "--unset", "core.hooksPath"]),
    );
    success(&mut manage("install"));
    let hook = fixture.hook_path();
    let installed = snapshot(&hook);
    success(&mut fixture.hook("install"));
    assert_eq!(snapshot(&hook), installed);
    let git_dir = success(
        fixture
            .git(&linked)
            .args(["rev-parse", "--absolute-git-dir"]),
    );
    let git_dir = std::str::from_utf8(&git_dir.stdout).unwrap().trim_end();
    assert!(!Path::new(git_dir).join("hooks/pre-push").exists());
    success(fixture.git(&linked).args([
        "config",
        "--worktree",
        "core.hooksPath",
        "../work tree/.git/hooks",
    ]));
    success(&mut manage("install"));
    assert_eq!(snapshot(&hook), installed);

    fs::write(fixture.root.join("untracked"), "dirty main worktree").unwrap();
    success(fixture.git(&linked).args(["hook", "run", "pre-push"]));
    let records = fixture.records();
    assert_eq!(records.len(), 1);
    assert_eq!(
        Path::new(&records[0].repository),
        linked.canonicalize().unwrap()
    );
    success(&mut manage("uninstall"));
    assert!(!hook.exists());
    assert!(hook.parent().unwrap().is_dir());
}

#[test]
fn effective_hooks_path_must_resolve_to_the_common_directory() {
    let fixture = Fixture::new();
    let outside = fixture.directory.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("pre-push"), "other hook").unwrap();
    let other = snapshot(&outside.join("pre-push"));
    success(
        fixture
            .git(&fixture.root)
            .args(["config", "--global", "core.hooksPath"])
            .arg(&outside),
    );
    for action in ["install", "uninstall"] {
        rejected(&mut fixture.hook(action), "Unsupported core.hooksPath");
    }
    assert!(!fixture.hook_path().parent().unwrap().exists());
    assert_eq!(snapshot(&outside.join("pre-push")), other);

    success(
        fixture
            .git(&fixture.root)
            .args(["config", "core.hooksPath", "./.git/hooks"]),
    );
    rejected(
        fixture
            .hook("install")
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "core.hooksPath")
            .env("GIT_CONFIG_VALUE_0", &outside),
        "Unsupported core.hooksPath",
    );
    success(&mut fixture.hook("install"));
    success(&mut fixture.hook("uninstall"));

    let config = snapshot(&fixture.root.join(".git/config"));
    for action in ["install", "uninstall"] {
        rejected(
            fixture.hook(action).args(["--workspace-root", ".git"]),
            "Git worktree root",
        );
    }
    success(&mut fixture.hook("install"));
    success(&mut fixture.hook("uninstall"));
    assert_eq!(snapshot(&fixture.root.join(".git/config")), config);
}

#[cfg(any(unix, windows))]
#[test]
fn hook_and_hooks_directory_symlinks_are_refused() {
    #[cfg(unix)]
    use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
    #[cfg(windows)]
    use std::os::windows::fs::{symlink_dir, symlink_file};

    let fixture = Fixture::new();
    let hook = fixture.hook_path();
    let outside = fixture.directory.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let hooks_dir = hook.parent().unwrap();
    match symlink_dir(&outside, hooks_dir) {
        #[cfg(windows)]
        Err(error) if error.raw_os_error() == Some(1314) => return,
        result => result.unwrap(),
    }
    for action in ["install", "uninstall"] {
        rejected(&mut fixture.hook(action), "symbolic link");
    }
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    #[cfg(unix)]
    fs::remove_file(hooks_dir).unwrap();
    #[cfg(windows)]
    fs::remove_dir(hooks_dir).unwrap();
    fs::create_dir(hooks_dir).unwrap();
    let target = outside.join("target");
    symlink_file(&target, &hook).unwrap();
    for contents in [None, Some("external file")] {
        if let Some(contents) = contents {
            fs::write(&target, contents).unwrap();
        }
        for action in ["install", "uninstall"] {
            rejected(&mut fixture.hook(action), "symbolic link");
            assert!(fs::symlink_metadata(&hook).unwrap().is_symlink());
        }
        assert_eq!(fs::read_to_string(&target).ok().as_deref(), contents);
    }
}

#[test]
fn skip_is_exact_and_each_execution_writes_one_record() {
    let fixture = Fixture::new();
    fixture.prepare_release();
    fs::write(fixture.root.join("untracked"), "dirty worktree").unwrap();

    for (i, skip) in [
        Some("1"),
        Some("true"),
        Some("yes"),
        Some(""),
        Some("01"),
        Some("1 "),
        None,
    ]
    .into_iter()
    .enumerate()
    {
        let mut command = fixture.hook("run");
        if let Some(value) = skip {
            command.env("TRACEJIT_SKIP", value);
        }
        let output = command.output().unwrap();
        let skipped = skip == Some("1");
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let records = fixture.records();
        assert_eq!(records.len(), i + 1);
        let record = &records[i];
        assert_eq!(record.source, RunSource::Hook);
        assert_eq!(record.mode, "hook");
        assert_eq!(
            Path::new(&record.repository),
            fixture.root.canonicalize().unwrap()
        );
        if skipped {
            assert_eq!(record.status, RunStatus::Skipped);
            assert_eq!(record.reason_code.as_deref(), Some("TRACEJIT_SKIP"));
            assert!(record.failed_check_ids.is_empty());
        } else {
            assert_eq!(record.status, RunStatus::Passed);
            assert_eq!(record.reason_code, None);
            assert!(record.failed_check_ids.is_empty());
        }
    }

    let blocked = fixture.directory.path().join("blocked");
    fs::create_dir(&blocked).unwrap();
    let output = fixture
        .hook("run")
        .env("TRACEJIT_STATS_PATH", &blocked)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    assert!(stderr.starts_with("tracejit: warning: could not record run stats:"));

    fs::write(
        fixture.root.join(".tracejit.toml"),
        "invalid_field = true\n",
    )
    .unwrap();
    let output = fixture.hook("run").output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let records = fixture.records();
    assert_eq!(records.len(), 8);
    assert_eq!(records[7].status, RunStatus::Error);
    assert_eq!(records[7].source, RunSource::Hook);
    assert_eq!(records[7].mode, "hook");
}

#[test]
fn release_preset_remains_available_as_an_explicit_hook_option() {
    let fixture = Fixture::new();
    fixture.prepare_release();
    fs::write(fixture.root.join("untracked"), "dirty worktree").unwrap();
    let daily = fixture.hook("run").output().unwrap();
    assert_eq!(daily.status.code(), Some(0), "{daily:?}");
    let release = fixture
        .hook("run")
        .args(["--preset", "release"])
        .output()
        .unwrap();
    assert_eq!(release.status.code(), Some(1), "{release:?}");
    assert!(String::from_utf8_lossy(&release.stdout).contains("git.clean_worktree"));
}
