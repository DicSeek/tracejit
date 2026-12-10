use std::collections::BTreeMap;
use std::path::{Component, Path};

use super::{
    Dependency, DependencySource, Member, Workspace, inherited_string, inherits_workspace,
    member_manifest_path, parse_dependency,
};

/// A view of the manifests and resolved declarations from a successful preflight.
pub(crate) struct WorkspaceIndex<'a> {
    pub(crate) workspace: &'a Workspace,
    pub(crate) members: &'a [&'a Member],
    pub(super) root: &'a Path,
    pub(super) manifest_reads: &'a BTreeMap<String, String>,
}

impl<'a> WorkspaceIndex<'a> {
    /// Resolve a flattened package field and indicate whether it was inherited.
    pub(crate) fn package_field(
        &self,
        member: &'a Member,
        field: &str,
    ) -> Result<(Option<&'a toml::Value>, bool), String> {
        match member.package_fields.get(field) {
            Some(toml::Value::Table(table)) if inherits_workspace(table) => Ok((
                self.workspace
                    .package
                    .as_ref()
                    .and_then(|package| package.fields.get(field)),
                true,
            )),
            Some(toml::Value::Table(_)) => Err(format!(
                "{}: package.{field} can only inherit with '{field}.workspace = true'.",
                member.manifest
            )),
            value => Ok((value, false)),
        }
    }

    pub(crate) fn source_identity(
        &self,
        dependency: &Dependency,
        member: Option<&Member>,
    ) -> DependencySource {
        let declaration_dir = member.map_or(".", |member| member.path.as_str());
        if let Some(path) = dependency.resolved_path(self.root, declaration_dir) {
            return DependencySource::Path { path };
        }
        match &dependency.source {
            DependencySource::Registry { source }
                if source.as_deref() == Some("registry+crates-io") =>
            {
                DependencySource::Registry { source: None }
            }
            source => source.clone(),
        }
    }

    /// Returns true for a relative path dependency with a manifest read by preflight.
    pub(crate) fn validate_path_dependency(
        &self,
        dependency: &Dependency,
        member: &Member,
    ) -> Result<bool, &'static str> {
        const UNSAFE_PATH: &str = "must use a relative path within the workspace";
        let DependencySource::Path { path } = &dependency.source else {
            return Ok(false);
        };
        let path_text = path.to_str().ok_or(UNSAFE_PATH)?;
        if path_text.starts_with('\\')
            || matches!(path_text.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic())
        {
            return Err(UNSAFE_PATH);
        }
        let mut depth = Path::new(dependency.declaration_dir(&member.path))
            .components()
            .filter(|part| matches!(part, Component::Normal(_)))
            .count();
        for part in path.components() {
            match part {
                Component::Normal(_) => depth += 1,
                Component::ParentDir => depth = depth.checked_sub(1).ok_or(UNSAFE_PATH)?,
                Component::CurDir => {}
                Component::Prefix(_) | Component::RootDir => return Err(UNSAFE_PATH),
            }
        }
        let directory = dependency
            .workspace_path(self.root, &member.path)
            .ok_or(UNSAFE_PATH)?;
        if !self
            .manifest_reads
            .contains_key(&member_manifest_path(&directory))
        {
            return Err("has no readable Cargo.toml");
        }
        Ok(true)
    }
}

impl Workspace {
    pub(crate) fn dependency(&self, name: &str) -> Result<Option<Dependency>, String> {
        let Some(value) = self.dependencies.get(name) else {
            return Ok(None);
        };
        let dependency = parse_dependency(name, value, "workspace.dependencies")?;
        if dependency.source == DependencySource::Workspace {
            return Err(format!(
                "Workspace dependency '{name}' cannot recursively inherit itself."
            ));
        }
        Ok(Some(dependency))
    }

    pub(crate) fn package_string(&self, field: &str) -> Result<Option<&str>, String> {
        let Some(package) = &self.package else {
            return Ok(None);
        };
        match field {
            "version" => Ok(package.version.as_deref()),
            "license" => Ok(package.license.as_deref()),
            _ => match package.fields.get(field) {
                None => Ok(None),
                Some(toml::Value::String(value)) => Ok(Some(value)),
                Some(_) => Err(format!(
                    "Cargo.toml: workspace.package.{field} must be a string."
                )),
            },
        }
    }
}

impl Member {
    pub(crate) fn package_string<'a>(
        &'a self,
        field: &str,
        workspace_value: Option<&'a str>,
    ) -> Result<(Option<&'a str>, bool), String> {
        inherited_string(
            self.package_fields.get(field),
            workspace_value,
            field,
            &self.manifest,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::cargo::{PreflightOutcome, run_for_standard_checks};

    #[test]
    fn index_preserves_dependency_origins_and_versions_alongside_paths() {
        const ROOT: &str = "\
[package]
name = 'root'
publish = false
[workspace]
[workspace.package]
rust-version = '1.95'
[workspace.dependencies]
shared = { path = 'child', package = 'resolved', version = '1.2' }
[dependencies]
shared.workspace = true
[dev-dependencies]
direct = { path = 'child', package = 'resolved', version = '=1.2.3' }
";
        const CHILD: &str = "[package]\nname = 'resolved'\nversion = '1.2.3'\n";
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        fs::write(root.join("Cargo.toml"), ROOT).unwrap();
        fs::create_dir(root.join("child")).unwrap();
        fs::write(root.join("child/Cargo.toml"), CHILD).unwrap();

        let mut inspect = |index: WorkspaceIndex<'_>| {
            let [root, child] = index.members else {
                panic!("expected root and child")
            };
            assert_eq!(root.manifest, "Cargo.toml");
            assert_eq!(child.manifest, "child/Cargo.toml");
            assert_eq!(root.package_fields["publish"].as_bool(), Some(false));
            assert_eq!(
                index.workspace.package_string("rust-version").unwrap(),
                Some("1.95")
            );
            for (dependency, (alias, inherited, requirement)) in root
                .declared_deps
                .iter()
                .zip([("shared", true, "^1.2"), ("direct", false, "=1.2.3")])
            {
                assert_eq!(dependency.name, alias);
                assert_eq!(dependency.package, "resolved");
                assert_eq!(dependency.workspace_inherited, inherited);
                assert!(
                    matches!(&dependency.source, DependencySource::Path { path } if path == Path::new("child"))
                );
                assert_eq!(
                    dependency
                        .version_requirement()
                        .unwrap()
                        .unwrap()
                        .to_string(),
                    requirement
                );
            }
            assert_eq!(root.declared_deps.len(), 2);
        };
        let outcome = run_for_standard_checks(
            root,
            "root".into(),
            &serde_json::Value::Null,
            Some(&mut inspect),
        )
        .unwrap();
        let PreflightOutcome::Report {
            report, checkpoint, ..
        } = outcome
        else {
            panic!("expected a report")
        };
        assert_eq!(
            report["members"][0]["dependencies"][0]["requirement"],
            serde_json::json!({"path": "child"})
        );
        assert_eq!(checkpoint.read_bytes, (ROOT.len() + CHILD.len()) as u64);
    }
}
