'use strict';
// Writes the publishable npm packages into one directory. The source manifests are private and
// name no platform package, so npm never resolves an unpublished version during development.
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const NPM_DIR = path.resolve(__dirname, '..');
const REPO_DIR = path.resolve(NPM_DIR, '..');
const SCOPE = '@persevie/grimoire-css-';

// One entry per CLI asset of the engine's GitHub release (.github/workflows/build_release.yml).
const PLATFORMS = {
  'darwin-arm64': { os: 'darwin', cpu: 'arm64', asset: 'grimoire_css-macos-arm64' },
  'darwin-x64': { os: 'darwin', cpu: 'x64', asset: 'grimoire_css-macos-x86_64' },
  'linux-x64': { os: 'linux', cpu: 'x64', libc: 'glibc', asset: 'grimoire_css-linux-x86_64' },
  'win32-x64': { os: 'win32', cpu: 'x64', asset: 'grimoire_css-windows-x86_64.exe' },
};

// The order of publication: a package is published after the packages it names.
const PACKAGES = [...Object.keys(PLATFORMS), 'cli', 'vite-plugin-grimoire-css'];

function readJson(file) {
  return JSON.parse(fs.readFileSync(file, 'utf8'));
}

function writeJson(file, value) {
  fs.writeFileSync(file, JSON.stringify(value, null, 2) + '\n');
}

function cargoVersion() {
  const match = /^version = "([^"]+)"/m.exec(fs.readFileSync(path.join(REPO_DIR, 'Cargo.toml'), 'utf8'));
  if (!match) throw new Error('Cargo.toml has no version');
  return match[1];
}

function hostPlatform() {
  return `${process.platform}-${process.arch}`;
}

function binaryName(platform) {
  return platform.startsWith('win32-') ? 'grimoire_css.exe' : 'grimoire_css';
}

function published(manifest) {
  const result = { ...manifest };
  delete result.private;
  return result;
}

// Returns the version that a binary reports, or throws with its output.
function reportedVersion(binary) {
  const result = spawnSync(binary, ['--version'], { encoding: 'utf8', timeout: 30_000 });
  if (result.error) throw new Error(`Cannot run ${binary}: ${result.error.message}`);
  const match = /^\S+ (\S+)\n?$/.exec(result.stdout);
  if (result.status !== 0 || !match) {
    throw new Error(`${binary} --version printed ${JSON.stringify(result.stdout + result.stderr)}`);
  }
  return match[1];
}

/**
 * Checks the inputs, then writes one directory per package into `out`.
 * `binaries` maps a platform (darwin-arm64, ...) to the path of its grimoire_css binary.
 * Returns the written packages and the platforms whose binary reported the version.
 */
function assemble({ version, binaries, out, source = NPM_DIR, all = false }) {
  const cli = readJson(path.join(source, 'cli', 'package.json'));
  const plugin = readJson(path.join(source, 'vite-plugin-grimoire-css', 'package.json'));
  for (const manifest of [cli, plugin]) {
    if (manifest.version !== version) {
      throw new Error(`Version mismatch: ${manifest.name} has ${manifest.version}, the release is ${version}`);
    }
  }
  if (plugin.peerDependencies?.[cli.name] !== version) {
    throw new Error(`Version mismatch: ${plugin.name} needs ${cli.name} ${plugin.peerDependencies?.[cli.name]}`);
  }

  for (const platform of Object.keys(binaries)) {
    if (!PLATFORMS[platform]) throw new Error(`Unknown platform: ${platform}`);
  }
  const platforms = Object.keys(PLATFORMS).filter((platform) => binaries[platform] !== undefined);
  if (all) {
    const missing = Object.keys(PLATFORMS).filter((platform) => !platforms.includes(platform));
    if (missing.length) throw new Error(`Missing binary for ${missing.join(', ')}`);
  }
  if (!platforms.length) throw new Error('No binary');
  for (const platform of platforms) {
    const binary = binaries[platform];
    const stat = fs.statSync(binary, { throwIfNoEntry: false });
    if (!stat?.isFile() || stat.size === 0) throw new Error(`Missing binary for ${platform}: ${binary}`);
  }

  fs.rmSync(out, { recursive: true, force: true });
  fs.mkdirSync(out, { recursive: true });
  try {
    return write({ version, binaries, platforms, out, source, cli, plugin });
  } catch (error) {
    // A failed assembly leaves no packages to publish.
    fs.rmSync(out, { recursive: true, force: true });
    throw error;
  }
}

