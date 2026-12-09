"""Audit the workspace's GPL-3.0-only dependency policy."""

import argparse
import ast
from collections import Counter
from datetime import date
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys


REPO_ROOT = Path(__file__).resolve().parents[2]
WORKSPACE_LICENSE = "GPL-3.0-only"
CARGO_COMMAND = ("cargo", "metadata", "--format-version", "1", "--all-features", "--locked")
# SHA-256 of https://www.gnu.org/licenses/gpl-3.0.txt after collapsing whitespace.
GPL_V3_DIGEST = "972a178adadacfbdddec346b16d45fd4ed9937ec5e4a5bb46d8685ba4e73a0b1"
ALLOWLIST = {
    license.lower()
    for license in (
        "MIT",
        "Apache-2.0",
        "Apache-2.0 WITH LLVM-exception",
        "BSD-2-Clause",
        "BSD-3-Clause",
        "ISC",
        "Zlib",
        "Unlicense",
        "CC0-1.0",
        "0BSD",
        "MIT-0",
        "Unicode-3.0",
        "BSL-1.0",
        "LGPL-2.1-or-later",
        "LGPL-3.0-or-later",
        "GPL-3.0-only",
        "GPL-3.0-or-later",
    )
}

_SPDX_ID = r"[A-Za-z0-9.-]+"
_SIMPLE_EXPRESSION = (
    rf"DocumentRef-{_SPDX_ID}:LicenseRef-{_SPDX_ID}"
    rf"|{_SPDX_ID}(?:\+(?![A-Za-z0-9.-]))?"
)
# Keep unexpected punctuation as tokens so the parser cannot silently skip it.
_TOKEN = re.compile(rf"{_SIMPLE_EXPRESSION}|\S")


class _SPDXParser:
    def __init__(self, expression):
        self.tokens = iter(_TOKEN.findall(expression))
        self.token = next(self.tokens, "")

    def _accept(self, *tokens):
        if self.token not in tokens:
            return False
        self.token = next(self.tokens, "")
        return True

    def _identifier(self, pattern):
        token = self.token
        if token in {"AND", "OR", "WITH"} or not re.fullmatch(pattern, token):
            raise ValueError(f"expected an identifier, got {token!r}")
        self._accept(token)
        return token

    def parse(self):
        result = self._or()
        if self.token:
            raise ValueError(f"unexpected token {self.token!r}")
        return result

    def _or(self):
        result = self._and()
        while self._accept("OR", "/"):
            right = self._and()
            result = result or right
        return result

    def _and(self):
        result = self._atom()
        while self._accept("AND"):
            right = self._atom()
            result = result and right
        return result

    def _atom(self):
        if self._accept("("):
            result = self._or()
            if not self._accept(")"):
                raise ValueError("expected a closing parenthesis")
            return result
        license = self._identifier(_SIMPLE_EXPRESSION)
        if self._accept("WITH"):
            license += " WITH " + self._identifier(_SPDX_ID)
        return license.lower() in ALLOWLIST


def compatible_license(expression: str | None) -> bool:
    """Return whether a complete SPDX expression has an allowlisted path."""
    if expression is None:
        return False
    try:
        return _SPDXParser(expression).parse()
    except (ValueError, RecursionError):
        return False


def check_python_imports(root: Path, errors: list[str]) -> list[str]:
    paths = sorted(path for path in (root / "research" / "benchmarks").glob("*.py") if path.is_file())
    local = {path.stem for path in paths}
    allowed_absolute = sys.stdlib_module_names | local
    files = []
    for path in paths:
        relative = path.relative_to(root).as_posix()
        files.append(relative)
        try:
            tree = ast.parse(path.read_bytes(), filename=relative)
        except (OSError, SyntaxError) as error:
            errors.append(f"{relative}: {error}")
            continue

        for node in ast.walk(tree):
            if isinstance(node, ast.Import):
                modules = [alias.name for alias in node.names]
                allowed = allowed_absolute
                prefix = ""
            elif isinstance(node, ast.ImportFrom):
                modules = [node.module] if node.module else [alias.name for alias in node.names]
                allowed = {0: allowed_absolute, 1: local}.get(node.level, set())
                prefix = "." * node.level
            else:
                continue
            for module in modules:
                if module.split(".", 1)[0] not in allowed:
                    errors.append(
                        f"{relative}:{node.lineno}: {prefix}{module} is outside the "
                        "standard library and local modules"
                    )
    return files


