// Choosing and checking the language server of an engine release. No VS Code API here, so
// `npm test` runs these functions in plain Node.
import { createHash } from 'node:crypto';
import semver from 'semver';

export type ReleaseAsset = {
  name: string;
  browser_download_url: string;
  // GitHub reports `sha256:<hex>` for each asset.
  digest?: string | null;
};

export type Release = {
  tag_name: string;
  assets: ReleaseAsset[];
};

/** Toolkit 2 works with an engine 2.x server. */
export function isCompatibleEngineVersion(version: string | undefined): boolean {
  return !!version && semver.satisfies(version, '^2.0.0');
}

/** The platforms for which the engine release builds the language server. */
const LSP_PLATFORMS = new Set(['darwin-arm64', 'darwin-x64', 'linux-x64', 'win32-x64']);

/** The name of the server asset for this platform, or undefined when the release has none. */
export function lspAssetName(platform: string, arch: string): string | undefined {
  const key = `${platform}-${arch}`;
  if (!LSP_PLATFORMS.has(key)) return undefined;
  return `grimoire_css_lsp-${key}${platform === 'win32' ? '.exe' : ''}`;
}

/** The server asset of a compatible release for this platform, or undefined. */
export function selectLspAsset(
  release: Release,
  platform: string,
  arch: string
): ReleaseAsset | undefined {
  if (!isCompatibleEngineVersion(release.tag_name)) return undefined;
  const name = lspAssetName(platform, arch);
  return name === undefined ? undefined : release.assets.find((asset) => asset.name === name);
}

/** Throws unless `bytes` have the SHA-256 digest that the release reports for the asset. */
export function verifyDigest(asset: ReleaseAsset, bytes: Uint8Array): void {
  const match = /^sha256:([0-9a-f]{64})$/.exec(asset.digest ?? '');
  if (!match) {
    throw new Error(`The release reports no SHA-256 digest for ${asset.name}; it is not used.`);
  }
  const actual = createHash('sha256').update(bytes).digest('hex');
  if (actual !== match[1]) {
    throw new Error(
      `The download of ${asset.name} has SHA-256 ${actual}, the release reports ${match[1]}; it is not used.`
    );
  }
}
