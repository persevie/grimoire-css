import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';
import {
  isCompatibleEngineVersion,
  lspAssetName,
  type Release,
  type ReleaseAsset,
  selectLspAsset,
  verifyDigest,
} from './release';

const BINARY = new TextEncoder().encode('language server');
const DIGEST = `sha256:${createHash('sha256').update(BINARY).digest('hex')}`;

function asset(name: string, digest: string | null = DIGEST): ReleaseAsset {
  return { name, browser_download_url: `https://example.invalid/${name}`, digest };
}

// The asset names of the engine release workflow.
const RELEASE: Release = {
  tag_name: 'v2.0.0',
  assets: [
    asset('grimoire_css-linux-x86_64'),
    asset('grimoire_css_lsp-linux-x64'),
    asset('grimoire_css_lsp-darwin-x64'),
    asset('grimoire_css_lsp-darwin-arm64'),
    asset('grimoire_css_lsp-win32-x64.exe'),
    asset('grimoire_css_mcp-win32-x64.exe'),
  ],
};

test('each released platform maps to its server asset; others have none', () => {
  assert.equal(lspAssetName('darwin', 'arm64'), 'grimoire_css_lsp-darwin-arm64');
  assert.equal(lspAssetName('darwin', 'x64'), 'grimoire_css_lsp-darwin-x64');
  assert.equal(lspAssetName('linux', 'x64'), 'grimoire_css_lsp-linux-x64');
  assert.equal(lspAssetName('win32', 'x64'), 'grimoire_css_lsp-win32-x64.exe');
  assert.equal(lspAssetName('linux', 'arm64'), undefined);
  assert.equal(lspAssetName('win32', 'arm64'), undefined);
  assert.equal(lspAssetName('freebsd', 'x64'), undefined);
});

test('only an engine 2.x release is compatible', () => {
  for (const version of ['2.0.0', 'v2.0.0', '2.4.1']) {
    assert.equal(isCompatibleEngineVersion(version), true, version);
  }
  for (const version of [undefined, '', '1.9.0', 'v3.0.0', '2.1.0-rc.1', 'vscode-v2.0.0']) {
    assert.equal(isCompatibleEngineVersion(version), false, String(version));
  }
});

test('the asset is selected by its exact name in a compatible release', () => {
  assert.equal(selectLspAsset(RELEASE, 'win32', 'x64')?.name, 'grimoire_css_lsp-win32-x64.exe');
  assert.equal(selectLspAsset(RELEASE, 'linux', 'arm64'), undefined);
  assert.equal(selectLspAsset({ ...RELEASE, tag_name: 'v1.9.0' }, 'linux', 'x64'), undefined);
  // The Toolkit release has a VSIX and no server.
  const toolkit = { tag_name: 'vscode-v2.0.0', assets: [asset('grimoirecss-vscode-2.0.0.vsix')] };
  assert.equal(selectLspAsset(toolkit, 'linux', 'x64'), undefined);
});

test('a download is used only with the digest that the release reports', () => {
  verifyDigest(asset('grimoire_css_lsp-linux-x64'), BINARY);
  const changed = new TextEncoder().encode('language serveR');
  assert.throws(
    () => verifyDigest(asset('grimoire_css_lsp-linux-x64'), changed),
    /has SHA-256 [0-9a-f]{64}, the release reports/
  );
  for (const digest of [null, '', 'sha512:abc', DIGEST.toUpperCase(), `${DIGEST}0`]) {
    assert.throws(
      () => verifyDigest(asset('grimoire_css_lsp-linux-x64', digest), BINARY),
      /reports no SHA-256 digest/,
      String(digest)
    );
  }
  const { digest: _, ...withoutDigest } = asset('grimoire_css_lsp-linux-x64');
  assert.throws(() => verifyDigest(withoutDigest, BINARY), /reports no SHA-256 digest/);
});
