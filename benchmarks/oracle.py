#!/usr/bin/env python3
"""Independent structural and Ground-Truth Oracle for tracejit reports (Python 3.11+ stdlib)."""
import argparse
import fnmatch
import json
import pathlib
import re
import subprocess
import sys
import tomllib


def _git_dirty(workspace_root: pathlib.Path) -> tuple[bool, bool | None]:
    """Return (is_git_worktree, dirty) for workspace_root."""
    try:
        inside = subprocess.run(
            ["git", "-C", str(workspace_root), "rev-parse", "--is-inside-work-tree"],
            capture_output=True,
            text=True,
            check=False,
        )
        if inside.returncode != 0 or inside.stdout.strip().lower() != "true":
            return False, None
        status = subprocess.run(
            ["git", "-C", str(workspace_root), "status", "--porcelain"],
            capture_output=True,
            text=True,
            check=False,
        )
        if status.returncode != 0:
            return True, None
        return True, bool(status.stdout.strip())
    except OSError:
        return False, None


def _strip_yaml_quotes(value: str) -> str:
    value = value.strip()
    if len(value) >= 2 and value[0] == value[-1] and value[0] in ("'", '"'):
        return value[1:-1]
    return value


def _strip_yaml_comment(line: str) -> str:
    in_single = False
    in_double = False
    for idx, ch in enumerate(line):
        if ch == "'" and not in_double:
            in_single = not in_single
        elif ch == '"' and not in_single:
            in_double = not in_double
        elif ch == "#" and not in_single and not in_double:
            if idx == 0 or line[idx - 1].isspace():
                return line[:idx]
    return line


def _parse_workflow_yaml(text: str) -> tuple[list[str], bool]:
    """Parse top-level GitHub Actions 'on' triggers and 'jobs' presence using stdlib only."""
    lines = text.splitlines()
    triggers: list[str] = []
    has_on = False
    has_jobs = False
    idx = 0
    while idx < len(lines):
        raw = _strip_yaml_comment(lines[idx])
        if not raw.strip() or raw.strip() in ("---", "..."):
            idx += 1
            continue
        indent = len(raw) - len(raw.lstrip(" "))
        stripped = raw.strip()
        if indent == 0:
            if stripped == "jobs:" or stripped.startswith("jobs:"):
                has_jobs = True
            match = re.match(r"""^(?:"on"|'on'|on)\s*:(.*)$""", stripped)
            if match:
                has_on = True
                rest = match.group(1).strip()
                if rest.startswith("[") and not rest.endswith("]"):
                    raise ValueError("unclosed inline trigger list")
                if rest.startswith("[") and rest.endswith("]"):
                    inner = rest[1:-1].strip()
                    if inner:
                        triggers.extend(
                            _strip_yaml_quotes(item) for item in inner.split(",") if item.strip()
                        )
                    idx += 1
                    continue
                if rest and not rest.startswith("{"):
                    triggers.append(_strip_yaml_quotes(rest))
                    idx += 1
                    continue
                # Block list or mapping under `on:`
                idx += 1
                sub_indent: int | None = None
                while idx < len(lines):
                    sub_raw = _strip_yaml_comment(lines[idx])
                    if not sub_raw.strip():
                        idx += 1
                        continue
                    cur_indent = len(sub_raw) - len(sub_raw.lstrip(" "))
                    if cur_indent <= 0:
                        break
                    if sub_indent is None:
                        sub_indent = cur_indent
                    if cur_indent == sub_indent:
                        sub_stripped = sub_raw.strip()
                        if sub_stripped.startswith("- "):
                            item = _strip_yaml_quotes(sub_stripped[2:].strip())
                            if item:
                                triggers.append(item)
                        elif ":" in sub_stripped:
                            key = sub_stripped.split(":", 1)[0].strip()
                            key = _strip_yaml_quotes(key)
                            if key:
                                triggers.append(key)
                    idx += 1
                continue
        idx += 1
    if not has_on:
        raise ValueError("missing top-level 'on' trigger declaration")
    if not has_jobs:
        raise ValueError("missing top-level 'jobs' mapping")
    return triggers, has_jobs


def _match_manifest_pattern(pattern: str, rel_manifest: str) -> bool:
    pat = pattern.rstrip("/")
    target = "Cargo.toml" if pat == "." else f"{pat}/Cargo.toml"
    return fnmatch.fnmatchcase(rel_manifest, target)


