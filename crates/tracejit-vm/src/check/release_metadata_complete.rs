use toml::Value;

use super::{CheckError, CheckResult};
use crate::{
    cargo::WorkspaceIndex,
    reader::{ReadError, ReadOnlyFs},
};

pub(super) const ID: &str = "release.metadata_complete";
const DEFAULT_READMES: &[&str] = &["README.md", "README.txt", "README"];

pub(super) fn run(
    index: &WorkspaceIndex<'_>,
    fs: &mut ReadOnlyFs,
) -> Result<CheckResult, CheckError> {
    let mut result = CheckResult::new(ID);
    for &member in index.members {
        let resolve = |field| {
            index
                .package_field(member, field)
                .map_err(|error| CheckError::Unavailable(ID, error))
        };
        let unavailable = |field, reason| {
            CheckError::Unavailable(
                ID,
                format!("{}: package.{field} {reason}.", member.manifest),
            )
        };
        let (publish, inherited) = resolve("publish")?;
        match publish {
            Some(Value::Boolean(false)) => continue,
            Some(Value::Array(registries)) if registries.is_empty() => continue,
            Some(Value::Array(registries)) if registries.iter().all(Value::is_str) => {}
            None if inherited => {
                return Err(unavailable(
                    "publish",
                    "inherits a missing workspace.package.publish",
                ));
            }
            None | Some(Value::Boolean(true)) => {}
            _ => {
                return Err(unavailable(
                    "publish",
                    "must be a boolean or an array of strings",
                ));
            }
        }

        for field in ["description", "readme", "keywords", "categories"] {
            let (value, inherited) = resolve(field)?;
            let present = match (field, value) {
                ("readme", value) => {
                    let names: &[&str] = match value {
                        None => DEFAULT_READMES,
                        Some(Value::Boolean(true)) => &DEFAULT_READMES[..1],
                        Some(Value::String(path)) if !path.is_empty() => &[path],
                        Some(Value::Boolean(false) | Value::String(_)) => &[],
                        _ => return Err(unavailable(field, "must be a path string or a boolean")),
                    };
                    let directory = if inherited { "." } else { &member.path };
                    has_readme(fs, directory, names).map_err(|error| {
                        let reason = match error {
                            ReadError::UnsafePath(_) => {
                                "must resolve to a safe workspace-relative file"
                            }
                            ReadError::TooLarge(..) => "exceeds the file read limit",
                            _ => "must resolve to a readable regular UTF-8 file",
                        };
                        unavailable(field, reason)
                    })?
                }
                (_, None) => false,
                ("description", Some(Value::String(text))) => !text.trim().is_empty(),
                ("description", _) => return Err(unavailable(field, "must be a string")),
                (_, Some(Value::Array(entries))) => {
                    let mut present = !entries.is_empty();
                    for entry in entries {
                        let text = entry
                            .as_str()
                            .ok_or_else(|| unavailable(field, "must be an array of strings"))?;
                        present &= !text.trim().is_empty();
                    }
                    present
                }
                _ => return Err(unavailable(field, "must be an array of strings")),
            };
            if !present {
                let reason = if field == "readme" {
                    "must resolve to a README file"
                } else {
                    "must be nonempty"
                };
                result.fail(format!("{}: package.{field} {reason}.", member.manifest));
            }
        }
    }
    Ok(result)
}

