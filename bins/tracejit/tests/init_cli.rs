use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink as symlink_file;
#[cfg(windows)]
use std::os::windows::fs::symlink_file;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use tracejit_vm::check::{CONFIG_FILE, CheckConfig, CiConfig, CiRule, LEGACY_CONFIG_FILE};

const BIN: &str = env!("CARGO_BIN_EXE_tracejit");

fn init(root: &Path) -> Command {
    let mut command = Command::new(BIN);
    command.current_dir(root).arg("init");
    command
}

fn migrate(root: &Path) -> Output {
    init(root).arg("--migrate").output().unwrap()
}

fn assert_success(output: &Output) {
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
}

fn assert_rejected(output: Output, diagnostic: &str) {
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains(diagnostic), "{stderr}");
    assert!(!stderr.contains("private-value"), "{stderr}");
}

fn read_config(root: &Path) -> CheckConfig {
    toml::from_str(&fs::read_to_string(root.join(CONFIG_FILE)).unwrap()).unwrap()
}

fn assert_entries(root: &Path, expected: &[&str]) {
    let mut entries: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    entries.sort();
    let mut expected = expected.to_vec();
    expected.sort();
    assert_eq!(entries, expected);
}

#[test]
fn ordinary_init_creates_defaults_and_does_not_clobber() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    fs::write(root.join(LEGACY_CONFIG_FILE), "ignored in ordinary init").unwrap();
    assert_success(&init(root).output().unwrap());
    assert_eq!(read_config(root), CheckConfig::default());

    let existing = b"user-owned contents\n";
    fs::write(root.join(CONFIG_FILE), existing).unwrap();
    assert_rejected(init(root).output().unwrap(), "already exists");
    assert_eq!(fs::read(root.join(CONFIG_FILE)).unwrap(), existing);
    assert_entries(root, &[CONFIG_FILE, LEGACY_CONFIG_FILE]);
}

#[test]
fn init_detects_workspace_license_without_rewriting_existing_config() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace.package]\nlicense = 'MIT'\n[workspace]\nmembers = []\n",
    )
    .unwrap();
    let output = init(root).output().unwrap();
    assert_success(&output);
    assert_eq!(read_config(root).license.spdx, "MIT");
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("Using SPDX license MIT")
    );

    let existing = fs::read(root.join(CONFIG_FILE)).unwrap();
    assert_rejected(init(root).output().unwrap(), "already exists");
    assert_eq!(fs::read(root.join(CONFIG_FILE)).unwrap(), existing);
}

#[test]
fn init_targets_the_selected_workspace() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path().join("work space");
    fs::create_dir(&root).unwrap();
    let output = init(workspace.path())
        .args(["--workspace-root", "work space/."])
        .output()
        .unwrap();
    assert_success(&output);
    assert_eq!(read_config(&root), CheckConfig::default());
    assert_entries(workspace.path(), &["work space"]);
    assert_entries(&root, &[CONFIG_FILE]);
}

