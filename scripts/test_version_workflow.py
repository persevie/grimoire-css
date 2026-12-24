"""Execute the version workflow's shell blocks offline; never dispatch Actions."""

import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

import workflow_yaml


WORKFLOW = Path(__file__).resolve().parents[1] / ".github/workflows/version_check.yml"


def blocks(source):
    """The run script of each step, by step name."""
    return {
        step["name"]: step["run"]
        for job in workflow_yaml.load(source)["jobs"].values()
        for step in job["steps"]
        if "run" in step
    }


class VersionWorkflowTests(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory()
        self.addCleanup(self.scratch.cleanup)
        self.root = Path(self.scratch.name)
        self.source = WORKFLOW.read_text()
        self.scripts = blocks(self.source)
        self.output = self.root / "github output"
        (self.root / "Cargo.toml").write_text('version = "2.0.0"\n')

    def run_step(self, name, **variables):
        return subprocess.run(
            ["bash", "-e", "-o", "pipefail", "-c", self.scripts[name]],
            cwd=self.root,
            env={**os.environ, "GITHUB_OUTPUT": str(self.output), **variables},
            capture_output=True,
            text=True,
            timeout=10,
        )

    def test_environment_wiring_and_no_expression_in_shell(self):
        self.assertEqual(self.source.count("BRANCH_NAME: ${{ github.head_ref }}"), 2)
        self.assertIn("EXPECTED_VERSION: ${{ steps.expected_version.outputs.version }}", self.source)
        for script in self.scripts.values():
            self.assertNotIn("${{", script)

    def test_rc_version_and_matching_package(self):
        result = self.run_step("Determine Expected Version", BRANCH_NAME="rc/2.0.0")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.output.read_text(), "version=2.0.0\n")
        result = self.run_step("Check Version Consistency", EXPECTED_VERSION="2.0.0")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_mismatch_fails(self):
        result = self.run_step("Check Version Consistency", EXPECTED_VERSION="2.0.1")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Version mismatch", result.stdout)

    def test_regular_branch_skips(self):
        result = self.run_step("Determine Expected Version", BRANCH_NAME="codex/example")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(self.output.exists())

    def test_hotfix_increments_patch_without_network(self):
        git = self.root / "git"
        git.write_text('#!/bin/bash\ncase "$1" in\nfetch) exit 0;;\nrev-list) echo abc;;\ndescribe) echo v2.0.4;;\n*) exit 1;;\nesac\n')
        git.chmod(0o755)
        result = self.run_step("Determine Expected Version", BRANCH_NAME="hotfix/repair",
                               PATH=str(self.root) + os.pathsep + os.environ["PATH"])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.output.read_text(), "version=2.0.5\n")

    def test_shell_metacharacters_remain_literal_across_steps(self):
        branch = "rc/$(touch${IFS}branch-marker)"
        result = self.run_step("Extract Branch Name", BRANCH_NAME=branch)
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.run_step("Determine Expected Version", BRANCH_NAME=branch)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.output.read_text(), "version=$(touch${IFS}branch-marker)\n")
        result = self.run_step("Check Version Consistency", EXPECTED_VERSION=branch[3:])
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / "branch-marker").exists())

    def test_negative_control_detects_original_interpolation(self):
        # Harmless local reproduction of the previous template-in-shell boundary.
        script = 'BRANCH_NAME="${{ github.head_ref }}"'
        rendered = re.sub(r"\$\{\{ github.head_ref \}\}",
                          "rc/$(touch${IFS}branch-marker)", script)
        subprocess.run(["bash", "-e", "-c", rendered], cwd=self.root, check=True, timeout=10)
        self.assertTrue((self.root / "branch-marker").exists())


if __name__ == "__main__":
    unittest.main()
