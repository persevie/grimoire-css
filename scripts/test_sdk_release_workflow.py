"""Check the Node SDK jobs offline: when they run, what they build and how they publish."""

import fnmatch
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

import workflow_yaml


ROOT = Path(__file__).resolve().parents[1]
RELEASE = ROOT / ".github/workflows/build_release.yml"
QUALITY = ROOT / ".github/workflows/sdk_quality.yml"
PLATFORMS = re.findall(r"^  '([^']+)':", (ROOT / "sdk/node/scripts/platforms.cjs").read_text(), re.M)


def git(directory, *args):
    return subprocess.run(
        ["git", "-c", "user.name=test", "-c", "user.email=test@example.invalid", *args],
        cwd=directory, check=True, capture_output=True, text=True, timeout=10,
    ).stdout.strip()


def runs(condition, **jobs):
    """Evaluate a job condition for the given results of the jobs that it needs."""
    expression = condition.replace("&&", " and ").replace("||", " or ").replace("!cancelled()", "True")
    expression = expression.replace("always()", "True")

    def value(match):
        job, _, field = match[1].partition(".")
        return repr(jobs[job].get(field.removeprefix("outputs."), ""))

    return eval(re.sub(r"needs\.([\w.]+)", value, expression), {"__builtins__": {}})