#[test]
fn migration_preserves_all_fields_and_order() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let legacy = r#"{
        "required_workflows": ["构建.YaML", "verify.yml"],
        "required_triggers": ["schedule", "push"],
        "rules": [
            {"id":"z-first", "file":"脚本/测试.txt", "contains":[" \"quoted\" \\ 路径 ", "🌱"], "not_contains":["禁止", "skip"]},
            {"id":"a_second.2", "file":"脚本/测试.txt", "not_contains":["缺失"]}
        ]
    }"#;
    fs::write(root.join(LEGACY_CONFIG_FILE), legacy).unwrap();
    assert_success(&migrate(root));
    assert_eq!(
        read_config(root),
        CheckConfig {
            ci: CiConfig {
                required_workflows: Some(vec!["构建.YaML".into(), "verify.yml".into()]),
                required_triggers: Some(vec!["schedule".into(), "push".into()]),
                rules: vec![
                    CiRule {
                        id: "z-first".into(),
                        file: "脚本/测试.txt".into(),
                        contains: vec![" \"quoted\" \\ 路径 ".into(), "🌱".into()],
                        not_contains: vec!["禁止".into(), "skip".into()],
                    },
                    CiRule {
                        id: "a_second.2".into(),
                        file: "脚本/测试.txt".into(),
                        contains: vec![],
                        not_contains: vec!["缺失".into()],
                    },
                ],
                ..CiConfig::default()
            },
            ..CheckConfig::default()
        }
    );
    assert_eq!(
        fs::read_to_string(root.join(LEGACY_CONFIG_FILE)).unwrap(),
        legacy
    );
    assert_entries(root, &[CONFIG_FILE, LEGACY_CONFIG_FILE]);

    fs::create_dir(root.join("脚本")).unwrap();
    fs::write(root.join("脚本/测试.txt"), " \"quoted\" \\ 路径 🌱").unwrap();
    let stats = tempfile::tempdir().unwrap();
    let stats_path = stats.path().join("runs.jsonl");
    let check = Command::new(BIN)
        .current_dir(root)
        .env("TRACEJIT_STATS_PATH", &stats_path)
        .args(["check", "--check", "ci.literal_rules", "--json"])
        .output()
        .unwrap();
    assert_success(&check);
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["checks_passed"], 1);
    assert_eq!(fs::read_to_string(stats_path).unwrap().lines().count(), 1);
}

#[test]
fn migration_preserves_missing_and_empty_arrays() {
    for (legacy, required_workflows, required_triggers) in [
        ("{}", None, None),
        (r#"{"required_workflows":[]}"#, Some(vec![]), None),
        (r#"{"required_triggers":[]}"#, None, Some(vec![])),
    ] {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        fs::write(root.join(LEGACY_CONFIG_FILE), legacy).unwrap();
        assert_success(&migrate(root));
        let config = read_config(root);
        assert_eq!(config.ci.required_workflows, required_workflows);
        assert_eq!(config.ci.required_triggers, required_triggers);
    }
}

#[test]
fn missing_legacy_creates_and_reports_defaults() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let output = migrate(root);
    assert_success(&output);
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("with defaults because .tracejit-ci.json is absent")
    );
    assert_eq!(read_config(root), CheckConfig::default());

    let original = fs::read(root.join(CONFIG_FILE)).unwrap();
    assert_success(&migrate(root));
    assert_eq!(fs::read(root.join(CONFIG_FILE)).unwrap(), original);
    assert_entries(root, &[CONFIG_FILE]);
}

#[test]
fn existing_toml_is_compared_as_a_complete_config() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let path = root.join(CONFIG_FILE);
    let legacy = r#"{"required_triggers":[],"rules":[{"id":"check","file":"ci.txt","contains":["cargo test"]}]}"#;
    fs::write(root.join(LEGACY_CONFIG_FILE), legacy).unwrap();
    let inline = "# Keep this comment.\nci = { required_triggers = [], rules = [{ id = 'check', file = 'ci.txt', contains = ['cargo test'] }] }\n";
    let tables = r#"
        [ci]
        required_triggers = []
        [[ci.rules]]
        id = 'check'
        file = 'ci.txt'
        contains = ['cargo test']
    "#;
    for equivalent in [inline, tables] {
        fs::write(&path, equivalent).unwrap();
        assert_success(&migrate(root));
        assert_eq!(fs::read_to_string(&path).unwrap(), equivalent);
    }

    for differing in [
        format!("preset = 'ci'\n{tables}"),
        format!("{tables}\n[cargo]\nrequire_lockfile = false"),
        tables.replace("required_triggers = []", "required_workflows = []"),
        tables.replace("cargo test", "cargo fmt"),
    ] {
        fs::write(&path, &differing).unwrap();
        assert_rejected(migrate(root), "configuration conflict");
        assert_eq!(fs::read_to_string(&path).unwrap(), differing);
    }
    let invalid = tables.replace("['cargo test']", "'private-value'");
    fs::write(&path, &invalid).unwrap();
    assert_rejected(migrate(root), CONFIG_FILE);
    assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
    assert_eq!(
        fs::read_to_string(root.join(LEGACY_CONFIG_FILE)).unwrap(),
        legacy
    );
    assert_entries(root, &[CONFIG_FILE, LEGACY_CONFIG_FILE]);

    fs::write(&path, inline).unwrap();
    fs::write(root.join(LEGACY_CONFIG_FILE), "{").unwrap();
    assert_rejected(migrate(root), LEGACY_CONFIG_FILE);
    assert_eq!(fs::read_to_string(&path).unwrap(), inline);
}

