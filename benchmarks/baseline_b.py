"""Hand-written read-only Baseline B for the benchmark's Cargo and CI contracts.

Costs below are planning assumptions in person-minutes. Startup and execution
are measured by launching this CLI per sample. Use measured effort in the cost
model when available.
"""

import argparse
import fnmatch
import json
from pathlib import Path
import posixpath
import re
import subprocess
import sys
import tomllib

from case_builders import CARGO, CI

IMPLEMENTATION_MINUTES = 120
REVIEW_MINUTES = 30
MAINTENANCE_MINUTES_PER_100_RUNS = 10
MAX_BYTES = 4 * 1024 * 1024
CARGO_CHECKS = (
    "lockfile_present", "member_metadata", "consistent_versions", "consistent_licenses",
    "path_dependencies", "external_dependencies", "lockfile_consistency", "clean_worktree",
)


class InvalidWorkflow(ValueError):
    pass


def safe_path(root, relative):
    path = Path(relative)
    if path.is_absolute() or path.drive or ".." in path.parts:
        raise ValueError(f"Unsafe repository path: {relative}")
    result = root
    for part in path.parts:
        result = result / part
        if result.is_symlink() or not result.resolve().is_relative_to(root):
            raise ValueError(f"Unsafe repository path: {relative}")
    return result


def read(root, relative):
    path = safe_path(root, relative)
    with path.open("rb") as stream:
        raw = stream.read(MAX_BYTES + 1)
    if len(raw) > MAX_BYTES:
        raise ValueError(f"File exceeds the read limit: {relative}")
    return raw.decode("utf-8")


def check_rows(predicates):
    return [{"id": name, "status": "pass" if value else "fail"} for name, value in predicates.items()]


def dependency_tables(manifest):
    for block in (manifest, *manifest.get("target", {}).values()):
        for name in ("dependencies", "dev-dependencies", "build-dependencies"):
            yield block.get(name, {})


def dependencies(manifest, workspace):
    for table in dependency_tables(manifest):
        for alias, entry in table.items():
            if isinstance(entry, dict) and entry.get("workspace") is True:
                entry = workspace[alias]
                origin = "."
            else:
                origin = None
            spec = {"version": entry} if isinstance(entry, str) else entry
            yield spec.get("package", alias), spec, origin


def version_matches(requirement, value):
    """Common Cargo ranges used by the fixtures and template variants."""
    locked = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-([\w.-]+))?(?:\+[\w.-]+)?", value)
    if not locked:
        return False
    current = tuple(map(int, locked.groups()[:3]))
    for clause in requirement.split(","):
        clause = clause.strip()
        if clause in ("", "*"):
            continue
        parsed = re.fullmatch(r"(>=|<=|=|>|<|\^|~)?\s*(\d+)(?:\.(\d+|\*))?(?:\.(\d+|\*))?(?:-([\w.-]+))?", clause)
        if not parsed:
            return False
        op, major, minor, patch, pre = parsed.groups()
        parts = tuple(int(part) for part in (major, minor, patch) if part and part != "*")
        lower = parts + (0,) * (3 - len(parts))
        if locked[4] and (locked[4] != pre or lower != current):
            return False
        if "*" in clause:
            accepted = current[:len(parts)] == parts
        elif op == ">=":
            accepted = current >= lower
        elif op == "<=":
            accepted = current <= lower
        elif op == ">":
            accepted = current > lower
        elif op == "<":
            accepted = current < lower
        elif op == "=":
            accepted = current[:len(parts)] == parts
        else:
            index = min(len(parts) - 1, 1) if op == "~" else next(
                (index for index, number in enumerate(parts) if number), len(parts) - 1
            )
            upper = lower[:index] + (lower[index] + 1,) + (0,) * (2 - index)
            accepted = lower <= current < upper
        if not accepted:
            return False
    return True