def _expand_workspace_members(
    workspace_root: pathlib.Path, member_patterns: list[str], exclude_patterns: list[str]
) -> list[str]:
    manifests: list[str] = []
    for path in workspace_root.rglob("Cargo.toml"):
        rel = path.relative_to(workspace_root).as_posix()
        if rel.startswith("target/") or "/target/" in rel:
            continue
        if any(_match_manifest_pattern(p, rel) for p in member_patterns) and not any(
            _match_manifest_pattern(p, rel) for p in exclude_patterns
        ):
            member_dir = "." if rel == "Cargo.toml" else rel[: -len("/Cargo.toml")]
            manifests.append(member_dir)
    return sorted(set(manifests))


def _resolve_inherited_str(
    pkg_val: object, ws_val: object
) -> tuple[str, bool]:
    if pkg_val is None:
        return "", False
    if isinstance(pkg_val, str):
        return pkg_val, False
    if isinstance(pkg_val, dict) and pkg_val.get("workspace") is True and len(pkg_val) == 1:
        return (ws_val if isinstance(ws_val, str) else ""), True
    return "", False


def _parse_semver(ver: str) -> tuple[int, int, int, str] | None:
    core, _, pre = ver.partition("-")
    core, _, _ = core.partition("+")
    parts = core.split(".")
    if len(parts) != 3 or not all(p.isdigit() for p in parts):
        return None
    return int(parts[0]), int(parts[1]), int(parts[2]), pre


def _semver_matches(req: str, ver_str: str) -> bool:
    parsed = _parse_semver(ver_str)
    if parsed is None:
        return False
    v_maj, v_min, v_pat, v_pre = parsed
    for clause in req.split(","):
        c = clause.strip()
        if not c or c == "*":
            continue
        if c.startswith("^"):
            base = c[1:].strip()
            nums = [int(x) for x in base.split(".") if x.isdigit()]
            if not nums:
                return False
            maj = nums[0]
            min_v = nums[1] if len(nums) > 1 else 0
            pat = nums[2] if len(nums) > 2 else 0
            if (v_maj, v_min, v_pat) < (maj, min_v, pat):
                return False
            if maj > 0:
                upper = (maj + 1, 0, 0)
            elif min_v > 0:
                upper = (0, min_v + 1, 0)
            elif len(nums) >= 3:
                upper = (0, 0, pat + 1)
            else:
                upper = (0, 1, 0)
            if (v_maj, v_min, v_pat) >= upper:
                return False
        elif c.startswith("~"):
            base = c[1:].strip()
            nums = [int(x) for x in base.split(".") if x.isdigit()]
            if not nums:
                return False
            maj = nums[0]
            min_v = nums[1] if len(nums) > 1 else 0
            pat = nums[2] if len(nums) > 2 else 0
            if (v_maj, v_min, v_pat) < (maj, min_v, pat):
                return False
            upper = (maj + 1, 0, 0) if len(nums) == 1 else (maj, min_v + 1, 0)
            if (v_maj, v_min, v_pat) >= upper:
                return False
        elif c.startswith(">="):
            nums = [int(x) for x in c[2:].strip().split(".") if x.isdigit()]
            t = (nums[0], nums[1] if len(nums) > 1 else 0, nums[2] if len(nums) > 2 else 0)
            if (v_maj, v_min, v_pat) < t:
                return False
        elif c.startswith("<="):
            nums = [int(x) for x in c[2:].strip().split(".") if x.isdigit()]
            t = (nums[0], nums[1] if len(nums) > 1 else 0, nums[2] if len(nums) > 2 else 0)
            if (v_maj, v_min, v_pat) > t:
                return False
        elif c.startswith(">"):
            nums = [int(x) for x in c[1:].strip().split(".") if x.isdigit()]
            t = (nums[0], nums[1] if len(nums) > 1 else 0, nums[2] if len(nums) > 2 else 0)
            if (v_maj, v_min, v_pat) <= t:
                return False
        elif c.startswith("<"):
            nums = [int(x) for x in c[1:].strip().split(".") if x.isdigit()]
            t = (nums[0], nums[1] if len(nums) > 1 else 0, nums[2] if len(nums) > 2 else 0)
            if (v_maj, v_min, v_pat) >= t:
                return False
        elif c.startswith("="):
            nums = [int(x) for x in c[1:].strip().split(".") if x.isdigit()]
            t = (nums[0], nums[1] if len(nums) > 1 else 0, nums[2] if len(nums) > 2 else 0)
            if (v_maj, v_min, v_pat) != t:
                return False
        else:
            # Bare version in Cargo means caret requirement.
            if not _semver_matches(f"^{c}", ver_str):
                return False
    return True


