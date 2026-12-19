use super::{CheckError, CheckResult};
use crate::cargo::WorkspaceIndex;

pub(super) const ID: &str = "cargo.workspace_inherit";
const FIELDS: [&str; 4] = ["version", "edition", "license", "repository"];

pub(super) fn run(index: WorkspaceIndex<'_>) -> Result<CheckResult, CheckError> {
    let mut result = CheckResult::new(ID);
    let unavailable = |diagnostic| CheckError::Unavailable("Cargo workspace", diagnostic);
    for field in FIELDS {
        let workspace_value = index.workspace.package_string(field).map_err(unavailable)?;
        if workspace_value.is_some_and(|value| match field {
            "version" => semver::Version::parse(value).is_err(),
            "edition" => !matches!(value, "2015" | "2018" | "2021" | "2024"),
            _ => value.trim().is_empty(),
        }) {
            return Err(unavailable(format!(
                "Cargo.toml: workspace.package.{field} is invalid."
            )));
        }
        for member in index.members {
            let (value, inherited) = member
                .package_string(field, workspace_value)
                .map_err(unavailable)?;
            if !inherited {
                result.fail(format!(
                    "{}: set package.{field}.workspace = true.",
                    member.manifest
                ));
            } else if value.is_none() {
                result.fail(format!(
                    "{}: package.{field} inherits workspace.package.{field}, which is missing from Cargo.toml.",
                    member.manifest
                ));
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::*;
    use crate::check::{
        CheckConfig, Preset, check_ids, check_workspace, gate_check_group, select_checks,
        validate_config,
    };

    const INHERITED: &str = "version.workspace = true\nedition.workspace = true\n\
                            license.workspace = true\nrepository.workspace = true\n";
    const WORKSPACE: &str = "[workspace]\nmembers = ['crates/*']\nexclude = ['crates/excluded']\n\
                             [workspace.package]\nversion = '1.2.3'\nedition = '2024'\n\
                             license = 'GPL-3.0-only'\nrepository = 'https://example.org/repo'\n";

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
    fn checks_the_root_and_members_in_the_preflight_closure() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        fs::create_dir_all(root.join("crates/member")).unwrap();
        fs::create_dir_all(root.join("crates/excluded")).unwrap();
        fs::create_dir(root.join("implicit")).unwrap();
        let root_package = format!("[package]\nname = 'root'\n{INHERITED}");
        let write_root = |package, workspace| {
            fs::write(root.join("Cargo.toml"), format!("{package}{workspace}")).unwrap();
        };
        write_root(&root_package, WORKSPACE);
        fs::write(root.join("crates/member/Cargo.toml"), format!(
            "[package]\nname = 'member'\n{INHERITED}[dependencies]\nimplicit = {{ path = '../../implicit' }}"
        )).unwrap();
        let write_implicit = |metadata| {
            fs::write(
                root.join("implicit/Cargo.toml"),
                format!("[package]\nname = 'implicit'\n{metadata}"),
            )
            .unwrap();
        };
        write_implicit(INHERITED);
        assert!(check(root).unwrap().passed);

        let literal = root_package.replace("version.workspace = true", "version = '1.2.3'");
        write_root(&literal, WORKSPACE);
        let missing = INHERITED.replace("license.workspace = true\n", "");
        write_implicit(&missing);
        let result = check(root).unwrap();
        assert!(!result.passed);
        assert_eq!(
            result.diagnostics,
            [
                "Cargo.toml: set package.version.workspace = true.",
                "implicit/Cargo.toml: set package.license.workspace = true.",
            ]
        );

        write_implicit(INHERITED);
        let absent = WORKSPACE.replace("repository = 'https://example.org/repo'\n", "");
        write_root(&root_package, &absent);
        let result = check(root).unwrap();
        assert!(!result.passed);
        assert_eq!(result.diagnostics, ["Cargo.toml", "crates/member/Cargo.toml", "implicit/Cargo.toml"].map(|path| format!(
            "{path}: package.repository inherits workspace.package.repository, which is missing from Cargo.toml."
        )));

        let malformed = WORKSPACE.replace("edition = '2024'", "edition = ['private value']");
        write_root(&root_package, &malformed);
        let error = check(root).unwrap_err();
        assert!(matches!(error,
            CheckError::Unavailable(ID, diagnostic)
            if diagnostic == "Cargo.toml: workspace.package.edition must be a string."
        ));
    }

    #[test]
    fn registry_and_presets_select_the_standard_check() {
        assert!(check_ids().any(|id| id == ID));
        assert_eq!(gate_check_group(ID), None);
        let mut config = CheckConfig::default();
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
        assert!(
            matches!(select_checks(&config, Preset::Release, Some(&[ID.into()])),
            Err(CheckError::InvalidSelection(message)) if message.contains("disabled"))
        );
    }
}
