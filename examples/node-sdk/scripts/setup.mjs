// Installs the locked development tools, then the SDK packages built in sdk/node.
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const sdk = resolve(root, '../../sdk/node');
const platforms = createRequire(import.meta.url)(join(sdk, 'scripts/platforms.cjs'));
const host = `${process.platform}-${process.arch}`;
const platform = Object.keys(platforms).find(name => name === host || name.startsWith(host + '-'));
if (!platform) throw Error(`The SDK has no native package for ${host}`);

const packages = [join(sdk, 'npm', platform), join(sdk, 'dist')];
const built = [join(packages[0], `grimoire-css-js.${platform}.node`), join(packages[1], 'package.json')];
if (!built.every(file => existsSync(file)))
  throw Error('Build the SDK first: run npm ci, npm run build and npm run assemble in sdk/node');

function npm(args, options = {}) {
  // npm is a command script on Windows, so its arguments must need no quotes: all paths are relative.
  const result = spawnSync('npm', args, { cwd: root, encoding: 'utf8', shell: process.platform === 'win32', ...options });
  if (result.error) throw result.error;
  if (result.status !== 0) throw Error(`npm ${args[0]} failed:\n${result.stderr ?? ''}`);
  return result.stdout;
}

const quiet = ['--ignore-scripts', '--no-audit', '--no-fund'];
npm(['ci', ...quiet], { stdio: 'inherit' });
// The archives are in node_modules, which npm ci creates again on the next run.
const archives = mkdtempSync(join(root, 'node_modules', '.sdk-'));
try {
  const files = packages.map(directory => {
    const [packed] = JSON.parse(npm(
      ['pack', '--ignore-scripts', '--json', '--pack-destination', relative(directory, archives)], { cwd: directory }));
    return './' + relative(root, join(archives, packed.filename)).replaceAll('\\', '/');
  });
  // --offline: the SDK packages come only from this checkout. npm skips the native packages of
  // other platforms, which are optional.
  npm(['install', '--no-save', '--no-package-lock', '--offline', ...quiet, ...files], { stdio: 'inherit' });
} finally {
  rmSync(archives, { recursive: true, force: true });
}
console.log(`Installed the SDK packages of sdk/node for ${platform}.`);
