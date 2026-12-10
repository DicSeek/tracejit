use std::collections::BTreeMap;

use semver::{Prerelease, Version, VersionReq};

use super::CheckResult;
use crate::cargo::{Dependency, Member, WorkspaceIndex};

pub(super) const ID: &str = "cargo.dep_drift";

pub(super) fn run(index: &WorkspaceIndex<'_>) -> Result<CheckResult, String> {
    let mut result = CheckResult::new(ID);
    let mut observed = BTreeMap::new();
    for &member in index.members {
        for dep in &member.declared_deps {
            let source = index.source_identity(dep, Some(member));
            let version = dep.version_requirement().transpose()?;
            let location = origin(member, dep);
            let package = dep.package.as_str();
            if !dep.workspace_inherited
                && let Some(base) = index.workspace.dependency(&dep.name)?
                && package == base.package
                && source == index.source_identity(&base, None)
                && same_requirement(&version, &base.version_requirement().transpose()?)
            {
                result.fail(format!("{location} should use `workspace = true`."));
            }
            let declared = dep.version.as_deref().unwrap_or("unspecified");
            let (first, requirement) = observed
                .entry((package, source))
                .or_insert_with(|| (format!("{location} ({declared})"), version.clone()));
            if !same_requirement(requirement, &version) {
                result.fail(format!(
                    "{location} ({declared}) and {first} use different version requirements for `{package}`."
                ));
            }
        }
    }
    Ok(result)
}

fn origin(member: &Member, dependency: &Dependency) -> String {
    let table = &dependency.declaration;
    if dependency.workspace_inherited {
        format!("{}: {table}", member.manifest)
    } else {
        format!("{}: {table}.{}", member.manifest, dependency.name)
    }
}

fn same_requirement(left: &Option<VersionReq>, right: &Option<VersionReq>) -> bool {
    if left == right {
        return true;
    }
    let (Some(left), Some(right)) = (left, right) else {
        return false;
    };
    let agree = |version: &Version| left.matches(version) == right.matches(version);
    if !agree(&Version::new(0, 0, 0)) {
        return false;
    }
    for cmp in left.comparators.iter().chain(&right.comparators) {
        // Release matching changes only at these boundaries of a comparator's range.
        let (major, minor, patch) = (cmp.major, cmp.minor.unwrap_or(0), cmp.patch.unwrap_or(0));
        let mut version = Version::new(major, minor, patch);
        let boundaries = [
            Version::new(major.saturating_add(1), 0, 0),
            Version::new(major, minor.saturating_add(1), 0),
            Version::new(major, minor, patch.saturating_add(1)),
        ];
        if !agree(&version) || !boundaries.iter().all(agree) {
            return false;
        }
        // At an admitted prerelease core, probe the minimum, each boundary and its successor.
        if !cmp.pre.is_empty() {
            let after = format!("{}.0", cmp.pre);
            for pre in ["0", cmp.pre.as_str(), &after] {
                version.pre = Prerelease::new(pre).expect("a valid prerelease boundary");
                if !agree(&version) {
                    return false;
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::ID;
    use crate::check::{check_workspace, tests::write_fixture};

    // Both the root package and its implicit path members contribute dependencies.
    const ROOT: &str = "\
package.name = 'root'
workspace.exclude = ['member/leaf']
[workspace.dependencies]
shared = { package = 'common', version = '>=1.2, <2' }
leaf = { path = 'leaf', version = '=1.2.3' }
[dependencies]
shared.workspace = true
leaf.workspace = true
member = { path = 'member' }
[build-dependencies]
git = { package = 'common', git = 'https://example.org/project', branch = 'main', version = '2' }
";
    // Distinct registries and Git refs separate a package. Paths resolve from their declaration.
    const MEMBER: &str = "\
package.name = 'member'
[dev-dependencies]
renamed = { package = 'common', version = '^1.2.0' }
alternate = { package = 'common', registry = 'other', version = '3' }
git = { package = 'common', git = 'https://example.org/project', tag = 'main', version = '3' }
[target.'cfg(unix)'.build-dependencies]
local = { package = 'leaf', path = '../leaf', version = '=1.2.3' }
other_local = { package = 'leaf', path = 'leaf', version = '2' }
";

    #[test]
    fn compares_effective_requirements_by_package_and_declared_source() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        write_fixture(root, "Cargo.toml", ROOT);
        write_fixture(root, "leaf/Cargo.toml", "package.name = 'leaf'");
        write_fixture(root, "member/leaf/Cargo.toml", "package.name = 'leaf'");
        let requested = [ID.into()];
        // Equivalence includes prereleases and applies within one source and, for reuse, one alias.
        for (old, new, expected) in [
            ("", "", ""),
            ("^1.2.0", "^1.3", "shared (workspace inherited)"),
            ("^1.2.0", "^1.2.0-alpha", "dev-dependencies.renamed"),
            ("renamed =", "shared =", "workspace = true"),
            ("\nlocal =", "\nleaf =", "workspace = true"),
            ("alternate =", "shared =", ""),
            ("tag = 'main'", "branch = 'main'", "build-dependencies.git"),
            (", version = '=1.2.3'", "", "build-dependencies.local"),
        ] {
            write_fixture(root, "member/Cargo.toml", MEMBER.replace(old, new));
            let report = check_workspace(root, None, Some(&requested)).unwrap();
            let [result] = report.results.try_into().unwrap();
            assert_eq!(result.passed, expected.is_empty(), "{old:?} -> {new:?}");
            if !expected.is_empty() {
                assert_eq!(result.diagnostics.len(), 1);
                assert!(result.diagnostics[0].contains(expected));
            }
        }
    }
}
