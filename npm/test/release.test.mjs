// The assembly and publication scripts of the release job.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { test } from 'node:test';
import { ENGINE, NPM_DIR, VERSION, run, tempDir } from './helpers.mjs';

const require = createRequire(import.meta.url);
const { assemble, PACKAGES, PLATFORMS } = require('../scripts/assemble.cjs');
const { publishAll } = require('../scripts/publish.cjs');
const HOST = `${process.platform}-${process.arch}`;

// The release assets: the real binary for this machine, stand-ins for the others.
function assets(skip = []) {
  const directory = tempDir('gcss-assets-');
  for (const [platform, { asset }] of Object.entries(PLATFORMS)) {
    if (skip.includes(platform)) continue;
    const file = path.join(directory, asset);
    if (platform === HOST) fs.copyFileSync(ENGINE, file);
    else fs.writeFileSync(file, `binary for ${platform}\n`);
  }
  return directory;
}

function binaries(directory) {
  return Object.fromEntries(
    Object.entries(PLATFORMS).map(([platform, { asset }]) => [platform, path.join(directory, asset)]),
  );
}

test('the release assets assemble six packages and the binary of this machine is checked', () => {
  const out = path.join(tempDir('gcss-out-'), 'packages');
  const result = run(process.execPath, [path.join(NPM_DIR, 'scripts', 'assemble.cjs'), '--release', assets(), out]);
  assert.equal(result.status, 0, result.stderr);
  const summary = JSON.parse(result.stdout);
  assert.deepEqual(summary, { version: VERSION, packages: PACKAGES, checked: [HOST] });
  for (const platform of Object.keys(PLATFORMS)) {
    const manifest = JSON.parse(fs.readFileSync(path.join(out, platform, 'package.json'), 'utf8'));
    assert.equal(manifest.version, VERSION);
    assert.ok(fs.statSync(path.join(out, platform, manifest.files[0])).size > 0);
  }
  assert.deepEqual(
    JSON.parse(fs.readFileSync(path.join(out, 'linux-x64', 'package.json'), 'utf8')).libc,
    ['glibc'],
  );
});

test('a downloaded host binary without the executable bit is checked and published executable', {
  skip: process.platform === 'win32' && 'Windows has no executable bit',
}, () => {
  const directory = assets();
  const host = binaries(directory)[HOST];
  fs.chmodSync(host, 0o644);
  const out = path.join(tempDir('gcss-out-'), 'packages');
  const result = assemble({ version: VERSION, binaries: binaries(directory), out, all: true });
  assert.deepEqual(result.checked, [HOST]);
  assert.equal(fs.statSync(path.join(out, HOST, 'grimoire_css')).mode & 0o777, 0o755);
});

test('a missing or empty binary stops the assembly before it writes', () => {
  const out = path.join(tempDir('gcss-out-'), 'packages');
  const missing = assets(['win32-x64']);
  assert.throws(
    () => assemble({ version: VERSION, binaries: binaries(missing), out, all: true }),
    /Missing binary for win32-x64/,
  );
  const empty = assets();
  fs.writeFileSync(binaries(empty)['darwin-x64'], '');
  assert.throws(
    () => assemble({ version: VERSION, binaries: binaries(empty), out, all: true }),
    /Missing binary for darwin-x64/,
  );
  assert.ok(!fs.existsSync(out));
});

test('a binary or a manifest with another version stops the assembly', () => {
  const source = tempDir('gcss-source-');
  fs.cpSync(NPM_DIR, source, { recursive: true, filter: (file) => !file.includes('node_modules') });
  const other = '9.9.9';
  for (const name of ['cli', 'vite-plugin-grimoire-css']) {
    const file = path.join(source, name, 'package.json');
    const manifest = JSON.parse(fs.readFileSync(file, 'utf8'));
    manifest.version = other;
    if (manifest.peerDependencies) manifest.peerDependencies['@persevie/grimoire-css'] = other;
    fs.writeFileSync(file, JSON.stringify(manifest));
  }
  const out = path.join(tempDir('gcss-out-'), 'packages');
  // The manifests say 9.9.9; the engine binary of this checkout reports another version.
  assert.throws(
    () => assemble({ version: other, binaries: { [HOST]: ENGINE }, out, source }),
    new RegExp(`The binary for ${HOST} reports ${VERSION.replaceAll('.', '\\.')}, the release is 9\\.9\\.9`),
  );
  assert.ok(!fs.existsSync(out));
  assert.throws(
    () => assemble({ version: VERSION, binaries: { [HOST]: ENGINE }, out, source }),
    /Version mismatch: @persevie\/grimoire-css has 9\.9\.9/,
  );
  // The plugin must name the same @persevie/grimoire-css version.
  const plugin = path.join(source, 'vite-plugin-grimoire-css', 'package.json');
  const manifest = JSON.parse(fs.readFileSync(plugin, 'utf8'));
  manifest.peerDependencies['@persevie/grimoire-css'] = '9.9.8';
  fs.writeFileSync(plugin, JSON.stringify(manifest));
  assert.throws(
    () => assemble({ version: other, binaries: { [HOST]: ENGINE }, out, source }),
    /needs @persevie\/grimoire-css 9\.9\.8/,
  );
});

