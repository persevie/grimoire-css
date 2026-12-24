import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const NPM_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
export const REPO_DIR = path.resolve(NPM_DIR, '..');
export const EXE = process.platform === 'win32' ? '.exe' : '';

// The engine built from this checkout. CI sets GRIMOIRE_CSS_BIN to its debug build.
export const ENGINE = process.env.GRIMOIRE_CSS_BIN
  ? path.resolve(process.env.GRIMOIRE_CSS_BIN)
  : path.join(REPO_DIR, 'target', 'release', 'grimoire_css' + EXE);
if (!fs.existsSync(ENGINE)) {
  throw new Error(`No engine binary at ${ENGINE}. Run cargo build --release --bin grimoire_css or set GRIMOIRE_CSS_BIN.`);
}

export const VERSION = /^version = "([^"]+)"/m.exec(fs.readFileSync(path.join(REPO_DIR, 'Cargo.toml'), 'utf8'))[1];

const directories = [];
// At the end of the process: every server and child process of the tests is closed by then, and
// Windows does not remove a directory that is in use. A leftover directory fails no test.
process.on('exit', () => {
  for (const directory of directories) {
    try {
      fs.rmSync(directory, { recursive: true, force: true, maxRetries: 5 });
    } catch (error) {
      console.error(`Cannot remove ${directory}: ${error.message}`);
    }
  }
});

// A new directory under the system temporary directory, removed when the process ends. The native
// call also expands a short Windows name such as RUNNER~1, which Vite takes for another path.
export function tempDir(prefix) {
  const directory = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
  directories.push(directory);
  return directory;
}

export function writeTree(root, files) {
  for (const [name, text] of Object.entries(files)) {
    const file = path.join(root, name);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, text);
  }
}

// npm, pnpm and yarn are batch files on Windows; Node starts them only through a shell.
export function run(command, args, options = {}) {
  const shell = process.platform === 'win32' && ['npm', 'npx', 'pnpm', 'yarn'].includes(command);
  const quoted = shell ? args.map((arg) => (/[\s"]/.test(arg) ? `"${arg.replaceAll('"', '\\"')}"` : arg)) : args;
  return spawnSync(command, quoted, { encoding: 'utf8', timeout: 180_000, shell, ...options });
}

export function hasCommand(command) {
  const result = run(command, ['--version']);
  return !result.error && result.status === 0;
}

export async function waitFor(check, what, timeout = 10_000) {
  const end = Date.now() + timeout;
  for (;;) {
    const value = await check();
    if (value) return value;
    if (Date.now() > end) throw new Error(`Timed out waiting for ${what}`);
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}

export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export function isRunning(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error.code === 'EPERM';
  }
}