class SdkReleaseWorkflowTests(unittest.TestCase):
    def setUp(self):
        self.jobs = workflow_yaml.load(RELEASE.read_text())["jobs"]
        self.quality = workflow_yaml.load(QUALITY.read_text())
        self.steps = {step["name"]: step for step in self.jobs["release_sdk"]["steps"]}
        self.names = [step["name"] for step in self.jobs["release_sdk"]["steps"]]

    def scratch(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        return Path(scratch.name)

    def run_script(self, script, cwd, **variables):
        return subprocess.run(
            ["bash", "-e", "-o", "pipefail", "-c", script],
            cwd=cwd, env={**os.environ, **variables}, capture_output=True, text=True, timeout=30,
        )

    # When the jobs run.

    def test_the_release_follows_the_engine_or_an_engine_that_is_already_released(self):
        determine = self.jobs["determine_sdk_release"]
        self.assertEqual(determine["needs"], ["determine_release", "release"])
        released = {"result": "success", "SHOULD_RELEASE": "true"}
        unchanged = {"result": "success", "SHOULD_RELEASE": "false"}
        for engine, release, expected in [
            (released, "success", True),
            (unchanged, "skipped", True),
            (released, "failure", False),
            (released, "skipped", False),
            ({"result": "failure"}, "skipped", False),
        ]:
            with self.subTest(engine=engine, release=release):
                self.assertEqual(
                    runs(determine["if"], determine_release=engine, release={"result": release}), expected
                )

    def test_a_new_version_is_verified_and_then_released(self):
        quality, release = self.jobs["sdk_quality"], self.jobs["release_sdk"]
        self.assertEqual(quality["uses"], "./.github/workflows/sdk_quality.yml")
        self.assertEqual(quality["needs"], "determine_sdk_release")
        for result, needed, expected in [
            ("success", "true", True), ("success", "false", False), ("failure", "", False),
        ]:
            self.assertEqual(
                runs(quality["if"], determine_sdk_release={"result": result, "SHOULD_RELEASE": needed}), expected
            )
        self.assertEqual(release["needs"], ["determine_sdk_release", "sdk_quality"])
        for result, expected in [("success", True), ("failure", False), ("skipped", False)]:
            self.assertEqual(runs(release["if"], sdk_quality={"result": result}), expected)

    def test_skipped_engine_jobs_do_not_skip_the_sdk_jobs(self):
        # Without a status function, GitHub skips a job when any job before it was skipped,
        # also a job of a called workflow.
        for job in (*(self.jobs[name] for name in ("determine_sdk_release", "sdk_quality", "release_sdk")),
                    self.quality["jobs"]["verify"]):
            self.assertIn("always() && !cancelled()", job["if"])

    # The check of the version and of the engine sources.

    def repository(self):
        """A clone with a released engine 7.8.9 and an SDK 3.1.0 that has no tag."""
        scratch = self.scratch()
        origin = scratch / "origin"
        for name, text in {
            "Cargo.toml": '[package]\nversion = "7.8.9"\n',
            "Cargo.lock": "lock\n",
            "build.rs": "build\n",
            "rust-toolchain.toml": "toolchain\n",
            "src/lib.rs": "lib\n",
            "sdk/node/package.json": '{"version": "3.1.0"}\n',
            "sdk/node/releases/v3.1.0.md": "# Notes\n",
        }.items():
            path = origin / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
        git(origin, "init", "--quiet", "--initial-branch=main")
        git(origin, "add", ".")
        git(origin, "commit", "--quiet", "-m", "engine")
        git(origin, "tag", "v7.8.9")
        clone = scratch / "clone"
        git(scratch, "clone", "--quiet", str(origin), str(clone))
        return clone

    def commit(self, clone, name, text="changed\n"):
        path = clone / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(path.read_text() + text if path.exists() else text)
        git(clone, "add", ".")
        git(clone, "commit", "--quiet", "-m", name)

    def determine(self, clone):
        output = clone.parent / "output"
        output.write_text("")
        (step,) = [step for step in self.jobs["determine_sdk_release"]["steps"] if "run" in step]
        result = self.run_script(step["run"], clone, GITHUB_OUTPUT=str(output))
        return result, dict(line.split("=", 1) for line in output.read_text().splitlines())

    def test_a_version_without_a_tag_is_released(self):
        clone = self.repository()
        self.commit(clone, "sdk/node/src/lib.rs")
        self.commit(clone, "README.md")
        result, outputs = self.determine(clone)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(
            outputs, {"SHOULD_RELEASE": "true", "NEW_TAG": "node-sdk-v3.1.0", "SDK_VERSION": "3.1.0"}
        )

    def test_a_tagged_version_is_not_released_again(self):
        clone = self.repository()
        # The tag is only in the origin, and the engine moves on without a new SDK.
        git(clone.parent / "origin", "tag", "node-sdk-v3.1.0")
        self.commit(clone, "src/lib.rs")
        result, outputs = self.determine(clone)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(outputs, {"SHOULD_RELEASE": "false"})

    def test_engine_sources_other_than_the_released_ones_stop_the_release(self):
        for name in ("src/new.rs", "src/lib.rs", "Cargo.toml", "Cargo.lock", "build.rs", "rust-toolchain.toml"):
            with self.subTest(name=name):
                clone = self.repository()
                self.commit(clone, name)
                result, outputs = self.determine(clone)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("The engine sources differ from v7.8.9", result.stdout)
                self.assertEqual(outputs, {})

    def test_a_missing_engine_tag_or_missing_notes_stop_the_release(self):
        clone = self.repository()
        git(clone, "tag", "--delete", "v7.8.9")
        git(clone.parent / "origin", "tag", "--delete", "v7.8.9")
        result, outputs = self.determine(clone)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("The engine tag v7.8.9 does not exist", result.stdout)
        self.assertEqual(outputs, {})
        clone = self.repository()
        (clone / "sdk/node/releases/v3.1.0.md").unlink()
        result, outputs = self.determine(clone)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Missing release notes", result.stdout)
        self.assertEqual(outputs, {})

    def test_the_sdk_of_this_checkout_has_release_notes(self):
        version = json.loads((ROOT / "sdk/node/package.json").read_text())["version"]
        self.assertTrue((ROOT / f"sdk/node/releases/v{version}.md").read_text().strip())

    # The build.

    def test_a_release_checks_all_platforms_and_a_pull_request_one_per_system(self):
        verify = self.quality["jobs"]["verify"]
        platform = verify["strategy"]["matrix"]["platform"]
        self.assertIn("github.event_name == 'pull_request' &&", platform)
        pull_request, release = (json.loads(value) for value in re.findall(r"'(\[.*?\])'", platform))
        self.assertEqual(pull_request, ["linux-x64-gnu", "darwin-arm64", "win32-x64-msvc"])
        self.assertEqual(sorted(release), sorted(PLATFORMS))
        runners = json.loads(re.search(r"'(\{.*?\})'", verify["runs-on"])[1])
        self.assertEqual(sorted(runners), sorted(PLATFORMS))

    def test_pull_requests_run_the_workflow_for_everything_that_the_sdk_contains(self):
        self.assertEqual(
            self.quality["on"]["pull_request"]["paths"],
            ["src/**", "Cargo.toml", "Cargo.lock", "build.rs", "rust-toolchain.toml", "sdk/**",
             "examples/node-sdk/**", ".github/workflows/sdk_quality.yml"],
        )
        self.assertIn("workflow_call", self.quality["on"])

    def test_the_quality_workflow_checks_both_builds_and_the_packages(self):
        steps = self.quality["jobs"]["verify"]["steps"]
        commands = "\n".join(step.get("run", "") for step in steps)
        position = -1
        for command in (
            "npm ci", "cargo fmt -- --check", "prettier.cjs --check", "npm run test:delivery", "npm run lint",
            "build-engine.cjs --check", "build-engine.cjs --controls", "npm run test:engine",
            "build-engine.cjs\nnpm test", "npm run assemble", "npm run test:package", "memory-churn.cjs",
            "npm run setup", "npm run check", "npm test",
        ):
            position = commands.find(command, position + 1)
            self.assertNotEqual(position, -1, command)
        example = [step for step in steps if step.get("working-directory") == "examples/node-sdk"]
        self.assertEqual([step["if"] for step in example], ["matrix.platform == 'linux-x64-gnu'"])
        self.assertFalse(any("continue-on-error" in step for step in steps))
        self.assertEqual(self.quality["permissions"], {"contents": "read"})

    def test_the_release_downloads_only_the_native_builds(self):
        download = self.steps["Download the native builds"]["with"]
        uploads = [step["with"] for step in self.quality["jobs"]["verify"]["steps"]
                   if step.get("uses", "").startswith("actions/upload-artifact@")]
        selected = [upload for upload in uploads if fnmatch.fnmatchcase(upload["name"], download["pattern"])]
        self.assertEqual([upload["path"] for upload in selected], ["sdk/node/artifacts/"])
        self.assertEqual((download["path"], download["merge-multiple"]), ("sdk/node/artifacts", "true"))
        for upload in uploads:
            self.assertTrue(upload["name"].startswith("sdk-"))
        # The engine release attaches every artifact of the run, so the SDK builds must come later.
        self.assertIn("release", self.jobs["determine_sdk_release"]["needs"])

    # The publication.

    def test_the_tag_and_the_github_release_follow_the_publication(self):
        self.assertEqual(self.names[-5:], [
            "Assemble all platforms and check their identity",
            "Pack the packages for the GitHub release",
            "Publish the versions that npm does not have",
            "Create and push tag",
            "Create GitHub Release",
        ])
        for step in self.steps.values():
            self.assertNotIn("if", step)
            self.assertNotIn("continue-on-error", step)
            self.assertNotIn("${{", step.get("run", ""))
        self.assertEqual(
            self.steps["Assemble all platforms and check their identity"]["run"],
            "node scripts/assemble.cjs artifacts --all",
        )
        release = self.steps["Create GitHub Release"]["with"]
        self.assertEqual(release["make_latest"], "false")
        self.assertEqual(release["files"], "./sdk-packages/*.tgz")
        self.assertEqual(
            self.jobs["release_sdk"]["permissions"], {"contents": "write", "id-token": "write"}
        )

    def test_the_native_packages_are_published_before_the_sdk_that_names_them(self):
        packages = self.jobs["release_sdk"]["env"]["SDK_PACKAGES"]
        self.assertEqual(
            packages.split(), [*(f"./sdk/node/npm/{name}" for name in PLATFORMS), "./sdk/node/dist"]
        )
        script = self.steps["Publish the versions that npm does not have"]["run"]
        scratch = self.scratch()
        fake = scratch / "node"
        fake.write_text('#!/bin/bash\nprintf "%s\\n" "$@"\n')
        fake.chmod(0o755)
        result = self.run_script(
            script, scratch, SDK_PACKAGES=packages,
            PATH=f"{scratch}{os.pathsep}{os.environ['PATH']}",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.split(), ["npm/scripts/publish.cjs", *packages.split()])

    def test_a_rerun_after_a_failed_github_release_keeps_the_tag(self):
        clone = self.repository()
        script = self.steps["Create and push tag"]["run"]
        for expected in ("", "already exists"):
            result = self.run_script(script, clone, SDK_TAG="node-sdk-v3.1.0", GITHUB_ACTOR="test")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn(expected, result.stdout)
        self.assertEqual(
            git(clone.parent / "origin", "rev-parse", "node-sdk-v3.1.0^{commit}"), git(clone, "rev-parse", "HEAD")
        )


if __name__ == "__main__":
    unittest.main()