def audit(root: Path) -> dict:
    errors = []
    root_license_valid = False
    try:
        license_text = (root / "LICENSE").read_text(encoding="utf-8")
        normalized = " ".join(license_text.split()).encode("utf-8")
        root_license_valid = hashlib.sha256(normalized).hexdigest() == GPL_V3_DIGEST
        if not root_license_valid:
            errors.append("LICENSE: text differs from the GNU GPL version 3")
    except (OSError, UnicodeError) as error:
        errors.append(f"LICENSE: {error}")

    metadata = {}
    try:
        process = subprocess.run(
            CARGO_COMMAND, cwd=root, capture_output=True, check=True, encoding="utf-8"
        )
        metadata = json.loads(process.stdout)
    except subprocess.CalledProcessError as error:
        errors.append(f"cargo metadata exited with {error.returncode}: {error.stderr.strip()}")
    except (OSError, ValueError) as error:
        errors.append(f"cargo metadata: {error}")

    member_ids = set(metadata.get("workspace_members", []))
    bundled_ids = {
        node["id"]
        for node in (metadata.get("resolve") or {}).get("nodes", [])
        if "bundled" in node["features"]
    }
    members, dependencies, bundled_sqlite = [], [], []
    distribution = Counter()
    for package in sorted(
        metadata.get("packages", []), key=lambda item: (item["name"], item["version"], item["id"])
    ):
        license = package["license"]
        is_member = package["id"] in member_ids
        compatible = license == WORKSPACE_LICENSE if is_member else compatible_license(license)
        entry = {
            "name": package["name"],
            "version": package["version"],
            "source": package["source"],
            "license": license,
            "license_file": package["license_file"],
            "compatible": compatible,
        }
        if is_member:
            members.append(entry)
        else:
            dependencies.append(entry)
            distribution[license or "(missing)"] += 1
        if package["name"] == "libsqlite3-sys" and package["id"] in bundled_ids:
            bundled_sqlite.append(entry)
        if not compatible:
            requirement = f"expected {WORKSPACE_LICENSE}" if is_member else "no accepted SPDX license path"
            errors.append(f"{package['name']} {package['version']}: {license!r} ({requirement})")

    python_files = check_python_imports(root, errors)
    return {
        "checked_on": date.today().isoformat(),
        "workspace_license": WORKSPACE_LICENSE,
        "root_license_valid": root_license_valid,
        "workspace_member_count": len(members),
        "workspace_members": members,
        "dependency_count": len(dependencies),
        "compatible_dependency_count": sum(entry["compatible"] for entry in dependencies),
        "license_distribution": dict(sorted(distribution.items(), key=lambda item: (-item[1], item[0]))),
        "dependencies": dependencies,
        "bundled_sqlite": bundled_sqlite,
        "python_files": python_files,
        "errors": errors,
        "compatible": not errors,
    }