// A registry that has `existing`; it records each call.
function fakeNpm(existing, failures = {}) {
  const calls = [];
  const npm = (args) => {
    calls.push(args.join(' '));
    if (args[0] === 'view') {
      const [name, version] = args[1].split(/@(?=[^@]+$)/);
      if (failures.view === name) return { status: 1, stdout: '', stderr: 'npm error code ETIMEDOUT' };
      if (existing[name] === undefined) return { status: 1, stdout: '', stderr: 'npm error code E404' };
      const has = existing[name].includes(version);
      return { status: 0, stdout: has ? JSON.stringify(version) : '', stderr: '' };
    }
    const name = JSON.parse(fs.readFileSync(path.join(args[1], 'package.json'), 'utf8')).name;
    if (failures.publish === name) return { status: 1, stdout: '', stderr: 'npm error code E403' };
    return { status: 0, stdout: '', stderr: '' };
  };
  return { npm, calls };
}

// The assembled package directories and their npm names in the order of publication.
function assembled() {
  const out = path.join(tempDir('gcss-out-'), 'packages');
  assemble({ version: VERSION, binaries: binaries(assets()), out, all: true });
  const directories = PACKAGES.map((name) => path.join(out, name));
  const names = directories.map((directory) => JSON.parse(fs.readFileSync(path.join(directory, 'package.json'), 'utf8')).name);
  return { directories, names };
}

test('publication goes platform packages, @persevie/grimoire-css, plugin; it skips versions that npm has', () => {
  const { directories, names } = assembled();
  assert.deepEqual(names, [
    '@persevie/grimoire-css-darwin-arm64',
    '@persevie/grimoire-css-darwin-x64',
    '@persevie/grimoire-css-linux-x64',
    '@persevie/grimoire-css-win32-x64',
    '@persevie/grimoire-css',
    '@persevie/vite-plugin-grimoire-css',
  ]);
  const { npm, calls } = fakeNpm({
    // A rerun: npm has the first two platform packages of this version, and older versions of others.
    [names[0]]: [VERSION],
    [names[1]]: [VERSION],
    [names[4]]: ['1.0.0'],
  });
  const result = publishAll(directories, npm, () => {});
  assert.deepEqual(result.skipped, [names[0], names[1]]);
  assert.deepEqual(result.published, names.slice(2));
  const published = calls.filter((call) => call.startsWith('publish'));
  assert.deepEqual(
    published,
    directories.slice(2).map((directory) => `publish ${directory} --access public --provenance`),
  );
});

test('a failed registry query or publication stops the job', () => {
  const { directories, names } = assembled();
  const query = fakeNpm({}, { view: names[2] });
  assert.throws(() => publishAll(directories, query.npm, () => {}), /npm view @persevie\/grimoire-css-linux-x64@.* failed/);
  assert.equal(query.calls.filter((call) => call.startsWith('publish')).length, 2);

  const upload = fakeNpm({}, { publish: '@persevie/grimoire-css' });
  assert.throws(() => publishAll(directories, upload.npm, () => {}), /npm publish @persevie\/grimoire-css@.* failed/);
  // The plugin is not published without the package it names.
  assert.ok(!upload.calls.some((call) => call.includes('vite-plugin-grimoire-css') && call.startsWith('publish')));

  // The whole list is checked first: a missing last package stops the job before any upload.
  fs.rmSync(directories.at(-1), { recursive: true });
  const incomplete = fakeNpm({});
  assert.throws(() => publishAll(directories, incomplete.npm, () => {}), /Missing assembled packages/);
  assert.deepEqual(incomplete.calls, []);
});

test('the release job publishes every assembled package in the order of the assembly', () => {
  const workflow = fs.readFileSync(path.join(NPM_DIR, '../.github/workflows/build_release.yml'), 'utf8');
  const command = /node npm\/scripts\/publish\.cjs((?:\s+(?:\\\s+)?npm-packages\/\S+)+)/.exec(workflow);
  assert.ok(command);
  const names = command[1].split(/[\s\\]+/).filter(Boolean).map((directory) => directory.replace('npm-packages/', ''));
  assert.deepEqual(names, PACKAGES);
});

test('the publication command needs at least one directory', () => {
  const result = run(process.execPath, [path.join(NPM_DIR, 'scripts', 'publish.cjs')]);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /usage: publish\.cjs DIRECTORY\.\.\./);
});

test('the source manifests have the engine version and name no unpublished package', () => {
  for (const name of ['cli', 'vite-plugin-grimoire-css']) {
    const manifest = JSON.parse(fs.readFileSync(path.join(NPM_DIR, name, 'package.json'), 'utf8'));
    assert.equal(manifest.version, VERSION, name);
    assert.equal(manifest.private, true, name);
    assert.equal(manifest.optionalDependencies, undefined, name);
    assert.equal(manifest.dependencies, undefined, name);
  }
});
