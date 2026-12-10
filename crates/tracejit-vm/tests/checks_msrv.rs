use std::{fs, path::Path};

use tracejit_vm::check::{CheckError, CheckResult, check_workspace, gate_check_group};

const ID: &str = "cargo.msrv_consistency";
const CONFIG: &str = ".tracejit.toml";
const MEMBER: &str = "member/Cargo.toml";
const TOOLCHAIN: &str = "rust-toolchain.toml";
const CI: &str = ".github/workflows/ci.yml";
const OTHER: &str = ".github/workflows/other.yml";
const MANIFEST: &str = "[package]\nname = 'member'\nrust-version = '1.95.0'\n";
const WORKSPACE: &str = "[workspace]\nmembers = ['member']\n[workspace.package]\nrust-version = '1.95'\n[package]\nname = 'root'\nrust-version.workspace = true\n";
const CHANNEL: &str = "[toolchain]\nchannel = '1.95.0'\n";
const WORKFLOW: &str = "on: push\njobs:\n  rust:\n    steps:\n";
const PIN: &str = "      - uses: dtolnay/rust-toolchain@1.95\n";
const DTOLNAY: &str =
    "      - uses: Dtolnay/rust-toolchain@stable\n        with: {toolchain: 1.95}\n";
const RUST_LANG: &str = "      - uses: actions-rust-lang/setup-rust-toolchain@v1\n        with: {toolchain: '1.95.0'}\n";

fn write(root: &Path, path: &str, text: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn check(root: &Path) -> Result<CheckResult, CheckError> {
    let [result] = check_workspace(root, None, Some(&[ID.into()]))?
        .results
        .try_into()
        .unwrap();
    assert_eq!(result.id, ID);
    Ok(result)
}

fn failure(root: &Path, path: &str, reason: &str) {
    let result = check(root).unwrap();
    let text = result.diagnostics.join("\n");
    assert!(
        !result.passed && text.contains(path) && text.contains(reason),
        "{text}"
    );
    assert!(!text.contains("private_value"), "{text}");
}

#[test]
fn compares_resolved_packages_toolchain_file_and_scoped_actions() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    write(root, "Cargo.toml", WORKSPACE);
    write(root, MEMBER, MANIFEST);
    write(root, CONFIG, "[ci]\nrequired_workflows = ['ci.yml']");
    let pinned = format!("{WORKFLOW}{PIN}");
    let mismatch = pinned.replace("1.95", "1.96");
    write(root, CI, &pinned);
    assert!(check(root).unwrap().passed);
    write(root, TOOLCHAIN, CHANNEL);
    assert_eq!(gate_check_group(ID), None);

    for setup in [PIN, DTOLNAY, RUST_LANG] {
        let steps = format!("{WORKFLOW}{setup}      - uses: dtolnay/rust-toolchain@stable\n");
        write(root, CI, &steps);
        assert!(check(root).unwrap().passed, "{setup}");
        write(root, CI, steps.replace("1.95", "1.96"));
        failure(root, CI, "differs");
    }
    write(root, CI, &pinned);
    for (path, original) in [(MEMBER, MANIFEST), (TOOLCHAIN, CHANNEL)] {
        write(root, path, original.replace("1.95", "1.96"));
        failure(root, path, "differs");
        write(root, path, original);
    }
    write(root, OTHER, mismatch);
    assert!(check(root).unwrap().passed);
    write(root, CONFIG, "[ci]\nrequired_workflows = []");
    failure(root, OTHER, "differs");
}

#[test]
fn rejects_missing_malformed_or_dynamic_sources_and_can_be_disabled() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    write(
        root,
        "Cargo.toml",
        "[workspace]\n[package]\nname = 'root'\n",
    );
    write(
        root,
        CI,
        format!(
            "{WORKFLOW}      - uses: third-party/action@v1\n        with: {{toolchain: '1.95'}}\n"
        ),
    );
    failure(root, "Cargo.toml", "missing");
    failure(root, ".github/workflows", "CI MSRV");
    let manifest = format!("[workspace]\n{MANIFEST}");
    write(
        root,
        "Cargo.toml",
        manifest.replace("1.95.0", "1.95.0-private_value"),
    );
    failure(root, "Cargo.toml", "exact numeric");
    write(root, "Cargo.toml", &manifest);

    for bad in [
        "'${{ matrix.private_value }}'",
        "[private_value]",
        "'1.95.0+private_value'",
    ] {
        write(
            root,
            CI,
            format!(
                "{WORKFLOW}{PIN}      - uses: actions-rust-lang/setup-rust-toolchain@v1\n        with: {{toolchain: {bad}}}\n"
            ),
        );
        failure(root, CI, "exact numeric");
    }
    for (path, malformed) in [
        ("Cargo.toml", b"[private_value".as_slice()),
        (CI, b"on: ["),
        (TOOLCHAIN, b"[private_value"),
        (TOOLCHAIN, b"\xff"),
    ] {
        let original = fs::read_to_string(root.join(path)).ok();
        write(root, path, malformed);
        assert!(
            matches!(check(root), Err(CheckError::Unavailable(_, message))
            if message.contains(path) && !message.contains("private_value"))
        );
        if let Some(text) = original {
            write(root, path, text);
        }
    }
    write(root, CONFIG, "[ci]\nrequired_workflows = ['../ci.yml']");
    assert!(matches!(check(root), Err(CheckError::InvalidConfig(_))));
    write(root, CONFIG, "[cargo]\nmsrv_consistency = false");
    assert!(check(root).unwrap().passed);
    write(
        root,
        CONFIG,
        "[checks]\ndisable = ['cargo.msrv_consistency']",
    );
    assert!(matches!(check(root), Err(CheckError::InvalidSelection(_))));
}
