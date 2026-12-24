"""Check maintained release inputs against their shipping manifests."""

import json
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class PublicGuideTests(unittest.TestCase):
    def test_toolkit_documents_manifest_settings_and_palette_commands(self):
        toolkit = ROOT / "extensions/vscode"
        manifest = json.loads((toolkit / "package.json").read_text())
        guide = (toolkit / "README.md").read_text()
        contributions = manifest["contributes"]
        settings = set(contributions["configuration"]["properties"])
        documented = set(re.findall(r"\bgrimoirecss\.[a-z.]+", guide, re.I))
        self.assertEqual(documented, settings)
        for command in contributions["commands"]:
            if command["title"].startswith("GrimoireCSS:"):
                self.assertIn(command["title"], guide)

    def test_release_body_and_changelog_match_the_candidate(self):
        toolkit = json.loads((ROOT / "extensions/vscode/package.json").read_text())
        version = re.search(r'^version = "([^"]+)"', (ROOT / "Cargo.toml").read_text(), re.M)[1]
        tag = f"v{version}"
        notes = (ROOT / f"releases/{tag}.md").read_text()
        self.assertTrue(notes.startswith(f"# {tag}\n"))
        self.assertIn(f"Toolkit {toolkit['version']}", notes)
        self.assertIn(notes, (ROOT / "RELEASES.md").read_text())
        entry = (ROOT / f"releases/changelog/{tag}.md").read_text().split("\n", 1)[1].strip()
        self.assertIn(entry, (ROOT / "CHANGELOG.md").read_text())

    def test_readme_links_resolve_outside_the_repository(self):
        guide = (ROOT / "README.md").read_text()
        for target in re.findall(r"\]\(([^)]+)\)", guide):
            if target.startswith("#"):
                continue
            self.assertTrue(target.startswith("https://"), target)
            prefix = "https://github.com/persevie/grimoire-css/"
            if target.startswith((prefix + "blob/main/", prefix + "tree/main/")):
                relative = target[len(prefix):].split("/", 2)[2].split("#")[0]
                self.assertTrue((ROOT / relative).exists(), target)
