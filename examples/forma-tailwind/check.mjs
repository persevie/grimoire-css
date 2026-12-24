// Tailwind adapter for the same independent browser checks.
// Usage: BENCH_DEPS=/path/to/playwright/deps node check.mjs TAILWIND_DEPS NEW_OUTPUT_DIRECTORY
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { execFileSync, spawnSync } from 'node:child_process';
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync, symlinkSync } from 'node:fs';

const here = dirname(fileURLToPath(import.meta.url));
const [depsArg, outputArg] = process.argv.slice(2);
if (!depsArg || !outputArg || !process.env.BENCH_DEPS) {
  throw new Error('Usage: BENCH_DEPS=/path/to/deps node check.mjs TAILWIND_DEPS NEW_OUTPUT_DIRECTORY');
}
const deps = resolve(depsArg);
const binary = join(deps, 'node_modules/@tailwindcss/cli/dist/index.mjs');
for (const name of ['tailwindcss', '@tailwindcss/cli']) {
  assert.equal(JSON.parse(readFileSync(join(deps, 'node_modules', name, 'package.json'))).version, '4.3.3', 'Pinned compiler version');
}
const output = resolve(outputArg);
assert(!existsSync(output), 'Use a new evidence directory; previous runs must be preserved.');
mkdirSync(output, { recursive: true });
const require = createRequire(join(resolve(process.env.BENCH_DEPS), 'package.json'));
const { chromium } = require('playwright-core');
const chrome = process.env.CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
import { pages, serve, theme, core, checkVariant } from '../forma/contract.mjs';
const sourceFiles = [...pages, 'app.js', 'styles.css', 'package.json', 'package-lock.json'];
const results = [];
const sha = data => createHash('sha256').update(data).digest('hex');
const json = (path, value) => writeFileSync(path, JSON.stringify(value, null, 2) + '\n');

function copy(name) {
  const root = join(output, 'work', name);
  for (const file of sourceFiles) {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    cpSync(join(here, file), join(root, file));
  }
  symlinkSync(join(deps, 'node_modules'), join(root, 'node_modules'), 'dir');
  return root;
}
function change(root, file, from, to) {
  const path = join(root, file);
  const source = readFileSync(path, 'utf8');
  assert(source.includes(from), `Missing change target: ${file}: ${from}`);
  writeFileSync(path, source.replace(from, to));
}
function build(root, name) {
  const run = spawnSync(process.execPath, [binary, '-i', 'styles.css', '-o', 'dist/site.css', '--minify'], {
    cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'],
  });
  writeFileSync(join(output, `${name}-build.txt`), (run.stdout || '') + (run.stderr || ''));
  if (run.error) throw run.error;
  assert.equal(run.status, 0, `${name}: Tailwind build failed`);
}
async function negative(browser, name, mutate, expected) {
  const root = copy(name);
  mutate(root);
  build(root, name);
  const server = await serve(root);
  const page = await browser.newPage({ viewport: { width: 360, height: 1000 }, reducedMotion: 'reduce' });
  try {
    await page.goto(server.url);
    await theme(page, name === 'negative-theme' ? 'dark' : 'light');
    let detected = '';
    try { await core(page, 360, 'base', name === 'negative-theme' ? 'dark' : 'light'); }
    catch (error) { detected = error.message; }
    assert(detected.includes(expected), `${name}: expected ${expected}, got ${detected || 'no failure'}`);
    results.push({ control: name, expected, detected, status: 'Pass' });
  } finally { await page.close(); await server.close(); }
}

const base = copy('base');
const changed = copy('changed');
change(changed, 'styles.css', '#245c46', '#713f64');
change(changed, 'styles.css', '--fluid-start: 360', '--fluid-start: 400');
change(changed, 'styles.css', '--fluid-end: 1280', '--fluid-end: 1200');
change(changed, 'styles.css', '--button-radius: 12px', '--button-radius: 20px');
for (const file of [...pages, 'app.js']) assert.equal(sha(readFileSync(join(base, file))), sha(readFileSync(join(changed, file))), 'change scope: HTML/JS unchanged');
try { writeFileSync(join(output, 'change.diff'), execFileSync('diff', ['-ru', '--exclude=node_modules', base, changed], { encoding: 'utf8' })); }
catch (error) { if (error.status !== 1) throw error; writeFileSync(join(output, 'change.diff'), error.stdout); }
build(base, 'base');
build(changed, 'changed');
const browser = await chromium.launch({ executablePath: chrome, headless: true });
json(join(output, 'environment.json'), {
  node: process.version, platform: process.platform, arch: process.arch,
  browser: browser.version(), playwright: require('playwright-core/package.json').version,
  compiler: 'tailwindcss/@tailwindcss/cli 4.3.3',
  compilerLockSha256: sha(readFileSync(join(deps, 'package-lock.json'))),
  binarySha256: sha(readFileSync(binary)), sources: Object.fromEntries(sourceFiles.map(file => [file, sha(readFileSync(join(here, file)))])),
  oracleSha256: sha(readFileSync(join(here, '../forma/contract.mjs'))),
  checkerSha256: sha(readFileSync(fileURLToPath(import.meta.url))),
});
try {
  await checkVariant(browser, base, 'base', output, results);
  await checkVariant(browser, changed, 'changed', output, results);
  await negative(browser, 'negative-size', root => change(root, 'styles.css', '--title-min: 42', '--title-min: 41'), 'fluid title');
  await negative(browser, 'negative-theme', root => change(root, 'styles.css', '--paper: #111c17', '--paper: #f6f4ed'), 'theme tokens');
  await negative(browser, 'negative-component', root => change(root, 'index.html', 'class="primary"', 'class="primary !rounded-[4px]"'), 'primary action');
  json(join(output, 'results.json'), { status: 'Pass', results });
  console.log(`Pass: ${results.length} page/state and interaction/control receipts. Evidence: ${output}`);
} catch (error) {
  json(join(output, 'results.json'), { status: 'Fail', error: error.stack, results });
  throw error;
} finally {
  await browser.close();
  const entries = [];
  function walk(dir) {
    for (const entry of readdirSync(dir, { withFileTypes: true }).sort((a,b) => a.name.localeCompare(b.name))) {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (!entry.isSymbolicLink()) entries.push(`${sha(readFileSync(path))}  ${path.slice(output.length + 1)}`);
    }
  }
  walk(output);
  writeFileSync(join(output, 'sha256.txt'), entries.join('\n') + '\n');
}
