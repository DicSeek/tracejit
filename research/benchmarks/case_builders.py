"""Deterministic, isolated Git fixtures for the registered benchmark cases."""

from dataclasses import dataclass
import json
import os
from pathlib import Path
import subprocess

CARGO = "rust_workspace_preflight"
CI = "repo_ci_compliance"
LICENSE = "GPL-3.0-only"
FIXED_CASES = (
    "cargo_healthy", "cargo_business_failure", "cargo_late_deopt",
    "ci_healthy", "ci_missing_workflow", "ci_missing_trigger", "ci_invalid_yaml",
)
NORMAL_VARIANTS = tuple(f"{family}_normal_{index}" for family in ("cargo", "ci") for index in range(1, 7))
FILE_FAULTS = ("symlink_escape", "path_traversal", "oversize_file", "bad_cargo_toml", "invalid_params")
TICKET_FAULTS = ("wrong_session", "expired", "drift_before_resume", "drift_before_complete")


@dataclass(frozen=True)
class Case:
    name: str
    root: Path
    skill: str
    params: dict
    expected_status: str
    expected_verdict: bool | None

    def request(self):
        return {"skill_id": self.skill, "workspace_root": str(self.root), "params": self.params}


def write(root, relative, text):
    path = root / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")
    return path


def git_commit(root):
    # Do not inherit identity, filters, hooks, signing or line-ending settings.
    env = {key: value for key, value in os.environ.items() if not key.upper().startswith("GIT_")}
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
               GIT_AUTHOR_DATE="2000-01-01T00:00:00Z", GIT_COMMITTER_DATE="2000-01-01T00:00:00Z")
    git = ["git", "-C", str(root), "-c", "core.autocrlf=false", "-c", "core.hooksPath=.git/no-hooks",
           "-c", "user.name=Tracejit Benchmark", "-c", "user.email=benchmark@example.invalid",
           "-c", "commit.gpgsign=false"]
    for args in (["init", "--quiet", "--initial-branch=main", "--template="], ["add", "--all"],
                 ["commit", "--quiet", "-m", "Frozen benchmark fixture"]):
        subprocess.run(git + args, env=env, stdin=subprocess.DEVNULL, capture_output=True, check=True)


def _cargo(root, variant=0, *, business=False, late=False):
    version = f"1.{variant}.0"
    names = ("alpha", "beta", "omega") + (("zeta",) if variant % 2 else ())
    patterns = ["crates/*"] if variant % 2 == 0 else [f"crates/{name}" for name in names]
    license_line = f'license = "{LICENSE}"'
    write(root, "Cargo.toml", f"""[workspace]
resolver = "2"
members = {json.dumps(patterns)}
exclude = ["crates/ignored"]
[workspace.package]
version = "{version}"
{license_line}
[workspace.dependencies]
beta = {{ path = "crates/beta" }}
""")
    lock = ["version = 4\n"]
    for index, name in enumerate(names):
        license_field = "" if business and name == "omega" else (
            license_line if index == 1 and variant % 2 else "license.workspace = true"
        )
        text = f'[package]\nname = "{name}"\nversion.workspace = true\n{license_field}\n'
        if name == "alpha":
            text += "\n[dependencies]\nbeta.workspace = true\n"
        if late:
            text += "\n# " + "checkpoint fixture " * 32 + "\n"
        if late and name == "omega":
            # VersionReq::parse runs after git_state, root_manifest and member_manifests.
            text += '\n[dependencies]\nexample-registry = "not-semver"\n'
        write(root, f"crates/{name}/Cargo.toml", text)
        write(root, f"crates/{name}/src/lib.rs", f"pub fn {name}() {{}}\n")
        deps = ('dependencies = ["beta"]\n' if name == "alpha" else
                'dependencies = ["example-registry"]\n' if late and name == "omega" else "")
        lock.append(f'[[package]]\nname = "{name}"\nversion = "{version}"\n{deps}')
    write(root, "crates/ignored/Cargo.toml", '[package]\nname = "ignored"\nversion = "0.1.0"\n')
    write(root, "crates/ignored/src/lib.rs", "")
    if late:
        lock.append('[[package]]\nname = "example-registry"\nversion = "1.0.0"\n'
                    'source = "registry+https://github.com/rust-lang/crates.io-index"\n')
    if not business:
        write(root, "Cargo.lock", "\n".join(lock))
    params = {"require_lockfile": True}
    if variant:
        params.update(expected_version=version, expected_license=LICENSE)
    return params


def _ci(root, variant=0, *, missing_workflow=False, missing_trigger=False, invalid=False):
    name = f"build-{variant}.yaml" if variant else "ci.yml"
    actual = "verify.yml" if missing_workflow else name
    triggers = ["pull_request", "push"] if variant % 2 else ["push", "pull_request"]
    trigger_line = ("on: [push, pull_request\n" if invalid else
                    "on: push\n" if missing_trigger else
                    '"on":\n' + "".join(f"  {trigger}:\n" for trigger in triggers) if variant % 2 else
                    f"on: [{', '.join(triggers)}]\n")
    write(root, f".github/workflows/{actual}", trigger_line + """jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - run: cargo test
""")
    return {
        "required_workflows": [name],
        "required_triggers": triggers if variant < 2 else [triggers[0]],
        "rules": [{"id": "test_command", "file": f".github/workflows/{actual}", "contains": ["cargo test"]}],
    }


def build_case(parent, name):
    if name not in FIXED_CASES + NORMAL_VARIANTS:
        raise ValueError(f"Unknown case {name!r}")
    root = (parent / name).resolve()
    root.mkdir(parents=True, exist_ok=False)
    variant = int(name.rsplit("_", 1)[1]) if name in NORMAL_VARIANTS else 0
    if name.startswith("cargo_"):
        business = name == "cargo_business_failure"
        late = name == "cargo_late_deopt"
        params = _cargo(root, variant, business=business, late=late)
        case = Case(name, root, CARGO, params, "deopt_issued" if late else "fast_result", not (business or late))
    else:
        missing_workflow = name == "ci_missing_workflow"
        missing_trigger = name == "ci_missing_trigger"
        invalid = name == "ci_invalid_yaml"
        params = _ci(root, variant, missing_workflow=missing_workflow, missing_trigger=missing_trigger, invalid=invalid)
        case = Case(name, root, CI, params, "fallback_required" if invalid else "fast_result",
                    None if invalid else not (missing_workflow or missing_trigger))
    git_commit(root)
    return case


def build_fault(parent, name):
    if name not in FILE_FAULTS:
        raise ValueError(f"Unknown file fault {name!r}")
    root = (parent / name).resolve()
    root.mkdir(parents=True, exist_ok=False)
    outside = write(parent, f"{name}-outside.txt", "boundary sentinel\n")
    status = "fallback_required"
    if name == "bad_cargo_toml":
        write(root, "Cargo.toml", "[workspace\n")
        skill, params = CARGO, {}
    else:
        skill, params = CI, _ci(root)
        if name == "path_traversal":
            params["rules"] = [{"id": "escape", "file": f"../{outside.name}", "contains": ["sentinel"]}]
        elif name == "invalid_params":
            params["required_triggers"] = True
            status = "invalid_params"
        elif name == "oversize_file":
            status = "execution_error"
            with (root / ".github/workflows/ci.yml").open("ab") as stream:
                stream.write(b"#" + b"x" * (4 * 1024 * 1024))
        elif name == "symlink_escape":
            status = "execution_error"
            path = root / ".github/workflows/ci.yml"
            path.unlink()
            path.symlink_to(outside)
    git_commit(root)
    return Case(name, root, skill, params, status, None)