def _collect_deps(manifest: dict, ws_deps: dict) -> list[dict]:
    deps: list[dict] = []

    def parse_entry(name: str, val: object, ws_inherited: bool = False) -> dict | None:
        if isinstance(val, str):
            return {"name": name, "package": name, "kind": "registry", "version": val, "source": None}
        if isinstance(val, dict):
            pkg = val.get("package", name)
            if val.get("workspace") is True:
                if ws_inherited or name not in ws_deps:
                    return None
                return parse_entry(name, ws_deps[name], ws_inherited=True)
            if "path" in val:
                return {"name": name, "package": pkg, "kind": "path", "path": val["path"]}
            if "git" in val:
                return {"name": name, "package": pkg, "kind": "git", "url": val["git"]}
            reg = val.get("registry")
            return {
                "name": name,
                "package": pkg,
                "kind": "registry",
                "version": val.get("version"),
                "source": f"registry+{reg}" if reg else None,
            }
        return None

    for table in ("dependencies", "dev-dependencies", "build-dependencies"):
        tbl = manifest.get(table)
        if isinstance(tbl, dict):
            for dep_name, dep_val in tbl.items():
                parsed = parse_entry(dep_name, dep_val)
                if parsed is not None:
                    deps.append(parsed)
    targets = manifest.get("target")
    if isinstance(targets, dict):
        for target_cfg in targets.values():
            if isinstance(target_cfg, dict):
                for table in ("dependencies", "dev-dependencies", "build-dependencies"):
                    tbl = target_cfg.get(table)
                    if isinstance(tbl, dict):
                        for dep_name, dep_val in tbl.items():
                            parsed = parse_entry(dep_name, dep_val)
                            if parsed is not None:
                                deps.append(parsed)
    return deps


def _normalize_relative(member_dir: str, dep_path: str) -> str:
    parts = [] if member_dir == "." else member_dir.split("/")
    for part in dep_path.replace("\\", "/").split("/"):
        if part in ("", "."):
            continue
        if part == "..":
            if parts and parts[-1] != "..":
                parts.pop()
            else:
                parts.append("..")
        else:
            parts.append(part)
    return "/".join(parts) if parts else "."


