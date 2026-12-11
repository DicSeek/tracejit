use super::{CheckError, CheckResult};
use crate::reader::{ReadError, ReadOnlyFs, sha256};

pub(super) const ID: &str = "license.text_present";
const LICENSE_PATH: &str = "LICENSE";
// SHA-256 of the complete GPLv3 text after BOM removal and whitespace normalization.
const GPL_V3_DIGEST: &str = "972a178adadacfbdddec346b16d45fd4ed9937ec5e4a5bb46d8685ba4e73a0b1";

pub(super) fn run(fs: &mut ReadOnlyFs, spdx: &str) -> Result<CheckResult, CheckError> {
    let mut result = CheckResult::new(ID);
    if !matches!(spdx, "GPL-3.0-only" | "GPL-3.0-or-later") {
        let diagnostic = format!(
            "Cannot verify LICENSE text for SPDX {spdx:?}; supported texts are GPL-3.0-only and GPL-3.0-or-later. Verify the matching license text manually."
        );
        result.warn(diagnostic);
        return Ok(result);
    }

    let unavailable = |error: ReadError| CheckError::Unavailable(ID, error.to_string());
    let contents = match fs.read(LICENSE_PATH) {
        Ok(contents) => contents,
        Err(ReadError::NotFound(_)) => {
            // The reader also reports NotFound for existing nonregular files.
            if fs.exists(LICENSE_PATH).map_err(unavailable)? {
                return Err(CheckError::Unavailable(
                    ID,
                    "LICENSE must be a readable regular file.".into(),
                ));
            }
            result.fail("LICENSE is missing.");
            return Ok(result);
        }
        Err(error) => return Err(unavailable(error)),
    };
    let normalized = contents
        .trim_start_matches('\u{feff}')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if sha256(normalized.as_bytes()) != GPL_V3_DIGEST {
        result.fail("LICENSE differs from the complete GNU GPL version 3.");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::*;
    use crate::check::{
        CARGO_CHECKS, CONFIG_FILE, CheckConfig, CheckReport, ChecksConfig, Preset, check_ids,
        check_workspace, select_checks, validate_config,
    };

    const GPL_V3_TEXT: &str = include_str!("../../../../LICENSE");

    fn check(root: &Path) -> Result<CheckReport, CheckError> {
        check_workspace(root, None, Some(&[ID.into()]))
    }

    fn assert_unavailable(root: &Path, diagnostic: &str) {
        let error = match check(root).unwrap() {
            report if report.checks_errored == 1 => {
                CheckError::Unavailable(ID, report.results[0].diagnostics.join(" "))
            }
            report => panic!("expected an execution-error result, got {report:?}"),
        };
        assert!(
            matches!(&error, CheckError::Unavailable(ID, message) if message.contains(diagnostic)),
            "{error:?}"
        );
    }

    #[test]
    fn accepts_canonical_license_with_bom_and_whitespace_variations() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        let crlf_text = GPL_V3_TEXT.replace('\n', " \r\n\t");
        let with_bom = format!("\u{feff} \t{crlf_text}\u{2003}\r\n");
        for (spdx, text) in [
            ("GPL-3.0-only", GPL_V3_TEXT),
            ("GPL-3.0-or-later", with_bom.as_str()),
        ] {
            let config = format!("[license]\nspdx = {spdx:?}\n");
            fs::write(root.join(CONFIG_FILE), config).unwrap();
            fs::write(root.join(LICENSE_PATH), text).unwrap();
            let report = check(root).unwrap();
            assert_eq!(report.checks_run, 1);
            assert_eq!(report.results[0].id, ID);
            assert!(report.passed());
        }
    }

    #[test]
    fn missing_truncated_and_modified_license_text_fail() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        let modified = GPL_V3_TEXT.replacen("Version 3", "Version 4", 1);
        let mismatch = "LICENSE differs from the complete GNU GPL version 3.";
        for (text, diagnostic) in [
            (None, "LICENSE is missing."),
            (Some("GNU GENERAL PUBLIC LICENSE"), mismatch),
            (Some(modified.as_str()), mismatch),
        ] {
            if let Some(text) = text {
                fs::write(root.join(LICENSE_PATH), text).unwrap();
            }
            let report = check(root).unwrap();
            assert!(!report.passed());
            assert_eq!(report.results[0].diagnostics, [diagnostic]);
        }
    }

    #[test]
    fn unsupported_spdx_is_a_nonblocking_warning_even_when_license_is_missing() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        fs::write(root.join(CONFIG_FILE), "[license]\nspdx = 'MIT'\n").unwrap();
        let report = check(root).unwrap();
        assert!(!report.passed());
        assert!(!report.has_blocking());
        assert_eq!(report.checks_warned, 1);
        assert!(report.results[0].diagnostics[0].contains("Cannot verify LICENSE text"));
        fs::write(root.join(LICENSE_PATH), GPL_V3_TEXT).unwrap();
        assert_eq!(check(root).unwrap().checks_warned, 1);
    }

    #[test]
    fn unreadable_license_is_unavailable() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        let path = root.join(LICENSE_PATH);
        fs::create_dir(&path).unwrap();
        assert_unavailable(root, "readable regular file");
        fs::remove_dir(&path).unwrap();
        fs::write(&path, [0xff]).unwrap();
        assert_unavailable(root, "UTF-8");
    }

    #[test]
    fn registry_enables_license_text_in_cargo_presets_and_accepts_disable() {
        let config = CheckConfig {
            preset: Preset::Ci,
            checks: ChecksConfig {
                disable: CARGO_CHECKS.iter().map(|(id, _)| (*id).into()).collect(),
                exceptions: Vec::new(),
            },
            ..CheckConfig::default()
        };
        let mut disabled = CheckConfig::default();
        disabled.checks.disable.push(ID.into());
        validate_config(&disabled).unwrap();
        assert!(check_ids().any(|id| id == ID));
        for preset in [Preset::RustPersonal, Preset::Release, Preset::Ci] {
            let selected = |config| select_checks(config, preset, None).unwrap().contains(ID);
            assert_eq!(selected(&config), preset != Preset::Ci);
            assert!(!selected(&disabled));
        }
        assert!(matches!(
            select_checks(&disabled, Preset::RustPersonal, Some(&[ID.into()])),
            Err(CheckError::InvalidSelection(message)) if message.contains("disabled")
        ));
    }
}
