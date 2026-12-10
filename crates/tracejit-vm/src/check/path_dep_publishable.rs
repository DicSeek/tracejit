use super::{CheckError, CheckResult};
use crate::cargo::WorkspaceIndex;

pub(super) const ID: &str = "cargo.path_dep_publishable";

pub(super) fn run(index: &WorkspaceIndex<'_>) -> Result<CheckResult, CheckError> {
    let mut result = CheckResult::new(ID);
    for &member in index.members {
        for dependency in &member.declared_deps {
            let location = || format!("{}: path dependency `{}`", member.manifest, dependency.name);
            let unavailable =
                |reason| CheckError::Unavailable(ID, format!("{} {reason}.", location()));
            if !index
                .validate_path_dependency(dependency, member)
                .map_err(unavailable)?
            {
                continue;
            }
            let requirement = dependency
                .version_requirement()
                .transpose()
                .map_err(|_| unavailable("has an invalid version requirement"))?;
            if requirement.is_none() {
                result.fail(format!(
                    "{} must also declare a version to be publishable.",
                    location()
                ));
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::check::{check_workspace, gate_check_group, tests::write_fixture};

    fn check(root: &Path) -> Result<CheckResult, CheckError> {
        let report = check_workspace(root, None, Some(&[ID.into()]))?;
        let [result] = report.results.try_into().unwrap();
        assert_eq!(result.id, ID);
        Ok(result)
    }

    #[test]
    fn checks_direct_and_inherited_path_versions() {
        const ROOT: &str = "\
workspace.members = ['crates/app']
[workspace.dependencies]
shared = { package = 'lib', path = 'crates/lib', version = '1' }
";
        const APP: &str = "\
package.name = 'app'
[dependencies]
shared.workspace = true
[target.'cfg(unix)'.build-dependencies]
direct = { package = 'lib', path = '../lib', version = '1' }
";
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        write_fixture(root, "crates/lib/Cargo.toml", "package.name = 'lib'");
        for (missing_alias, root_text, app_text) in [
            (None, ROOT.to_owned(), APP.to_owned()),
            (
                Some("shared"),
                ROOT.replace(", version = '1'", ""),
                APP.to_owned(),
            ),
            (
                Some("direct"),
                ROOT.to_owned(),
                APP.replace(", version = '1'", ""),
            ),
        ] {
            write_fixture(root, "Cargo.toml", root_text);
            write_fixture(root, "crates/app/Cargo.toml", app_text);
            let result = check(root).unwrap();
            assert_eq!(result.passed, missing_alias.is_none());
            if let Some(alias) = missing_alias {
                assert_eq!(
                    result.diagnostics,
                    [format!(
                        "crates/app/Cargo.toml: path dependency `{alias}` must also declare a version to be publishable."
                    )]
                );
            }
        }
        assert_eq!(gate_check_group(ID), None);
    }

    #[test]
    fn rejects_unsafe_paths_and_requires_a_readable_manifest() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().join("workspace");
        write_fixture(&root, "lib/Cargo.toml", "package.name = 'lib'");
        let write_root = |path| {
            write_fixture(
                &root,
                "Cargo.toml",
                format!(
                    "\
package.name = 'app'
workspace.exclude = ['lib', 'missing']
[dependencies]
lib = {{ path = {path}, version = '1' }}
"
                ),
            )
        };
        write_root("'lib'");
        assert!(check(&root).unwrap().passed);

        let absolute = serde_json::to_string(&root.join("lib")).unwrap();
        for path in [
            absolute.as_str(),
            "'C:lib'",
            "'../outside'",
            "'../workspace/lib'",
        ] {
            write_root(path);
            assert!(
                matches!(check(&root), Err(CheckError::Unavailable(..))),
                "{path}"
            );
        }
        write_root("'missing'");
        assert!(
            matches!(check(&root), Err(CheckError::Unavailable(ID, message))
            if message.contains("has no readable Cargo.toml"))
        );
    }
}