function write({ version, binaries, platforms, out, source, cli, plugin }) {
  const checked = [];
  const license = path.join(REPO_DIR, 'LICENSE');
  const optionalDependencies = {};
  for (const platform of platforms) {
    const { os, cpu, libc } = PLATFORMS[platform];
    const directory = path.join(out, platform);
    const binary = path.join(directory, binaryName(platform));
    fs.mkdirSync(directory);
    fs.copyFileSync(binaries[platform], binary);
    // Downloaded release assets have no executable bit.
    fs.chmodSync(binary, 0o755);
    // Only the binary of this machine can run here; the check runs the copy that is published.
    if (platform === hostPlatform()) {
      const reported = reportedVersion(binary);
      if (reported !== version) {
        throw new Error(`The binary for ${platform} reports ${reported}, the release is ${version}`);
      }
      checked.push(platform);
    }
    fs.copyFileSync(license, path.join(directory, 'LICENSE'));
    writeJson(path.join(directory, 'package.json'), {
      name: SCOPE + platform,
      version,
      description: `The grimoire_css binary for ${platform}. Install ${cli.name}: it selects this package.`,
      homepage: cli.homepage,
      repository: cli.repository,
      license: cli.license,
      author: cli.author,
      os: [os],
      cpu: [cpu],
      ...(libc ? { libc: [libc] } : {}),
      files: [binaryName(platform)],
      // Yarn Plug'n'Play must unpack an executable.
      preferUnplugged: true,
      publishConfig: { access: 'public' },
    });
  }
  // The package names every released platform, also when this run assembles fewer binaries.
  for (const platform of Object.keys(PLATFORMS)) optionalDependencies[SCOPE + platform] = version;

  for (const [name, manifest] of [
    ['cli', { ...published(cli), optionalDependencies }],
    ['vite-plugin-grimoire-css', published(plugin)],
  ]) {
    const from = path.join(source, name);
    const directory = path.join(out, name);
    fs.mkdirSync(directory);
    for (const file of [...manifest.files, 'README.md']) {
      fs.cpSync(path.join(from, file), path.join(directory, file), { recursive: true });
    }
    fs.copyFileSync(license, path.join(directory, 'LICENSE'));
    writeJson(path.join(directory, 'package.json'), manifest);
  }
  return { version, packages: PACKAGES.filter((name) => fs.existsSync(path.join(out, name))), checked };
}

function main(argv) {
  const [mode, input, out] = argv;
  const usage =
    'usage: assemble.cjs --release ASSETS OUT | --host BINARY OUT\n' +
    '  --release: a directory with the four CLI assets of the engine GitHub release\n' +
    '  --host: one binary for this machine';
  if (!input || !out || argv.length !== 3) throw new Error(usage);
  let binaries;
  if (mode === '--release') {
    binaries = Object.fromEntries(
      Object.entries(PLATFORMS).map(([platform, { asset }]) => [platform, path.resolve(input, asset)]),
    );
  } else if (mode === '--host') {
    binaries = { [hostPlatform()]: path.resolve(input) };
  } else {
    throw new Error(usage);
  }
  return assemble({ version: cargoVersion(), binaries, out: path.resolve(out), all: mode === '--release' });
}

if (require.main === module) {
  try {
    console.log(JSON.stringify(main(process.argv.slice(2))));
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}

module.exports = { assemble, cargoVersion, PACKAGES, PLATFORMS };
