#![cfg(feature = "fuzzing")]

use std::fs;

use serde_json::json;
use tracejit_vm::cargo::{self, PreflightOutcome};
use tracejit_vm::ci::{self, CiOutcome};
use tracejit_vm::fuzzing::{parse_cargo_manifest, parse_workflow};

#[test]
fn cargo_manifest_decode_matches_root_member_and_external_reads() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    fs::create_dir(root.join("member")).unwrap();
    fs::create_dir(root.join("dep")).unwrap();
    let manifests = [
        (
            "Cargo.toml",
            "[workspace]\nmembers = ['member']\nexclude = ['dep']\n",
            "cargo.workspace",
            "Root Cargo.toml cannot be parsed",
        ),
        (
            "member/Cargo.toml",
            "[package]\nname = 'member'\n[dependencies]\ndep = { path = '../dep' }\n",
            "cargo.workspace",
            "Cannot parse member/Cargo.toml",
        ),
        (
            "dep/Cargo.toml",
            "[package]\nname = 'dep'\n",
            "cargo.semantics",
            "Cannot parse path dependency manifest dep/Cargo.toml",
        ),
    ];
    for (path, text, ..) in manifests {
        assert!(parse_cargo_manifest(text.as_bytes()), "{path}");
        fs::write(root.join(path), text).unwrap();
    }
    let params = json!({"require_lockfile": false});
    let run = || cargo::run_for_check(root, "root".into(), &params).unwrap();
    assert!(matches!(run(), PreflightOutcome::Report { .. }));

    let invalid = b"[package]\nname = true\n";
    assert!(!parse_cargo_manifest(invalid));
    for (path, text, guard, diagnostic) in manifests {
        let path = root.join(path);
        fs::write(&path, invalid).unwrap();
        let outcome = run();
        let PreflightOutcome::Deopt { reason, .. } = outcome else {
            panic!("expected a manifest decode error for {path:?}, got {outcome:?}");
        };
        assert_eq!(reason.guard_id, guard);
        assert!(reason.diagnostic.starts_with(diagnostic), "{reason:?}");
        fs::write(path, text).unwrap();
    }
}

#[test]
fn workflow_decode_matches_production_for_boolean_keys_and_values() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    fs::create_dir_all(root.join(".github/workflows")).unwrap();
    let path = root.join(".github/workflows/ci.yml");
    let params = json!({"required_workflows": [], "required_triggers": []});
    for (text, accepted) in [
        ("true: {push: {branches: [main]}}\njobs: {}\n", true),
        ("on: true\njobs: {}\n", false),
    ] {
        assert_eq!(parse_workflow(text.as_bytes()), accepted, "{text}");
        fs::write(&path, text).unwrap();
        let outcome = ci::run(root, "root".into(), &params).unwrap();
        assert_eq!(matches!(outcome, CiOutcome::Report { .. }), accepted);
        if let CiOutcome::Report { report, .. } = outcome {
            assert_eq!(report["workflows"][0]["triggers"], json!(["push"]));
        }
    }
}

#[test]
fn parser_bytes_must_be_utf8_and_at_most_four_mib() {
    for (parse, text) in [
        (parse_cargo_manifest as fn(&[u8]) -> bool, "[workspace]\n"),
        (parse_workflow, "on: push\njobs: {}\n"),
    ] {
        let mut bytes = text.as_bytes().to_vec();
        bytes.extend_from_slice(b"#\xff");
        assert!(!parse(&bytes));

        bytes.truncate(text.len() + 1);
        bytes.resize(4 * 1024 * 1024, b' ');
        assert!(parse(&bytes));
        bytes.push(b' ');
        assert!(!parse(&bytes));
    }
}
