#![cfg(feature = "experimental")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use tracejit_ingest::{TraceStoreConfig, TraceVault, ingest_file};

fn cli(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tracejit"));
    command.current_dir(root).env_remove("TRACEJIT_DATA_DIR");
    command
}

fn cli_with_data(root: &Path) -> Command {
    let mut command = cli(root);
    command.arg("--data-dir").arg(root.join("data"));
    command
}

fn parse_output(output: Output) -> (Value, String) {
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "CLI failed: {stderr}");
    (serde_json::from_slice(&output.stdout).unwrap(), stderr)
}

fn trace_fixture(root: &Path) -> PathBuf {
    let trace = root.join("trace.json");
    fs::write(
        &trace,
        json!({
            "schema_version": 1,
            "task_family": "repo_ci_compliance",
            "host": "codex_cli",
            "params": {},
            "events": [{
                "seq": 1,
                "tool": "read_file",
                "capability": "file_read",
                "input": {"path": ".github/workflows/ci.yml"},
                "output": {"success": true},
                "success": true
            }],
            "final_output": null,
            "outcome": "success"
        })
        .to_string(),
    )
    .unwrap();
    trace
}

fn scan(root: &Path, trace: &Path) -> Value {
    parse_output(
        cli_with_data(root)
            .args(["scan", "--store", "--trace"])
            .arg(trace)
            .output()
            .unwrap(),
    )
    .0["encrypted_trace"]
        .clone()
}

fn traces(root: &Path) -> (Value, String) {
    parse_output(cli_with_data(root).arg("traces").output().unwrap())
}

fn key_files(directory: &Path) -> Vec<PathBuf> {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "key"))
        .collect()
}

fn active_id(directory: &Path) -> String {
    fs::read_to_string(directory.join("active")).unwrap()
}

fn trace_id(summary: &Value) -> &str {
    summary["trace_id"].as_str().unwrap()
}

#[test]
fn rotate_key_initializes_and_preserves_generations() {
    let root = tempfile::tempdir().unwrap();
    let keys = root.path().join("data/keys");
    let mut previous_id = String::new();
    let mut previous_keys = Vec::new();
    for count in 2..=4 {
        let (output, _) = parse_output(
            cli_with_data(root.path())
                .arg("rotate-key")
                .output()
                .unwrap(),
        );
        let id = active_id(&keys);
        assert_eq!(output["active_key_id"], id);
        assert_ne!(id, previous_id);
        assert!(keys.join(format!("{id}.key")).is_file());
        for path in &previous_keys {
            assert!(fs::metadata(path).unwrap().is_file());
        }
        previous_keys = key_files(&keys);
        assert_eq!(previous_keys.len(), count);
        assert_eq!(fs::read_dir(&keys).unwrap().count(), count + 1);
        previous_id = id;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&keys).unwrap().permissions().mode() & 0o777,
            0o700
        );
        for file in previous_keys.into_iter().chain([keys.join("active")]) {
            assert_eq!(
                fs::metadata(file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}

#[test]
fn scan_store_reopens_across_cli_processes() {
    let root = tempfile::tempdir().unwrap();
    let fixture = trace_fixture(root.path());
    let summary = scan(root.path(), &fixture);
    assert_eq!(summary["task_family"], "repo_ci_compliance");
    assert_eq!(summary["events"], 1);
    let (listed, stderr) = traces(root.path());
    assert_eq!(listed, json!([summary]));
    assert!(stderr.is_empty());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let vault = root.path().join("data/compile-traces");
        let envelope = vault.join(format!("{}.json", trace_id(&summary)));
        assert_eq!(
            fs::metadata(vault).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(envelope).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn traces_lists_both_key_generations_and_reports_bad_envelopes() {
    let root = tempfile::tempdir().unwrap();
    let fixture = trace_fixture(root.path());
    let keys = root.path().join("data/keys");
    let vault = root.path().join("data/compile-traces");
    let before = scan(root.path(), &fixture);
    let old_key = active_id(&keys);
    let (rotated, _) = parse_output(
        cli_with_data(root.path())
            .arg("rotate-key")
            .output()
            .unwrap(),
    );
    let after = scan(root.path(), &fixture);
    assert_ne!(trace_id(&before), trace_id(&after));
    for (entry, key) in [
        (&before, &json!(old_key)),
        (&after, &rotated["active_key_id"]),
    ] {
        let file = vault.join(format!("{}.json", trace_id(entry)));
        let envelope: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        assert_eq!(&envelope["key_id"], key);
    }
    fs::write(vault.join("malformed.json"), b"{not json").unwrap();
    TraceVault::open_with_keyring(
        &vault,
        &root.path().join("foreign-keys"),
        TraceStoreConfig::default().ttl,
    )
    .unwrap()
    .insert(&ingest_file(&fixture).unwrap())
    .unwrap();

    let mut expected = [before, after];
    expected.sort_by(|left, right| trace_id(left).cmp(trace_id(right)));
    let (listed, stderr) = traces(root.path());
    assert_eq!(listed, json!(expected));
    assert!(stderr.contains("Skipped 2 unreadable, malformed, or unauthenticated trace file(s)."));
}

#[test]
fn concurrent_first_scans_share_a_keyring() {
    let root = tempfile::tempdir().unwrap();
    let fixture = trace_fixture(root.path());
    let children: Vec<_> = (0..6)
        .map(|_| {
            cli_with_data(root.path())
                .args(["scan", "--store", "--trace"])
                .arg(&fixture)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut expected: Vec<_> = children
        .into_iter()
        .map(|child| parse_output(child.wait_with_output().unwrap()).0["encrypted_trace"].clone())
        .collect();
    expected.sort_by(|left, right| trace_id(left).cmp(trace_id(right)));
    assert_eq!(key_files(&root.path().join("data/keys")).len(), 1);
    assert_eq!(traces(root.path()).0, json!(expected));
}

#[test]
fn default_data_directory_uses_platform_state() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let mut command = cli(root.path());
    #[cfg(windows)]
    command.env("LOCALAPPDATA", &state);
    #[cfg(not(windows))]
    command
        .env("XDG_STATE_HOME", &state)
        .env("HOME", root.path());
    parse_output(command.arg("rotate-key").output().unwrap());
    assert!(state.join("tracejit/keys/active").is_file());

    #[cfg(not(windows))]
    {
        parse_output(
            cli(root.path())
                .env("XDG_STATE_HOME", "relative-state")
                .env("HOME", root.path())
                .arg("rotate-key")
                .output()
                .unwrap(),
        );
        assert!(
            root.path()
                .join(".local/state/tracejit/keys/active")
                .is_file()
        );
        assert!(!root.path().join("relative-state").exists());
    }
}
