"""Check the Toolkit release jobs offline: their place in the release and the Marketplace publication."""

from pathlib import Path
import unittest

import workflow_yaml


ROOT = Path(__file__).resolve().parents[1]
RELEASE = ROOT / ".github/workflows/build_release.yml"


class ToolkitReleaseWorkflowTests(unittest.TestCase):
    def setUp(self):
        self.text = RELEASE.read_text()
        self.jobs = workflow_yaml.load(self.text)["jobs"]
        self.steps = self.jobs["release_toolkit"]["steps"]
        self.names = [step.get("name") for step in self.steps]

    def test_the_jobs_also_run_when_the_engine_jobs_are_skipped(self):
        # Without a status function, GitHub skips a job when any job before it was skipped.
        for name in ("determine_toolkit_release", "build_toolkit", "release_toolkit"):
            self.assertIn("always() && !cancelled()", self.jobs[name]["if"])
        build = self.jobs["build_toolkit"]
        self.assertEqual(build["needs"], "determine_toolkit_release")
        self.assertIn("needs.determine_toolkit_release.result == 'success'", build["if"])
        self.assertIn("needs.determine_toolkit_release.outputs.SHOULD_RELEASE == 'true'", build["if"])
        release = self.jobs["release_toolkit"]
        self.assertEqual(release["needs"], ["determine_toolkit_release", "build_toolkit"])
        self.assertIn("needs.build_toolkit.result == 'success'", release["if"])

    def test_the_marketplace_trusts_this_workflow_without_a_token(self):
        # The Marketplace policy names build_release.yml, so the job must be in this file.
        self.assertEqual(
            self.jobs["release_toolkit"]["permissions"], {"contents": "write", "id-token": "write"}
        )
        self.assertNotIn("permissions", self.jobs["build_toolkit"])
        publish = self.steps[self.names.index("Publish to VS Code Marketplace")]
        self.assertIn("vsce publish --oidc --skip-duplicate --packagePath", publish["run"])
        self.assertNotIn("env", publish)

    def test_the_tag_follows_the_publication(self):
        # The tag ends the retries, so it must not exist before the Marketplace has the version.
        self.assertLess(
            self.names.index("Publish to VS Code Marketplace"), self.names.index("Create and push tag")
        )
        release = self.steps[self.names.index("Create GitHub Release")]
        self.assertEqual(release["with"]["make_latest"], "false")


if __name__ == "__main__":
    unittest.main()
