// Observable page contracts, including an independent change request.
// Usage: BENCH_DEPS=/path/to/deps node check.mjs /path/to/grimoire_css /new/evidence/dir
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';

const here = dirname(fileURLToPath(import.meta.url));
const [binaryArg, outputArg] = process.argv.slice(2);
if (!binaryArg || !outputArg || !process.env.BENCH_DEPS) {
  throw new Error('Usage: BENCH_DEPS=/path/to/deps node check.mjs BINARY NEW_OUTPUT_DIRECTORY');
}
const binary = resolve(binaryArg);
const output = resolve(outputArg);
assert(!existsSync(output), 'Use a new evidence directory; previous runs must be preserved.');
mkdirSync(output, { recursive: true });
const require = createRequire(join(resolve(process.env.BENCH_DEPS), 'package.json'));
const { chromium } = require('playwright-core');
const chrome = process.env.CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
import { pages, serve, theme, core, checkVariant } from './contract.mjs';
const sourceFiles = [...pages, 'app.js', 'grimoire/tokens.css', 'grimoire/config/grimoire.config.json'];
const results = [];
const sha = data => createHash('sha256').update(data).digest('hex');
const json = (path, value) => writeFileSync(path, JSON.stringify(value, null, 2) + '\n');

function copy(name) {
  const root = join(output, 'work', name);
  for (const file of sourceFiles) {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    cpSync(join(here, file), join(root, file));
  }
  return root;
}
function change(root, file, from, to) {
  const path = join(root, file);
  const source = readFileSync(path, 'utf8');
  assert(source.includes(from), `Missing change target: ${file}: ${from}`);
  writeFileSync(path, source.replace(from, to));
}
function build(root, name, clean = true) {
  const log = execFileSync(binary, ['build', '--optimize'], { cwd: root, encoding: 'utf8' });
  writeFileSync(join(output, `${name}-build.txt`), log);
  const lint = JSON.parse(execFileSync(binary, ['lint'], { cwd: root, encoding: 'utf8' }));
  json(join(output, `${name}-lint.json`), lint);
  if (clean) assert.deepEqual(lint, { errors: [], notes: [], warnings: [] }, 'diagnostics: clean diagnostics');
}
async function negative(browser, name, mutate, expected) {
  const root = copy(name);
  mutate(root);
  build(root, name, false);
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
change(changed, 'grimoire/config/grimoire.config.json', '#245c46', '#713f64');
change(changed, 'grimoire/tokens.css', '--fluid-start: 360px', '--fluid-start: 400px');
change(changed, 'grimoire/tokens.css', '--fluid-end: 1280px', '--fluid-end: 1200px');
change(changed, 'grimoire/tokens.css', '--button-radius: 12px', '--button-radius: 20px');
for (const file of [...pages, 'app.js']) assert.equal(sha(readFileSync(join(base, file))), sha(readFileSync(join(changed, file))), 'change scope: HTML/JS unchanged');
try { writeFileSync(join(output, 'change.diff'), execFileSync('diff', ['-ru', base, changed], { encoding: 'utf8' })); }
catch (error) { if (error.status !== 1) throw error; writeFileSync(join(output, 'change.diff'), error.stdout); }
build(base, 'base');
build(changed, 'changed');
const browser = await chromium.launch({ executablePath: chrome, headless: true });
json(join(output, 'environment.json'), {
  node: process.version, platform: process.platform, arch: process.arch,
  browser: browser.version(), playwright: require('playwright-core/package.json').version,
  binarySha256: sha(readFileSync(binary)), sources: Object.fromEntries(sourceFiles.map(file => [file, sha(readFileSync(join(here, file)))])),
  oracleSha256: sha(readFileSync(join(here, 'contract.mjs'))),
  checkerSha256: sha(readFileSync(fileURLToPath(import.meta.url))),
});
try {
  await checkVariant(browser, base, 'base', output, results);
  await checkVariant(browser, changed, 'changed', output, results);
  await negative(browser, 'negative-size', root => change(root, 'grimoire/tokens.css', '--title-min: 42px', '--title-min: 41px'), 'fluid title');
  await negative(browser, 'negative-theme', root => change(root, 'grimoire/tokens.css', '--paper: #111c17', '--paper: #f6f4ed'), 'theme tokens');
  await negative(browser, 'negative-component', root => change(root, 'index.html', 'class="primary"', 'class="primary border-radius:$space-1"'), 'primary action');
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
      else entries.push(`${sha(readFileSync(path))}  ${path.slice(output.length + 1)}`);
    }
  }
  walk(output);
  writeFileSync(join(output, 'sha256.txt'), entries.join('\n') + '\n');
}
