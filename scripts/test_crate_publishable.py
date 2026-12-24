"""Run the crates.io check offline with fake git, curl and cargo commands."""

import os
from pathlib import Path
import subprocess
import tempfile
import unittest

import workflow_yaml


ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts/check_crate_publishable.sh"
QUALITY = ROOT / ".github/workflows/quality.yml"
RELEASE = ROOT / ".github/workflows/build_release.yml"


class CratePublishableTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        (self.root / "Cargo.toml").write_text('version = "2.0.0"\n')
        (self.root / "bin").mkdir()

    def command(self, name, body):
        path = self.root / "bin" / name
        path.write_text("#!/bin/bash\n" + body)
        path.chmod(0o755)

    def check(self, tag=False, index='{"vers":"1.9.0"}', curl_exit=0, cargo_exit=0, size=10):
        self.command("git", f"exit {0 if tag else 1}\n")
        self.command("curl", f"echo '{index}'\nexit {curl_exit}\n")
        self.command(
            "cargo",
            'echo "$@" >> cargo-args\n'
            f"[ {cargo_exit} -eq 0 ] || exit {cargo_exit}\n"
            '[ "$1" = package ] || exit 0\n'
            "mkdir -p target/package\n"
            f"head -c {size} /dev/zero > target/package/grimoire_css-2.0.0.crate\n",
        )
        env = {**os.environ, "PATH": f"{self.root / 'bin'}{os.pathsep}{os.environ['PATH']}"}
        env.pop("CARGO_TARGET_DIR", None)
        return subprocess.run(
            ["bash", str(SCRIPT)], cwd=self.root, env=env, capture_output=True, text=True, timeout=10
        )

    def test_new_version_passes_without_an_upload(self):
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.root / "cargo-args").read_text(),
                         "publish --dry-run --locked\npackage --locked --no-verify\n")

    def test_released_version_has_nothing_to_publish(self):
        result = self.check(tag=True, index='{"vers":"2.0.0"}')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse((self.root / "cargo-args").exists())

    def test_published_version_without_a_tag_fails(self):
        result = self.check(index='{"vers":"2.0.0"}')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("already has version 2.0.0", result.stderr)

    def test_similar_version_does_not_match(self):
        self.assertEqual(self.check(index='{"vers":"2.0.0-rc.1"}').returncode, 0)

    def test_unavailable_index_fails(self):
        self.assertNotEqual(self.check(curl_exit=22).returncode, 0)

    def test_rejected_package_fails(self):
        self.assertNotEqual(self.check(cargo_exit=101).returncode, 0)

    def test_oversized_package_fails(self):
        result = self.check(size=10 * 1024 * 1024 + 1)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("accepts at most", result.stderr)

    def test_pull_request_and_release_require_the_check(self):
        quality = workflow_yaml.load(QUALITY.read_text())["jobs"]
        self.assertIn(
            "./scripts/check_crate_publishable.sh",
            [step.get("run") for step in quality["crate_publishable"]["steps"]],
        )
        result = quality["quality_result"]
        self.assertIn("crate_publishable", result["needs"])
        self.assertIn(
            'test "$PUBLISHABLE_RESULT" = success || exit 1',
            "".join(step.get("run", "") for step in result["steps"]),
        )
        publish = workflow_yaml.load(RELEASE.read_text())["jobs"]["publish"]
        self.assertEqual(publish["needs"], ["determine_release", "build", "quality", "test_coverage"])

if __name__ == "__main__":
    unittest.main()
