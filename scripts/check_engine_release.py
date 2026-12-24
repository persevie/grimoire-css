#!/usr/bin/env python3
"""Require the stable engine's LSP assets before releasing Toolkit."""
import json
import sys

LSP_ASSETS = {
    "grimoire_css_lsp-linux-x64",
    "grimoire_css_lsp-darwin-x64",
    "grimoire_css_lsp-darwin-arm64",
    "grimoire_css_lsp-win32-x64.exe",
}


def validate_release(release, version):
    if release.get("tagName") != "v" + version:
        raise ValueError("Engine release tag does not match Cargo version")
    if release.get("isDraft") is not False or release.get("isPrerelease") is not False:
        raise ValueError("Toolkit requires a published stable engine release")
    assets = {asset["name"] for asset in release.get("assets", [])}
    missing = LSP_ASSETS - assets
    if missing:
        raise ValueError("Engine release is missing LSP assets: " + ", ".join(sorted(missing)))


def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: check_engine_release.py ENGINE_VERSION < release.json")
    try:
        validate_release(json.load(sys.stdin), sys.argv[1])
    except (ValueError, KeyError, TypeError) as error:
        raise SystemExit(str(error)) from error
    print("Stable engine v" + sys.argv[1] + " and all LSP assets are available")


if __name__ == "__main__":
    main()