def markdown_report(result: dict) -> str:
    dependencies = result["dependencies"]
    lines = [
        "# Third-party license audit",
        "",
        f"Checked on {result['checked_on']}. All {result['workspace_member_count']} workspace "
        f"crates declare `{result['workspace_license']}`.",
        "The root `LICENSE` matches the official GPL v3 text after whitespace normalization.",
        "[GNU GPL v3 text](https://www.gnu.org/licenses/gpl-3.0.txt).",
        "",
        f"All {result['dependency_count']} third-party Rust crate versions have an accepted",
        "license path. The inventory includes transitive and target-specific dependencies",
        "from locked Cargo metadata. The benchmark scripts use Python 3.11+ and have",
        "zero third-party imports in the static AST scan.",
        "",
        "The check evaluates Cargo license declarations against the workspace allowlist.",
        "Each `AND` clause on a passing path must qualify. `OR` and the legacy `/`",
        "operator allow a choice. A license with a `WITH` exception is evaluated as",
        "a pair. Bundled source requires its own license review, as recorded below for",
        "SQLite. Applicable notices and redistribution terms still apply.",
        "",
        "The compatibility reference is the [FSF license list](https://www.gnu.org/licenses/license-list.html).",
        "",
        "## Declared license distribution",
        "",
        "Counts are grouped by Cargo's declared expressions. The table normalizes whitespace.",
        "",
        "| Declared license expression | Crate versions |",
        "| --- | ---: |",
    ]
    lines.extend(
        f"| `{' '.join(license.split())}` | {count} |"
        for license, count in result["license_distribution"].items()
    )
    lines.extend(["", "## Special license cases", ""])
    special_cases = (
        (
            "Apache-2.0 WITH LLVM-exception",
            "The allowlist includes `Apache-2.0 WITH LLVM-exception` as a complete pair. "
            "[LLVM licensing policy](https://llvm.org/docs/DeveloperPolicy.html#new-llvm-project-license).",
        ),
        (
            "(MIT OR Apache-2.0) AND Unicode-3.0",
            "The `Unicode-3.0` terms apply alongside the chosen `MIT` or `Apache-2.0` terms.",
        ),
        (
            "(Apache-2.0 OR MIT) AND BSD-3-Clause",
            "The `BSD-3-Clause` terms apply alongside the chosen `Apache-2.0` or `MIT` terms.",
        ),
        (
            "LGPL-2.1-or-later",
            "`LGPL-2.1-or-later` is one offered option. These crates also offer `MIT` or `Apache-2.0`.",
        ),
        (
            "CC0-1.0",
            "`CC0-1.0` appears as an alternative in these declarations.",
        ),
        (
            "MIT-0",
            "`MIT-0` appears both as a standalone declaration and as an alternative.",
        ),
    )
    for term, explanation in special_cases:
        crates = [
            f"`{entry['name']} {entry['version']}`"
            for entry in dependencies
            if term in " ".join(entry["license"].split())
        ]
        if crates:
            lines.append(f"- {', '.join(crates)}. {explanation}")
    for entry in result["bundled_sqlite"]:
        lines.append(
            f"- `libsqlite3-sys {entry['version']}` declares `{entry['license']}`. "
            "Its active `bundled` feature compiles the SQLite C amalgamation shipped "
            "with the crate. SQLite's upstream source is dedicated to the public domain. "
            "[SQLite copyright](https://sqlite.org/copyright.html)."
        )
    lines.extend([
        "",
        "## Complete third-party Rust inventory",
        "",
        "| Crate | Version | Declared license expression |",
        "| --- | --- | --- |",
    ])
    lines.extend(
        f"| `{entry['name']}` | `{entry['version']}` | `{' '.join(entry['license'].split())}` |"
        for entry in dependencies
    )
    lines.extend([
        "",
        "## Reproduce",
        "",
        "Run from the repository root with Python 3.11+ and Cargo.",
        "",
        "```sh",
        " ".join(CARGO_COMMAND),
        "python research/benchmarks/check_licenses.py --json",
        "python research/benchmarks/check_licenses.py --write-report docs/THIRD_PARTY_LICENSES.md",
        'python -m unittest discover -s research/benchmarks -p "test_*.py" -v',
        "```",
        "",
    ])
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--json", action="store_true", help="print the complete audit as JSON")
    parser.add_argument("--write-report", type=Path, help="write the Markdown report on a successful audit")
    args = parser.parse_args()

    result = audit(REPO_ROOT)
    if args.write_report and result["compatible"]:
        try:
            args.write_report.write_text(markdown_report(result), encoding="utf-8", newline="\n")
        except OSError as error:
            result["errors"].append(f"report: {error}")
            result["compatible"] = False

    if args.json:
        print(json.dumps(result, indent=2))
    elif result["errors"]:
        for error in result["errors"]:
            print(error, file=sys.stderr)
    else:
        print(
            f"License audit passed for {result['workspace_member_count']} workspace crates, "
            f"{result['dependency_count']} third-party crates and {len(result['python_files'])} Python files."
        )
        if args.write_report:
            print(f"Wrote {args.write_report}")
    return int(bool(result["errors"]))


if __name__ == "__main__":
    sys.exit(main())
