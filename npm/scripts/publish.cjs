'use strict';
// Publishes the given package directories in order. A version that npm already has is skipped, so
// a failed release job can run again.
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

function runNpm(args) {
  const result = spawnSync('npm', args, { encoding: 'utf8', shell: process.platform === 'win32' });
  if (result.error) throw result.error;
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

// True when the registry has this version, false when it has not; throws on other failures.
function isPublished(npm, name, version) {
  const view = npm(['view', `${name}@${version}`, 'version', '--json']);
  if (view.status === 0) {
    // npm prints nothing when the package exists without this version.
    return view.stdout.trim() !== '' && JSON.parse(view.stdout) === version;
  }
  if (/\bE404\b/.test(view.stderr)) return false;
  throw new Error(`npm view ${name}@${version} failed:\n${view.stderr}`);
}

function publishAll(directories, npm = runNpm, log = console.log) {
  const missing = directories.filter((directory) => !fs.existsSync(path.join(directory, 'package.json')));
  if (missing.length) throw new Error(`Missing assembled packages: ${missing.join(', ')}`);
  const result = { published: [], skipped: [] };
  for (const directory of directories) {
    const { name, version } = JSON.parse(fs.readFileSync(path.join(directory, 'package.json'), 'utf8'));
    if (isPublished(npm, name, version)) {
      log(`${name}@${version}: npm has this version; skipped.`);
      result.skipped.push(name);
      continue;
    }
    const publish = npm(['publish', directory, '--access', 'public', '--provenance']);
    if (publish.status !== 0) throw new Error(`npm publish ${name}@${version} failed:\n${publish.stderr}`);
    log(`${name}@${version}: published.`);
    result.published.push(name);
  }
  return result;
}

if (require.main === module) {
  const directories = process.argv.slice(2);
  if (!directories.length) {
    console.error('usage: publish.cjs DIRECTORY...');
    process.exit(1);
  }
  try {
    // npm reads a relative path such as npm/cli as the name of a GitHub repository.
    publishAll(directories.map((directory) => path.resolve(directory)));
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}

module.exports = { publishAll };