#[test]
fn invalid_legacy_schema_is_rejected_without_values_or_partial_files() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    for legacy in [
        "{",
        "{} {}",
        "null",
        "[[], [], []]",
        r#"{"private-value": true}"#,
        r#"{"require_locked_flag": false}"#,
        r#"{"required_workflows": "private-value"}"#,
        r#"{"required_triggers": null}"#,
        r#"{"required_workflows": [], "required_workflows": []}"#,
        r#"{"rules": [["ok", "ci.txt", ["test"], []]]}"#,
        r#"{"rules": [{"id":"ok", "file":"ci.txt", "contains":"private-value"}]}"#,
    ] {
        fs::write(root.join(LEGACY_CONFIG_FILE), legacy).unwrap();
        assert_rejected(migrate(root), "CI JSON schema");
        assert_eq!(
            fs::read_to_string(root.join(LEGACY_CONFIG_FILE)).unwrap(),
            legacy
        );
        assert_entries(root, &[LEGACY_CONFIG_FILE]);
    }
}

#[test]
fn legacy_values_must_pass_the_vm_validation() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    for (legacy, diagnostic) in [
        (
            json!({"required_workflows": ["nested/private-value.yml"]}),
            "ci.required_workflows",
        ),
        (json!({"required_triggers": [" "]}), "ci.required_triggers"),
        (
            json!({"rules": [{"id":"private-value!", "file":"ci.txt", "contains":["test"]}]}),
            "ci.rules ID",
        ),
        (
            json!({"rules": [{"id":"ok", "file":"../private-value", "contains":["test"]}]}),
            "noncanonical file path",
        ),
        (
            json!({"rules": [{"id":"ok", "file":"ci.txt", "not_contains":["private-value\n"]}]}),
            "without control characters",
        ),
        (
            json!({"rules": [{"id":"ok", "file":"ci.txt", "contains":[" "]}]}),
            "non-blank",
        ),
        (
            json!({"rules": [{"id":"ok", "file":"ci.txt"}]}),
            "at least one",
        ),
    ] {
        fs::write(root.join(LEGACY_CONFIG_FILE), legacy.to_string()).unwrap();
        assert_rejected(migrate(root), diagnostic);
        assert_entries(root, &[LEGACY_CONFIG_FILE]);
    }
}

#[test]
fn legacy_input_and_serialized_output_respect_the_read_limit() {
    const LIMIT: usize = 4 * 1024 * 1024;
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let legacy = root.join(LEGACY_CONFIG_FILE);
    fs::File::create(&legacy)
        .unwrap()
        .set_len(LIMIT as u64 + 1)
        .unwrap();
    assert_rejected(migrate(root), "read limit: .tracejit-ci.json");
    assert_entries(root, &[LEGACY_CONFIG_FILE]);

    let prefix = r#"{"rules":[{"id":"a","file":"x","contains":[""#;
    let suffix = r#""]}]}"#;
    let needle = "x".repeat(LIMIT - prefix.len() - suffix.len());
    fs::write(&legacy, format!("{prefix}{needle}{suffix}")).unwrap();
    assert_rejected(migrate(root), "cannot validate serialized .tracejit.toml");
    assert_entries(root, &[LEGACY_CONFIG_FILE]);
}