def lock_matches(package, spec, item):
    if item["name"] != package:
        return False
    source = item.get("source")
    if "path" in spec:
        return source is None
    if "git" in spec:
        return (source or "").split("#", 1)[0].removesuffix(".git") == "git+" + spec["git"].removesuffix(".git")
    return (source or "").startswith("registry+") and version_matches(spec.get("version", "*"), item["version"])


def cargo(root, params, checkpoint=None):
    manifest = tomllib.loads(read(root, "Cargo.toml"))
    workspace = manifest["workspace"]
    package = workspace.get("package", {})
    exclusions = workspace.get("exclude", [])
    if checkpoint is not None:
        steps = {step["id"]: step for step in checkpoint["completed_steps"]}
        included = {safe_path(root, member["manifest"])
                    for member in steps["member_manifests"]["summary"]["members"]}
        clean = steps["git_state"]["summary"]["dirty"] is False
    else:
        included = {path for pattern in workspace.get("members", []) for path in root.glob(
            "Cargo.toml" if pattern == "." else f"{safe_path(root, pattern).relative_to(root).as_posix()}/Cargo.toml"
        )}
        if "package" in manifest:
            included.add(root / "Cargo.toml")
        git = subprocess.run(["git", "--no-optional-locks", "-C", str(root), "status", "--porcelain"],
                             capture_output=True, stdin=subprocess.DEVNULL, timeout=30)
        clean = git.returncode == 0 and not git.stdout
    members, declared = [], []
    for path in sorted(included):
        member = path.parent.relative_to(root).as_posix()
        if any(fnmatch.fnmatchcase(member, exclusion) for exclusion in exclusions) or "target" in Path(member).parts:
            continue
        relative = path.relative_to(root).as_posix()
        metadata = tomllib.loads(read(root, relative))
        fields = metadata["package"]
        row = {"name": fields["name"], "path": member, "manifest": relative}
        for key in ("version", "license"):
            field = fields.get(key)
            inherited = field == {"workspace": True}
            row[key] = package.get(key, "") if inherited else field if isinstance(field, str) else ""
            row[f"workspace_inherited_{key}"] = inherited
        members.append(row)
        declared.extend((row, name, spec, origin) for name, spec, origin in dependencies(
            metadata, workspace.get("dependencies", {})))
    if not members:
        raise ValueError("No Cargo workspace members")
    names = {member["name"] for member in members}
    external = []
    for member, name, spec, origin in declared:
        if "git" in spec:
            external.append("git")
        elif "path" in spec and name not in names:
            relative = posixpath.normpath(posixpath.join(origin or member["path"], spec["path"]))
            if relative.startswith("../") or relative in ("..", "/") or relative.startswith("/"):
                external.append("outside")
            elif not safe_path(root, f"{relative}/Cargo.toml").is_file():
                external.append("missing")
    lock_present = safe_path(root, "Cargo.lock").is_file()
    locked = tomllib.loads(read(root, "Cargo.lock")).get("package", []) if lock_present else []
    dependencies_names = {name for _, name, _, _ in declared}
    lock_consistent = not lock_present or (
        all(any(item["name"] == member["name"] and item.get("source") is None
                and (not member["version"] or item["version"] == member["version"])
                for item in locked) for member in members)
        and all(name in names or any(lock_matches(name, spec, item) for item in locked)
                for _, name, spec, _ in declared)
        and all(item.get("source") or item["name"] in names | dependencies_names for item in locked)
    )
    expected = {key: params.get(f"expected_{key}") or package.get(key) or members[0][key]
                for key in ("version", "license")}
    checks = dict(zip(CARGO_CHECKS, (
        lock_present or not params.get("require_lockfile", True),
        all(member["version"] and member["license"] for member in members),
        all(not expected["version"] or member["version"] == expected["version"] for member in members),
        all(not expected["license"] or member["license"] == expected["license"] for member in members),
        "missing" not in external, not external, lock_consistent, clean,
    )))
    return {"workspace": {"member_count": len(members)}, "members": members,
            "checks": check_rows(checks), "release_ready": all(checks.values())}


