// The assembled packages installed from their tarballs, as a user installs them.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { ENGINE, EXE, NPM_DIR, VERSION, hasCommand, isRunning, run, tempDir, waitFor, writeTree } from './helpers.mjs';

const require = createRequire(import.meta.url);
const { assemble } = require('../scripts/assemble.cjs');
const HOST = `${process.platform}-${process.arch}`;
const PROJECT = {
  'grimoire/config/grimoire.config.json': JSON.stringify({
    projects: [{ projectName: 'main', inputPaths: ['src/**/*.js'], output: 'src/grimoire.css' }],
  }),
  'src/main.js': "import './grimoire.css';\ndocument.body.className = 'display:flex';\n",
  'index.html': '<!doctype html><html><body><script type="module" src="/src/main.js"></script></body></html>\n',
};

// Assembles the host packages once and packs them.
function packTarballs() {
  const out = tempDir('gcss-packages-');
  const assembled = assemble({ version: VERSION, binaries: { [HOST]: ENGINE }, out: path.join(out, 'packages') });
  assert.deepEqual(assembled.checked, [HOST]);
  const tarballs = {};
  for (const name of [HOST, 'cli', 'vite-plugin-grimoire-css']) {
    const packed = run('npm', ['pack', '--json', '--pack-destination', out], { cwd: path.join(out, 'packages', name) });
    assert.equal(packed.status, 0, packed.stderr);
    tarballs[name] = path.join(out, JSON.parse(packed.stdout)[0].filename);
  }
  return { out, tarballs };
}

function emptyProject(prefix) {
  const root = tempDir(prefix);
  writeTree(root, { 'package.json': JSON.stringify({ name: 'app', private: true, type: 'module' }), ...PROJECT });
  return root;
}

test('the packages have the published manifests', () => {
  const out = tempDir('gcss-assemble-');
  assemble({ version: VERSION, binaries: { [HOST]: ENGINE }, out });
  const platform = JSON.parse(fs.readFileSync(path.join(out, HOST, 'package.json'), 'utf8'));
  assert.equal(platform.name, `@persevie/grimoire-css-${HOST}`);
  assert.deepEqual(platform.files, ['grimoire_css' + EXE]);
  assert.deepEqual([platform.os, platform.cpu], [[process.platform], [process.arch]]);
  if (process.platform !== 'win32') {
    assert.equal(fs.statSync(path.join(out, HOST, 'grimoire_css')).mode & 0o777, 0o755);
  }
  const cli = JSON.parse(fs.readFileSync(path.join(out, 'cli', 'package.json'), 'utf8'));
  assert.equal(cli.name, '@persevie/grimoire-css');
  assert.equal(cli.private, undefined);
  assert.deepEqual(cli.bin, { grimoire_css: 'bin.cjs' });
  assert.deepEqual(cli.optionalDependencies, {
    '@persevie/grimoire-css-darwin-arm64': VERSION,
    '@persevie/grimoire-css-darwin-x64': VERSION,
    '@persevie/grimoire-css-linux-x64': VERSION,
    '@persevie/grimoire-css-win32-x64': VERSION,
  });
  assert.equal(cli.dependencies, undefined);
  const plugin = JSON.parse(fs.readFileSync(path.join(out, 'vite-plugin-grimoire-css', 'package.json'), 'utf8'));
  assert.equal(plugin.private, undefined);
  assert.equal(plugin.peerDependencies['@persevie/grimoire-css'], VERSION);
  for (const name of ['cli', 'vite-plugin-grimoire-css']) {
    assert.ok(fs.existsSync(path.join(out, name, 'README.md')), name);
    assert.ok(fs.existsSync(path.join(out, name, 'LICENSE')), name);
  }
  // A source manifest stays private: npm refuses to publish it by mistake.
  assert.equal(JSON.parse(fs.readFileSync(path.join(NPM_DIR, 'cli', 'package.json'), 'utf8')).private, true);
});

