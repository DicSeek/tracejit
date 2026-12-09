import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import check_licenses


class SPDXTests(unittest.TestCase):
    def test_compatible_paths(self):
        for expression in (
            "MIT",
            "gnu-unknown OR MIT",
            "MIT OR GPL-2.0-only AND OpenSSL",
            "(MIT OR Apache-2.0) AND (Unicode-3.0 OR GPL-2.0-only)",
            "Apache-2.0 WITH LLVM-exception",
            "apache-2.0 WITH llvm-exception",
            "Apache-2.0 WITH LLVM-exception AND BSD-3-Clause",
            "GPL-2.0-only/MIT",
            "MIT / (GPL-2.0-only AND OpenSSL)",
            "DocumentRef-upstream:LicenseRef-custom OR MIT",
        ):
            with self.subTest(expression=expression):
                self.assertTrue(check_licenses.compatible_license(expression))

    def test_incompatible_paths(self):
        for expression in (
            None,
            "GPL-2.0-only",
            "MIT AND GPL-2.0-only",
            "OpenSSL",
            "Unknown-License",
            "(MIT OR GPL-2.0-only) AND OpenSSL",
            "Apache-2.0 WITH Unknown-exception",
            "MIT WITH LLVM-exception",
            "GPL-3.0+",
        ):
            with self.subTest(expression=expression):
                self.assertFalse(check_licenses.compatible_license(expression))

    def test_rejects_malformed_expressions_even_after_a_compatible_branch(self):
        for expression in (
            "",
            "MIT OR",
            "MIT OR (Apache-2.0",
            "MIT OR AND",
            "MIT OR Apache-2.0)",
            "MIT OR Apache-2.0 WITH",
            "MIT OR (Apache-2.0) WITH LLVM-exception",
            "MIT OR Apache-2.0 WITH LLVM-exception WITH LLVM-exception",
            "MIT OR Apache-2.0 AND / GPL-2.0-only",
            "MIT #",
            "MIT OR GPL-2.0+AND Apache-2.0",
            "MIT // Apache-2.0",
            "MIT +",
            "MIT Apache-2.0",
            "MIT or Apache-2.0",
        ):
            with self.subTest(expression=expression):
                self.assertFalse(check_licenses.compatible_license(expression))


class AuditTests(unittest.TestCase):
    def test_python_import_scan(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            benchmarks = root / "research" / "benchmarks"
            benchmarks.mkdir(parents=True)
            (benchmarks / "helper.py").touch()
            (benchmarks / "sample.py").write_text(
                "import json.decoder, helper\n"
                "from . import helper\n"
                "if False:\n"
                "    from third_party.submodule import value\n"
                "from . import json\n",
                encoding="utf-8",
            )
            errors = []
            files = check_licenses.check_python_imports(root, errors)
        self.assertEqual(files, ["research/benchmarks/helper.py", "research/benchmarks/sample.py"])
        self.assertEqual(len(errors), 2, errors)
        self.assertTrue(any("sample.py:4: third_party.submodule" in error for error in errors))
        self.assertTrue(any("sample.py:5: .json" in error for error in errors))

    def test_current_repository_passes(self):
        process = subprocess.run(
            [sys.executable, "research/benchmarks/check_licenses.py", "--json"],
            cwd=check_licenses.REPO_ROOT,
            capture_output=True,
            encoding="utf-8",
        )
        self.assertTrue(process.stdout, process.stderr)
        result = json.loads(process.stdout)
        self.assertEqual(process.returncode, 0, result["errors"])
        self.assertTrue(result["compatible"], result["errors"])
        self.assertTrue(result["root_license_valid"])
        self.assertGreater(result["workspace_member_count"], 0)
        self.assertGreater(result["dependency_count"], 0)
        self.assertEqual(result["dependency_count"], len(result["dependencies"]))
        self.assertEqual(result["dependency_count"], result["compatible_dependency_count"])


if __name__ == "__main__":
    unittest.main()