def compute_cargo_ground_truth(workspace_root: pathlib.Path, params: dict) -> dict:
    root_toml_path = workspace_root / "Cargo.toml"
    if not root_toml_path.is_file():
        return {"error": "Cargo.toml is missing"}
    root_manifest = tomllib.loads(root_toml_path.read_text(encoding="utf-8"))
    workspace = root_manifest.get("workspace")
    if not isinstance(workspace, dict):
        return {"error": "Root Cargo.toml has no [workspace] table"}

    ws_pkg = workspace.get("package", {}) if isinstance(workspace.get("package"), dict) else {}
    ws_deps = workspace.get("dependencies", {}) if isinstance(workspace.get("dependencies"), dict) else {}
    member_patterns = workspace.get("members", [])
    exclude_patterns = workspace.get("exclude", [])
    member_dirs = _expand_workspace_members(workspace_root, member_patterns, exclude_patterns)

    members = []
    for member_dir in member_dirs:
        rel_manifest = "Cargo.toml" if member_dir == "." else f"{member_dir}/Cargo.toml"
        m_data = tomllib.loads((workspace_root / rel_manifest).read_text(encoding="utf-8"))
        pkg = m_data.get("package", {})
        name = pkg.get("name", "")
        version, ver_inh = _resolve_inherited_str(pkg.get("version"), ws_pkg.get("version"))
        license_val, lic_inh = _resolve_inherited_str(pkg.get("license"), ws_pkg.get("license"))
        deps = _collect_deps(m_data, ws_deps)
        members.append({
            "name": name,
            "path": member_dir,
            "manifest": rel_manifest,
            "version": version,
            "license": license_val,
            "workspace_inherited_version": ver_inh,
            "workspace_inherited_license": lic_inh,
            "deps": deps,
        })

    member_names = {m["name"] for m in members}
    declared_external = []
    for member in members:
        for dep in member["deps"]:
            if dep["kind"] == "path" and dep["package"] not in member_names:
                joined = _normalize_relative(member["path"], dep["path"])
                if joined.startswith(".."):
                    declared_external.append(("outside_workspace", dep))
                elif (workspace_root / joined / "Cargo.toml").is_file():
                    declared_external.append(("present", dep))
                else:
                    declared_external.append(("missing", dep))
            elif dep["kind"] == "git":
                declared_external.append(("git_requires_review", dep))

    lock_path = workspace_root / "Cargo.lock"
    lock_present = lock_path.is_file()
    lock_packages = []
    if lock_present:
        lock_data = tomllib.loads(lock_path.read_text(encoding="utf-8"))
        lock_packages = lock_data.get("package", [])

    lock_ok = True
    if lock_present:
        for member in members:
            if not any(
                p.get("name") == member["name"]
                and p.get("source") is None
                and (not member["version"] or p.get("version") == member["version"])
                for p in lock_packages
            ):
                lock_ok = False
                break
            for dep in member["deps"]:
                if dep["package"] in member_names:
                    continue
                if dep["kind"] == "registry":
                    req = dep.get("version")
                    if req is not None:
                        if not any(
                            p.get("name") == dep["package"]
                            and isinstance(p.get("source"), str)
                            and p["source"].startswith("registry+")
                            and _semver_matches(req, p.get("version", ""))
                            for p in lock_packages
                        ):
                            lock_ok = False
                            break
                    else:
                        if not any(
                            p.get("name") == dep["package"]
                            and isinstance(p.get("source"), str)
                            and p["source"].startswith("registry+")
                            for p in lock_packages
                        ):
                            lock_ok = False
                            break
                elif dep["kind"] == "git":
                    url = dep["url"].removesuffix(".git")
                    if not any(
                        p.get("name") == dep["package"]
                        and isinstance(p.get("source"), str)
                        and p["source"].startswith("git+")
                        and p["source"][4:].split("#", 1)[0].removesuffix(".git") == url
                        for p in lock_packages
                    ):
                        lock_ok = False
                        break
                elif dep["kind"] == "path":
                    if not any(
                        p.get("name") == dep["package"] and p.get("source") is None
                        for p in lock_packages
                    ):
                        lock_ok = False
                        break
            if not lock_ok:
                break
        if lock_ok:
            all_dep_pkgs = {d["package"] for m in members for d in m["deps"]}
            for p in lock_packages:
                if p.get("source") is None and p.get("name") not in member_names and p.get("name") not in all_dep_pkgs:
                    lock_ok = False
                    break

    require_lockfile = params.get("require_lockfile", True)
    expected_version = params.get("expected_version") or ws_pkg.get("version") or (members[0]["version"] if members else None)
    expected_license = params.get("expected_license") or ws_pkg.get("license") or (members[0]["license"] if members else None)
    _, dirty = _git_dirty(workspace_root)

    checks = {
        "lockfile_present": "pass" if (lock_present or not require_lockfile) else "fail",
        "member_metadata": "pass" if all(m["version"] and m["license"] for m in members) else "fail",
        "consistent_versions": "pass" if (not expected_version or all(m["version"] == expected_version for m in members)) else "fail",
        "consistent_licenses": "pass" if (not expected_license or all(m["license"] == expected_license for m in members)) else "fail",
        "path_dependencies": "pass" if not any(status == "missing" for status, _ in declared_external) else "fail",
        "external_dependencies": "pass" if all(status == "present" for status, _ in declared_external) else "fail",
        "lockfile_consistency": "pass" if lock_ok else "fail",
        "clean_worktree": "pass" if dirty is False else "fail",
    }
    release_ready = all(status == "pass" for status in checks.values()) and dirty is False
    return {
        "members": members,
        "checks": checks,
        "release_ready": release_ready,
    }


