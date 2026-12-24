"""Check the npm release job offline: its place in the release and its authentication."""

import fnmatch
import json
from pathlib import Path
import re
import unittest

import workflow_yaml


ROOT = Path(__file__).resolve().parents[1]
RELEASE = ROOT / ".github/workflows/build_release.yml"
QUALITY = ROOT / ".github/workflows/quality.yml"


def steps_run(job):
    return "".join(step.get("run", "") for step in job["steps"])


def steps_by_name(job):
    return {step["name"]: step for step in job["steps"] if "name" in step}


class NpmReleaseWorkflowTests(unittest.TestCase):
    def setUp(self):
        self.jobs = workflow_yaml.load(RELEASE.read_text())["jobs"]
        self.job = self.jobs["release_npm"]
        self.steps = steps_by_name(self.job)

    def test_runs_after_every_successful_engine_release_beside_toolkit(self):
        toolkit = self.jobs["determine_toolkit_release"]
        self.assertEqual(self.job["needs"], ["determine_release", "release"])
        # Also without a new engine release, so a later push retries a failed publication.
        self.assertEqual(self.job["if"], toolkit["if"])
        self.assertIn("needs.determine_release.outputs.SHOULD_RELEASE == 'false'", self.job["if"])
        self.assertIn("needs.release.result == 'success'", self.job["if"])
        self.assertEqual(toolkit["needs"], ["determine_release", "release"])

    def test_assembles_the_release_assets_then_publishes_with_provenance_rights(self):
        self.assertEqual(self.job["permissions"], {"contents": "read", "id-token": "write"})
        names = [step.get("name") for step in self.job["steps"]]
        download = self.steps["Download the CLI binaries of the GitHub release"]
        self.assertEqual(download["env"], {"GH_TOKEN": "${{ github.token }}"})
        self.assertIn(
            "gh release download \"v$VERSION\" --repo \"$GITHUB_REPOSITORY\" "
            "--pattern 'grimoire_css-*' --dir release-assets",
            download["run"],
        )
        assemble = self.steps["Assemble and check the packages"]
        self.assertEqual(assemble["run"], "node npm/scripts/assemble.cjs --release release-assets npm-packages")
        publish = "Publish the versions that npm does not have"
        self.assertIn("node npm/scripts/publish.cjs", self.steps[publish]["run"])
        self.assertLess(names.index(download["name"]), names.index(assemble["name"]))
        self.assertLess(names.index(assemble["name"]), names.index(publish))
        self.assertFalse(any("download-artifact" in step.get("uses", "") for step in self.job["steps"]))
        for step in self.job["steps"]:
            self.assertNotIn("${{", step.get("run", ""))

    def test_the_release_pattern_selects_exactly_the_cli_assets(self):
        assets = set()
        for platform in self.jobs["build"]["strategy"]["matrix"]["include"]:
            assets |= {platform["artifact_name"], platform["lsp_asset_name"], platform["mcp_asset_name"]}
        selected = {name for name in assets if fnmatch.fnmatchcase(name, "grimoire_css-*")}
        cli = {platform["artifact_name"] for platform in self.jobs["build"]["strategy"]["matrix"]["include"]}
        self.assertEqual(selected, cli)
        assemble = (ROOT / "npm/scripts/assemble.cjs").read_text()
        for name in cli:
            self.assertIn(f"asset: '{name}'", assemble)

    def test_npm_jobs_publish_only_with_the_oidc_token(self):
        for name in ("release_npm", "release_sdk"):
            with self.subTest(job=name):
                job = self.jobs[name]
                self.assertEqual(job["permissions"]["id-token"], "write")
                # npm prefers a stored token, also an empty one from the npmrc of setup-node.
                text = json.dumps(job)
                for source in ("NODE_AUTH_TOKEN", "_authToken", "registry-url"):
                    self.assertNotIn(source, text)
                secrets = set(re.findall(r"secrets\.(\w+)", text))
                self.assertLessEqual(secrets, {"GITHUB_TOKEN"})

    def test_pull_requests_require_the_npm_tests(self):
        quality = workflow_yaml.load(QUALITY.read_text())["jobs"]
        result = quality["quality_result"]
        self.assertIn("npm_packages", result["needs"])
        self.assertIn('test "$NPM_RESULT" = success || exit 1', steps_run(result))
        self.assertEqual(
            quality["npm_packages"]["strategy"]["matrix"]["os"],
            ["ubuntu-latest", "macos-latest", "windows-latest"],
        )
        versions = [step["with"]["node-version"] for step in quality["npm_packages"]["steps"]
                    if step.get("uses", "").startswith("actions/setup-node@")]
        self.assertEqual(versions, ["20.19", "24"])

if __name__ == "__main__":
    unittest.main()