#[cfg(any(unix, windows))]
#[test]
fn init_rejects_config_file_symlinks() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let real = root.join("real-config");
    let legacy = root.join(LEGACY_CONFIG_FILE);
    fs::write(&real, "{}").unwrap();
    match symlink_file(&real, &legacy) {
        #[cfg(windows)]
        Err(error) if error.raw_os_error() == Some(1314) => return,
        result => result.unwrap(),
    }
    assert_rejected(migrate(root), "symbolic link");
    assert_entries(root, &[LEGACY_CONFIG_FILE, "real-config"]);

    fs::remove_file(&legacy).unwrap();
    fs::write(&real, "[ci]\n").unwrap();
    let target = root.join(CONFIG_FILE);
    symlink_file(&real, &target).unwrap();
    assert_rejected(init(root).output().unwrap(), "symbolic link");
    assert_rejected(migrate(root), "symbolic link");
    assert!(fs::symlink_metadata(target).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(real).unwrap(), "[ci]\n");
    assert_entries(root, &[CONFIG_FILE, "real-config"]);
}

#[test]
fn concurrent_init_calls_publish_once() {
    for migrate in [false, true] {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        let children: Vec<_> = (0..6)
            .map(|_| {
                let mut command = init(root);
                if migrate {
                    command.arg("--migrate");
                }
                command
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        let outputs: Vec<_> = children
            .into_iter()
            .map(|child| child.wait_with_output().unwrap())
            .collect();
        assert_eq!(
            outputs
                .iter()
                .filter(|output| output.stdout.starts_with(b"Created "))
                .count(),
            1,
            "{outputs:?}"
        );
        for output in outputs {
            if migrate || output.stdout.starts_with(b"Created ") {
                assert_success(&output);
            } else {
                assert_rejected(output, "already exists");
            }
        }
        assert_eq!(read_config(root), CheckConfig::default());
        assert_entries(root, &[CONFIG_FILE]);
    }
}

#[test]
fn mcp_conflicts_with_migrate() {
    let workspace = tempfile::tempdir().unwrap();
    for client in ["codex", "antigravity"] {
        let output = init(workspace.path())
            .args(["--migrate", "--mcp", client])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_rejected(output, "cannot be used with");
    }
    assert_entries(workspace.path(), &[]);
}

#[test]
fn mcp_snippets_round_trip_the_current_executable_path() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let folder = if cfg!(windows) {
        "工具 with spaces"
    } else {
        r#"工具 with \ and "quotes""#
    };
    let bin_dir = root.join(folder);
    fs::create_dir(&bin_dir).unwrap();
    let exe = bin_dir.join(Path::new(BIN).file_name().unwrap());
    fs::copy(BIN, &exe).unwrap();
    let exe = exe.canonicalize().unwrap();

    for (client, key) in [("codex", "mcp_servers"), ("antigravity", "mcpServers")] {
        let output = Command::new(&exe)
            .current_dir(root)
            .args(["init", "--workspace-root", "absent", "--mcp", client])
            .output()
            .unwrap();
        assert_success(&output);
        let text = String::from_utf8(output.stdout).unwrap();
        let snippet: Value = if client == "codex" {
            assert!(text.contains("[mcp_servers.tracejit]"), "{text}");
            toml::from_str(&text).unwrap()
        } else {
            serde_json::from_str(&text).unwrap()
        };
        let path = snippet[key]["tracejit"]["command"].as_str().unwrap();
        assert_eq!(Path::new(path).canonicalize().unwrap(), exe);
        assert_eq!(
            snippet,
            json!({key: {"tracejit": {"command": path, "args": ["serve"]}}})
        );
    }
    assert_entries(root, &[folder]);
}