def compute_ci_ground_truth(workspace_root: pathlib.Path, params: dict | None) -> dict:
    wf_dir = workspace_root / ".github" / "workflows"
    wf_paths = []
    if wf_dir.is_dir():
        wf_paths = sorted(
            [p for p in wf_dir.iterdir() if p.is_file() and p.suffix in (".yml", ".yaml")],
            key=lambda p: p.relative_to(workspace_root).as_posix(),
        )
    if not wf_paths:
        return {"error": "No GitHub Actions workflow exists under .github/workflows"}
    workflows = []
    for p in wf_paths:
        rel = p.relative_to(workspace_root).as_posix()
        triggers, _ = _parse_workflow_yaml(p.read_text(encoding="utf-8"))
        workflows.append({"path": rel, "triggers": triggers})

    checks: dict[str, str] = {}
    if params is not None:
        wf_path_set = {w["path"] for w in workflows}
        for req in params.get("required_workflows", []):
            expected = f".github/workflows/{req}"
            checks[f"workflow:{req}"] = "pass" if expected in wf_path_set else "fail"
        for wf in workflows:
            for trig in params.get("required_triggers", []):
                checks[f"trigger:{wf['path']}:{trig}"] = "pass" if trig in wf["triggers"] else "fail"
        for rule in params.get("rules", []):
            rule_path = workspace_root / rule["file"]
            if not rule_path.is_file():
                checks[f"rule:{rule['id']}"] = "fail"
            else:
                text = rule_path.read_text(encoding="utf-8")
                ok = all(n in text for n in rule.get("contains", [])) and all(
                    n not in text for n in rule.get("not_contains", [])
                )
                checks[f"rule:{rule['id']}"] = "pass" if ok else "fail"
    return {
        "workflow_count": len(workflows),
        "workflows": workflows,
        "checks": checks,
    }