test('npm installs the tarballs; npx runs the single bin of the package with its arguments and exit code', async () => {
  const { tarballs } = packTarballs();
  const root = emptyProject('gcss-npm-');
  const install = run('npm', ['install', '--no-audit', '--no-fund', tarballs[HOST], tarballs.cli], {
    cwd: root,
  });
  assert.equal(install.status, 0, install.stdout + install.stderr);

  const version = run('npx', ['--no', '--', '@persevie/grimoire-css', '--version'], { cwd: root });
  assert.equal(version.status, 0, version.stderr);
  assert.equal(version.stdout.trim(), `grimoire_css ${VERSION}`);

  const build = run('npx', ['--no', '--', '@persevie/grimoire-css', 'build'], { cwd: root });
  assert.equal(build.status, 0, build.stdout + build.stderr);
  assert.match(fs.readFileSync(path.join(root, 'src', 'grimoire.css'), 'utf8'), /display:\s*flex/);

  // One argument with a space reaches the binary unchanged; its exit code reaches the caller.
  const wrong = run('npx', ['--no', '--', '@persevie/grimoire-css', 'build', '--a b'], { cwd: root });
  assert.equal(wrong.status, 1);
  assert.match(wrong.stderr, /Unknown option for build: --a b\./);

  const { binaryPath } = require(path.join(root, 'node_modules', '@persevie', 'grimoire-css'));
  assert.equal(
    binaryPath(),
    path.join(root, 'node_modules', '@persevie', `grimoire-css-${HOST}`, 'grimoire_css' + EXE),
  );
});

