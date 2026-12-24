'use strict';
const path = require('node:path');

const SCOPE = '@persevie/grimoire-css-';
// The published manifest names one optional package per released binary.
const PLATFORMS = Object.keys(require('./package.json').optionalDependencies ?? {}).map((name) =>
  name.slice(SCOPE.length),
);

function hostPlatform() {
  const platform = `${process.platform}-${process.arch}`;
  // The Linux binary links glibc. A musl system (Alpine) cannot run it.
  if (process.platform === 'linux' && !process.report.getReport().header.glibcVersionRuntime) {
    return `${platform} (musl)`;
  }
  return platform;
}

function binaryPath() {
  const platform = hostPlatform();
  if (!PLATFORMS.includes(platform)) {
    throw new Error(
      `@persevie/grimoire-css has no native binary for ${platform}. It has binaries for ${PLATFORMS.join(', ')} ` +
        '(Linux with glibc). Build the engine with `cargo install grimoire_css` and run that binary.',
    );
  }
  const name = SCOPE + platform;
  let directory;
  try {
    directory = path.dirname(require.resolve(`${name}/package.json`));
  } catch {
    throw new Error(
      `@persevie/grimoire-css cannot find ${name}, the package with the binary for ${platform}. ` +
        'Reinstall with optional dependencies (npm does not skip them unless --omit=optional or ' +
        '--no-optional is set), or build the engine with `cargo install grimoire_css`.',
    );
  }
  return path.join(directory, process.platform === 'win32' ? 'grimoire_css.exe' : 'grimoire_css');
}

module.exports = { binaryPath };