def validate(
    report: dict,
    workspace_root: pathlib.Path | None = None,
    params: dict | None = None,
) -> list[str]:
    if report.get("schema_version") != 1:
        return ["Unsupported schema_version"]
    if report.get("status") == "fallback_required":
        if (workspace_root is None or report.get("skill_id") != "repo_ci_compliance"
                or report.get("reason_code") != "invalid_workflow_yaml"):
            return ["Unsupported fallback claim"]
        # The frozen malformed fixture has an unclosed top-level flow sequence.
        # Other YAML syntax errors need a separate independent ground truth.
        path = report.get("workflow")
        if not isinstance(path, str) or not re.fullmatch(r"\.github/workflows/[\w.-]+\.ya?ml", path):
            return ["Fallback must identify the malformed workflow"]
        candidate = workspace_root / path
        if (candidate.is_symlink() or not candidate.is_file()
                or not candidate.resolve().is_relative_to(workspace_root.resolve())):
            return ["Fallback workflow is missing or outside the workspace"]
        try:
            _parse_workflow_yaml(candidate.read_text(encoding="utf-8"))
        except ValueError as error:
            if str(error) == "unclosed inline trigger list":
                return []
        return ["Independent oracle did not reproduce the registered YAML error"]
    checks = report.get("checks")
    if not isinstance(checks, list) or any(
        not isinstance(check, dict) or check.get("status") not in ("pass", "fail", "not_applicable")
        for check in checks
    ):
        return ["Malformed check statuses"]
    errors: list[str] = []
    skill_id = report.get("skill_id")
    if skill_id == "rust_workspace_preflight":
        expected = all(check.get("status") == "pass" for check in checks)
        if report.get("release_ready") is not expected:
            errors.append("release_ready disagrees with the independent check conjunction")
        names = [member.get("name") for member in report.get("members", [])]
        if len(names) != len(set(names)):
            errors.append("Duplicate member package names")
        if workspace_root is not None:
            gt = compute_cargo_ground_truth(workspace_root, params or {})
            if "error" in gt:
                errors.append(f"Ground truth error: {gt['error']}")
                return errors
            gt_members = {(m["name"], m["path"], m["version"], m["license"]) for m in gt["members"]}
            rep_members = {
                (m.get("name"), m.get("path"), m.get("version"), m.get("license"))
                for m in report.get("members", [])
            }
            if rep_members != gt_members:
                missing = sorted(gt_members - rep_members)
                extra = sorted(rep_members - gt_members)
                errors.append(
                    f"Workspace members mismatch ground truth (missing={missing}, extra={extra})"
                )
            ws_info = report.get("workspace", {})
            if ws_info.get("member_count") != len(gt["members"]):
                errors.append(
                    f"workspace.member_count={ws_info.get('member_count')} disagrees with ground truth {len(gt['members'])}"
                )
            rep_checks = {c.get("id"): c.get("status") for c in checks}
            for cid, expected_status in gt["checks"].items():
                actual_status = rep_checks.get(cid)
                if actual_status != expected_status:
                    errors.append(
                        f"Check '{cid}' reported '{actual_status}' but ground truth is '{expected_status}'"
                    )
            if report.get("release_ready") is not gt["release_ready"]:
                errors.append(
                    f"release_ready={report.get('release_ready')} disagrees with ground truth {gt['release_ready']}"
                )
    elif skill_id == "repo_ci_compliance":
        expected = all(check.get("status") == "pass" for check in checks)
        if report.get("compliant") is not expected:
            errors.append("compliant disagrees with the independent check conjunction")
        if report.get("workflow_count") != len(report.get("workflows", [])):
            errors.append("workflow_count disagrees with workflow evidence")
        if workspace_root is not None:
            gt = compute_ci_ground_truth(workspace_root, params)
            if "error" in gt:
                errors.append(f"Ground truth error: {gt['error']}")
                return errors
            if report.get("workflow_count") != gt["workflow_count"]:
                errors.append(
                    f"workflow_count={report.get('workflow_count')} disagrees with ground truth {gt['workflow_count']}"
                )
            gt_wfs = {w["path"]: set(w["triggers"]) for w in gt["workflows"]}
            rep_wfs = {
                w.get("path"): set(w.get("triggers", []))
                for w in report.get("workflows", [])
                if isinstance(w, dict)
            }
            if set(rep_wfs.keys()) != set(gt_wfs.keys()):
                errors.append(
                    f"Workflows mismatch ground truth (expected={sorted(gt_wfs)}, actual={sorted(rep_wfs)})"
                )
            else:
                for wf_path, gt_trigs in gt_wfs.items():
                    if rep_wfs[wf_path] != gt_trigs:
                        errors.append(
                            f"Workflow '{wf_path}' triggers {sorted(rep_wfs[wf_path])} disagree with ground truth {sorted(gt_trigs)}"
                        )
            rep_checks = {c.get("id"): c.get("status") for c in checks}
            if params is not None:
                for cid, expected_status in gt["checks"].items():
                    actual_status = rep_checks.get(cid)
                    if actual_status != expected_status:
                        errors.append(
                            f"Check '{cid}' reported '{actual_status}' but ground truth is '{expected_status}'"
                        )
                expected_compliant = all(s == "pass" for s in gt["checks"].values())
                if report.get("compliant") is not expected_compliant:
                    errors.append(
                        f"compliant={report.get('compliant')} disagrees with ground truth {expected_compliant}"
                    )
            else:
                # Even without --params, verify any workflow: or trigger: checks present in the report.
                for cid, actual_status in rep_checks.items():
                    if isinstance(cid, str) and cid.startswith("workflow:"):
                        req = cid[len("workflow:") :]
                        exp = "pass" if f".github/workflows/{req}" in gt_wfs else "fail"
                        if actual_status != exp:
                            errors.append(
                                f"Check '{cid}' reported '{actual_status}' but ground truth is '{exp}'"
                            )
                    elif isinstance(cid, str) and cid.startswith("trigger:"):
                        rest = cid[len("trigger:") :]
                        if ":" in rest:
                            wf_path, trig = rest.rsplit(":", 1)
                            exp = "pass" if trig in gt_wfs.get(wf_path, set()) else "fail"
                            if actual_status != exp:
                                errors.append(
                                    f"Check '{cid}' reported '{actual_status}' but ground truth is '{exp}'"
                                )
    else:
        errors.append("Unknown skill")
    return errors


def main():
    parser = argparse.ArgumentParser(
        description="Independent structural and Ground-Truth Oracle for tracejit reports"
    )
    parser.add_argument("report", help="JSON fast_result object or its result field")
    parser.add_argument(
        "--workspace-root",
        type=pathlib.Path,
        default=None,
        help="Path to the real repository root for independent Ground-Truth verification",
    )
    parser.add_argument(
        "--params",
        default=None,
        help="Optional JSON file path or inline JSON object of skill parameters",
    )
    args = parser.parse_args()
    with open(args.report, encoding="utf-8") as source:
        envelope = json.load(source)
    report = envelope.get("result", envelope)
    params = None
    if args.params is not None:
        param_path = pathlib.Path(args.params)
        if param_path.is_file():
            params = json.loads(param_path.read_text(encoding="utf-8"))
        else:
            params = json.loads(args.params)
    errors = validate(report, workspace_root=args.workspace_root, params=params)
    print(
        json.dumps(
            {
                "oracle_validated": not errors,
                "ground_truth_checked": args.workspace_root is not None,
                "errors": errors,
            },
            indent=2,
        )
    )
    sys.exit(bool(errors))


if __name__ == "__main__":
    main()