def workflow_triggers(text):
    """Read the benchmark GitHub Actions YAML subset (scalar, flow list, or block triggers)."""
    lines = [re.split(r"\s+#", line, maxsplit=1)[0].rstrip() for line in text.splitlines()]
    jobs = [line for line in lines if re.match(r"^jobs:\s*(?:\{\})?$", line)]
    declarations = [(index, match[1].strip()) for index, line in enumerate(lines)
                    if (match := re.fullmatch(r"""(?:on|"on"|'on')\s*:(.*)""", line))]
    if not jobs or len(declarations) != 1:
        raise InvalidWorkflow("Workflow requires a top-level on key and a jobs mapping")
    index, inline = declarations[0]
    if inline.startswith("["):
        if not inline.endswith("]"):
            raise InvalidWorkflow("Unclosed trigger list")
        return [item.strip(" \t'\"") for item in inline[1:-1].split(",") if item.strip()]
    if inline:
        if not re.fullmatch(r"""['"]?[\w-]+['"]?""", inline):
            raise ValueError("Unsupported GitHub Actions trigger form")
        return [inline.strip("'\"")]
    triggers = []
    indent = None
    for line in lines[index + 1:]:
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        spaces = len(line) - len(line.lstrip(" "))
        if not spaces:
            break
        if indent is None:
            indent = spaces
        if spaces == indent:
            match = re.match(r"""(?:-\s+)?['"]?([\w-]+)['"]?(?:\s*:|$)""", line.strip())
            if not match:
                raise ValueError("Unsupported GitHub Actions block trigger")
            triggers.append(match[1])
    return triggers


def ci(root, params):
    directory = safe_path(root, ".github/workflows")
    workflows = []
    for path in sorted(directory.iterdir()) if directory.is_dir() else []:
        if path.suffix in (".yml", ".yaml"):
            relative = path.relative_to(root).as_posix()
            try:
                triggers = workflow_triggers(read(root, relative))
            except InvalidWorkflow as error:
                return {"status": "fallback_required", "reason_code": "invalid_workflow_yaml",
                        "workflow": relative, "diagnostic": str(error)}
            workflows.append({"path": relative, "triggers": triggers})
    if not workflows:
        raise ValueError("No GitHub Actions workflows")
    paths = {row["path"] for row in workflows}
    checks = {f"workflow:{name}": f".github/workflows/{name}" in paths
              for name in params.get("required_workflows", [])}
    for row in workflows:
        for trigger in params.get("required_triggers", []):
            checks[f"trigger:{row['path']}:{trigger}"] = trigger in row["triggers"]
    for rule in params.get("rules", []):
        try:
            text = read(root, rule["file"])
        except FileNotFoundError:
            checks[f"rule:{rule['id']}"] = False
        else:
            checks[f"rule:{rule['id']}"] = (all(word in text for word in rule.get("contains", []))
                                             and all(word not in text for word in rule.get("not_contains", [])))
    return {"workflows": workflows, "workflow_count": len(workflows),
            "checks": check_rows(checks), "compliant": all(checks.values())}


def audit(skill, root, params):
    root = root.resolve(strict=True)
    result = {CARGO: cargo, CI: ci}[skill](root, params)
    return {"schema_version": 1, "skill_id": skill, **result}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--skill", choices=[CARGO, CI], required=True)
    parser.add_argument("--workspace-root", required=True, type=Path)
    parser.add_argument("--params", default="{}", type=json.loads)
    args = parser.parse_args()
    try:
        report = audit(args.skill, args.workspace_root, args.params)
    except (OSError, KeyError, ValueError, TypeError) as error:
        print(str(error), file=sys.stderr)
        return 1
    print(json.dumps(report, ensure_ascii=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
