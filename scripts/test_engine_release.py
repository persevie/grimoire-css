import copy
import importlib.util
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location(
    "check_engine_release", Path(__file__).with_name("check_engine_release.py")
)
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)


class EngineReleaseTests(unittest.TestCase):
    def setUp(self):
        self.release = {
            "tagName": "v2.0.0",
            "isDraft": False,
            "isPrerelease": False,
            "assets": [{"name": name} for name in sorted(checker.LSP_ASSETS)],
        }

    def test_stable_release_with_all_platform_lsp_assets(self):
        checker.validate_release(self.release, "2.0.0")

    def test_another_engine_version_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "tag"):
            checker.validate_release(self.release, "2.0.1")

    def test_draft_and_prerelease_are_rejected(self):
        for flag in ["isDraft", "isPrerelease"]:
            release = copy.deepcopy(self.release)
            release[flag] = True
            with self.subTest(flag=flag), self.assertRaisesRegex(ValueError, "published stable"):
                checker.validate_release(release, "2.0.0")

    def test_vsix_only_latest_release_cannot_satisfy_engine(self):
        self.release["assets"] = [{"name": "grimoirecss-vscode-2.0.0.vsix"}]
        with self.assertRaisesRegex(ValueError, "missing LSP"):
            checker.validate_release(self.release, "2.0.0")

    def test_each_missing_platform_is_rejected(self):
        for name in checker.LSP_ASSETS:
            release = copy.deepcopy(self.release)
            release["assets"] = [asset for asset in release["assets"] if asset["name"] != name]
            with self.subTest(asset=name), self.assertRaisesRegex(ValueError, name):
                checker.validate_release(release, "2.0.0")


if __name__ == "__main__":
    unittest.main()