test('Ctrl-C stops the binary and the launcher', { skip: process.platform === 'win32' && 'POSIX signals' }, async () => {
  const { tarballs } = packTarballs();
  const root = emptyProject('gcss-signal-');
  const install = run('npm', ['install', '--no-audit', '--no-fund', tarballs[HOST], tarballs.cli], {
    cwd: root,
  });
  assert.equal(install.status, 0, install.stderr);
  const launcher = spawn(path.join(root, 'node_modules', '.bin', 'grimoire_css'), ['build', '--watch'], {
    cwd: root,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let output = '';
  launcher.stdout.on('data', (text) => (output += text));
  launcher.stderr.on('data', (text) => (output += text));
  const exited = new Promise((resolve) => launcher.once('exit', (code, signal) => resolve({ code, signal })));
  const engine = await waitFor(() => {
    const children = run('pgrep', ['-P', String(launcher.pid)]).stdout.trim();
    return children && Number(children.split('\n')[0]);
  }, 'the native process');
  await waitFor(() => fs.existsSync(path.join(root, 'src', 'grimoire.css')), 'the first build');
  // Only the launcher gets the signal, as when a tool stops it; it forwards the signal.
  launcher.kill('SIGINT');
  const { code, signal } = await exited;
  assert.ok(code === 0 || signal === 'SIGINT', `exit ${code} ${signal}: ${output}`);
  await waitFor(() => !isRunning(engine), 'the native process to exit', 5_000);
});

test('a missing platform package and an unsupported platform name the ways out', () => {
  const { tarballs } = packTarballs();
  const root = emptyProject('gcss-missing-');
  const install = run('npm', ['install', '--no-audit', '--no-fund', '--omit=optional', tarballs.cli], {
    cwd: root,
  });
  assert.equal(install.status, 0, install.stderr);
  const missing = run(process.execPath, [path.join(root, 'node_modules', '@persevie', 'grimoire-css', 'bin.cjs'), '--version']);
  assert.equal(missing.status, 1);
  assert.match(missing.stderr, new RegExp(`@persevie/grimoire-css-${HOST}`));
  assert.match(missing.stderr, /Reinstall with optional dependencies/);
  assert.match(missing.stderr, /cargo install grimoire_css/);

  const script = `Object.defineProperty(process, 'arch', { value: 'mips' }); require(${JSON.stringify(
    path.join(root, 'node_modules', '@persevie', 'grimoire-css'),
  )}).binaryPath();`;
  const unsupported = run(process.execPath, ['-e', script]);
  assert.notEqual(unsupported.status, 0);
  assert.match(unsupported.stderr, new RegExp(`no native binary for ${process.platform}-mips`));
  assert.match(unsupported.stderr, /cargo install grimoire_css/);
});

test('pnpm installs the tarballs and runs the binary', { skip: !hasCommand('pnpm') && 'pnpm is not installed' }, () => {
  const { tarballs } = packTarballs();
  const root = emptyProject('gcss-pnpm-');
  const install = run('pnpm', ['add', tarballs[HOST], tarballs.cli], { cwd: root });
  assert.equal(install.status, 0, install.stdout + install.stderr);
  const version = run('pnpm', ['exec', 'grimoire_css', '--version'], { cwd: root });
  assert.equal(version.status, 0, version.stdout + version.stderr);
  assert.equal(version.stdout.trim(), `grimoire_css ${VERSION}`);
  const wrong = run('pnpm', ['exec', 'grimoire_css', 'build', '--a b'], { cwd: root });
  assert.equal(wrong.status, 1);
  assert.match(wrong.stderr, /Unknown option for build: --a b\./);
});

test('yarn installs the tarballs and runs the binary', { skip: !hasCommand('yarn') && 'yarn is not installed' }, () => {
  const { tarballs } = packTarballs();
  const root = emptyProject('gcss-yarn-');
  // Yarn 1 resolves every optional dependency, also of other platforms; those versions exist
  // only after a release, so empty local packages stand in for them. They declare no platform: Yarn 1
  // does not treat a resolution as optional and would refuse another one.
  const manifestPath = path.join(root, 'package.json');
  const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  manifest.resolutions = { [`@persevie/grimoire-css-${HOST}`]: `file:${tarballs[HOST]}` };
  for (const target of ['darwin-arm64', 'darwin-x64', 'linux-x64', 'win32-x64'].filter((name) => name !== HOST)) {
    const name = `@persevie/grimoire-css-${target}`;
    writeTree(root, {
      [`other-platforms/${target}/package.json`]: JSON.stringify({ name, version: VERSION }),
    });
    manifest.resolutions[name] = `file:./other-platforms/${target}`;
  }
  fs.writeFileSync(manifestPath, JSON.stringify(manifest));
  const install = run('yarn', ['add', tarballs.cli], { cwd: root });
  assert.equal(install.status, 0, install.stdout + install.stderr);
  const version = run('yarn', ['grimoire_css', '--version'], { cwd: root });
  assert.equal(version.status, 0, version.stdout + version.stderr);
  assert.match(version.stdout, new RegExp(`grimoire_css ${VERSION.replaceAll('.', '\\.')}`));
});

test('the Vite plugin finds the engine through the installed @persevie/grimoire-css package', async () => {
  const { tarballs } = packTarballs();
  const root = emptyProject('gcss-plugin-');
  // The test brings its own Vite; npm does not fetch the peer.
  const install = run(
    'npm',
    ['install', '--no-audit', '--no-fund', '--legacy-peer-deps', ...Object.values(tarballs)],
    { cwd: root },
  );
  assert.equal(install.status, 0, install.stdout + install.stderr);
  const { createBuilder } = await import('vite8');
  const pluginEntry = path.join(root, 'node_modules', '@persevie', 'vite-plugin-grimoire-css', 'index.js');
  const { default: grimoire } = await import(pathToFileURL(pluginEntry).href);
  const builder = await createBuilder({ root, configFile: false, logLevel: 'silent', plugins: [grimoire()] });
  await builder.buildApp();
  const assets = path.join(root, 'dist', 'assets');
  const css = fs.readdirSync(assets).filter((name) => name.endsWith('.css'));
  assert.equal(css.length, 1);
  assert.match(fs.readFileSync(path.join(assets, css[0]), 'utf8'), /display:\s*flex/);
});