fn has_readme(fs: &mut ReadOnlyFs, directory: &str, names: &[&str]) -> Result<bool, ReadError> {
    'candidate: for &name in names {
        let joined;
        let path = if directory == "." {
            name
        } else {
            joined = format!("{directory}/{name}");
            &joined
        };
        let exists = fs.exists(path)?;
        // Check ancestor links even when the final filename is absent. Use the
        // platform separators so Unix filenames containing backslashes stay literal.
        for (end, _) in path.match_indices(std::path::is_separator) {
            let parent = &path[..end];
            match fs.ensure_directory(parent) {
                Err(ReadError::NotFound(_)) if !fs.exists(parent)? => continue 'candidate,
                checked => checked?,
            }
        }
        if exists {
            fs.read_untracked(path)?;
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::*;
    use crate::check::{
        CheckConfig, Preset, check_workspace, gate_check_group, select_checks,
        tests::write_fixture, validate_config,
    };
    use crate::reader::MAX_FILE_BYTES;

    const PACKAGE: &str = "workspace = {}\n[package]\nname = 'release'\nversion = '1.0.0'\n";
    const FIELDS: &str = "description = 'Package description'\nkeywords = ['metadata']\n\
                          categories = ['development-tools']\n";

    fn check(root: &Path) -> Result<CheckResult, CheckError> {
        let report = check_workspace(root, None, Some(&[ID.into()]))?;
        let [result] = report.results.try_into().unwrap();
        assert_eq!(result.id, ID);
        if result.status == super::super::CheckStatus::Error {
            return Err(CheckError::Unavailable(ID, result.diagnostics.join(" ")));
        }
        Ok(result)
    }

    #[test]
    fn resolves_direct_inherited_and_default_readmes() {
        for (shared, member, file) in [
            ("readme = true", "readme.workspace = true", "README.md"),
            ("", "readme.workspace = true", "README"),
            ("readme = true", "readme = true", "member/README.md"),
            ("", "", "member/README.txt"),
            ("", "readme = ' guide.md'", "member/ guide.md"),
            (
                "readme = 'docs/guide.md'",
                "readme.workspace = true",
                "docs/guide.md",
            ),
            #[cfg(unix)]
            ("", "readme = 'docs\\guide.md'", "member/docs\\guide.md"),
            #[cfg(windows)]
            ("", "readme = 'docs\\guide.md'", "member/docs/guide.md"),
        ] {
            let workspace = tempfile::tempdir().unwrap();
            let root = workspace.path();
            write_fixture(
                root,
                "Cargo.toml",
                format!("workspace.members = ['member']\n[workspace.package]\n{FIELDS}{shared}\n"),
            );
            write_fixture(
                root,
                "member/Cargo.toml",
                format!(
                    "[package]\nname = 'member'\nversion = '1.0.0'\n\
                     description.workspace = true\nkeywords.workspace = true\n\
                     categories.workspace = true\n{member}\n"
                ),
            );
            write_fixture(root, file, "# Package documentation\n");
            let result = check(root).unwrap();
            assert!(result.passed, "{result:?}");
        }
    }

    #[test]
    fn reports_missing_and_blank_fields_as_failures() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        write_fixture(root, "README.txt", "# Cargo default\n");
        write_fixture(root, "guide.md", "# A differently named file\n");
        for readme in ["true", "false", "''", "' guide.md'", "'missing/guide.md'"] {
            write_fixture(
                root,
                "Cargo.toml",
                format!(
                    "{PACKAGE}description = ' '\nkeywords = ['metadata', ' ']\n\
                     categories.workspace = true\nreadme = {readme}\n"
                ),
            );
            let result = check(root).unwrap();
            assert!(!result.passed);
            assert_eq!(
                result.diagnostics,
                [
                    "Cargo.toml: package.description must be nonempty.",
                    "Cargo.toml: package.readme must resolve to a README file.",
                    "Cargo.toml: package.keywords must be nonempty.",
                    "Cargo.toml: package.categories must be nonempty.",
                ]
            );
        }
    }

    #[test]
    fn honors_publish_settings_before_inspecting_metadata() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        for (publish, private) in [
            ("publish = false", true),
            ("publish = []", true),
            ("publish.workspace = true", true),
            ("", false),
            ("publish = true", false),
            ("publish = ['alternate']", false),
        ] {
            let readme = if private {
                "readme = '/ignored.md'"
            } else {
                ""
            };
            write_fixture(
                root,
                "Cargo.toml",
                format!(
                    "workspace.package.publish = false\n[package]\nname = 'release'\n\
                     version = '1.0.0'\n{publish}\n{readme}\n"
                ),
            );
            let result = check(root).unwrap();
            assert_eq!(result.passed, private);
            assert_eq!(result.diagnostics.len(), if private { 0 } else { 4 });
        }
    }

    #[test]
    fn rejects_invalid_declarations_and_uninspectable_files_without_values() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        write_fixture(root, "private-value/child", "");
        write_fixture(root, "private-value.bin", [0xff]);
        fs::File::create(root.join("private-value.large"))
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("private-value", root.join("private-value.link")).unwrap();

        for (field, declaration) in [
            ("description", "description = ['private-value']"),
            ("keywords", "keywords = 'private-value'"),
            ("categories", "categories = ['private-value', 1]"),
            ("publish", "publish = ['private-value', 1]"),
            ("publish", "publish.workspace = true"),
            ("readme", "readme = ['private-value']"),
            (
                "readme",
                "readme = { workspace = true, extra = 'private-value' }",
            ),
            ("readme", "readme = '/private-value'"),
            ("readme", "readme = 'C:private-value'"),
            ("readme", "readme = 'missing/../private-value'"),
            ("readme", "readme = 'private-value'"),
            ("readme", "readme = 'private-value.bin'"),
            ("readme", "readme = 'private-value.large'"),
            #[cfg(unix)]
            ("readme", "readme = 'private-value.link/absent.md'"),
        ] {
            write_fixture(root, "Cargo.toml", format!("{PACKAGE}{declaration}\n"));
            let error = check(root).unwrap_err();
            assert!(
                matches!(&error, CheckError::Unavailable(ID, message)
                    if message.contains(&format!("package.{field}")) && !message.contains("private-value")),
                "{error:?}"
            );
        }
    }

    #[test]
    fn enables_the_check_in_cargo_presets_and_accepts_disable() {
        let mut config = CheckConfig::default();
        assert_eq!(gate_check_group(ID), None);
        for preset in [Preset::RustPersonal, Preset::Release, Preset::Ci] {
            assert_eq!(
                select_checks(&config, preset, None).unwrap().contains(ID),
                preset != Preset::Ci
            );
        }
        config.checks.disable.push(ID.into());
        validate_config(&config).unwrap();
        assert!(
            !select_checks(&config, Preset::Release, None)
                .unwrap()
                .contains(ID)
        );
        assert!(matches!(
            select_checks(&config, Preset::Release, Some(&[ID.into()])),
            Err(CheckError::InvalidSelection(message)) if message.contains("disabled")
        ));
    }
}
