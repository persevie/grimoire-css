'use strict'
const fs = require('node:fs')
const path = require('node:path')
const os = require('node:os')
const assert = require('node:assert/strict')
const { spawnSync } = require('node:child_process')
const root = path.resolve(__dirname, '..')
const out = path.resolve(process.argv[2] || fs.mkdtempSync(path.join(os.tmpdir(), 'gcss-package-')))
fs.mkdirSync(out, { recursive: true })
const consumer = path.join(out, 'consumer')
fs.mkdirSync(consumer) // Do not silently reuse an installed package from another run.
const env = {
  ...process.env,
  npm_config_cache: path.join(out, 'npm-cache'),
  npm_config_ignore_scripts: 'true',
  npm_config_audit: 'false',
  npm_config_fund: 'false',
}
function run(label, command, args, cwd = consumer, fail = false) {
  const r = spawnSync(command, args, {
    cwd,
    env,
    encoding: 'utf8',
    shell: process.platform === 'win32' && command === 'npm.cmd',
  })
  fs.writeFileSync(path.join(out, label + '.log'), (r.stdout || '') + (r.stderr || ''))
  assert.equal(fail ? r.status !== 0 : r.status === 0, true, label + ': ' + r.error + '\n' + r.stdout + r.stderr)
  return r.stdout
}
const npm = process.platform === 'win32' ? 'npm.cmd' : 'npm'
const pkg = require('../package.json')
const platforms = require('./platforms.cjs')
const triple = require('../index.js').engineInfo().target
const name = Object.keys(platforms).find((name) => platforms[name] === triple)
const archives = []
for (const [label, cwd] of [
  ['platform', path.join(root, 'npm', name)],
  ['root', path.join(root, 'dist')],
]) {
  const packed = JSON.parse(
    run('pack-' + label, npm, ['pack', '--ignore-scripts', '--json', '--pack-destination', out], cwd),
  )[0]
  if (label === 'root') {
    assert(packed.files.some((f) => f.path === 'engine-info.json'))
    assert(!packed.files.some((f) => /(?:\.node$|^src\/|^target\/|^releases\/)/.test(f.path)))
  }
  archives.push(path.join(out, packed.filename))
}
fs.writeFileSync(
  path.join(consumer, 'package.json'),
  JSON.stringify({ name: 'gcss-package-verification', private: true, version: '0.0.0' }),
)
run('install', npm, ['install', '--offline', '--ignore-scripts', '--no-audit', '--no-fund', ...archives])
const installed = path.join(consumer, 'node_modules', '@persevie', 'grimoire-css-sdk')
const published = JSON.parse(fs.readFileSync(path.join(installed, 'package.json')))
assert.equal(published.version, pkg.version)
assert.equal(published.private, undefined)
assert.deepEqual(
  published.optionalDependencies,
  Object.fromEntries(
    ['darwin-arm64', 'darwin-x64', 'linux-arm64-gnu', 'linux-x64-gnu', 'win32-x64-msvc'].map((p) => [
      '@persevie/grimoire-css-sdk-' + p,
      pkg.version,
    ]),
  ),
)
fs.cpSync(path.join(root, '__test__', 'engine'), path.join(installed, '__test__', 'engine'), { recursive: true })
const tests = fs
  .readdirSync(path.join(installed, '__test__', 'engine'))
  .filter((n) => n.endsWith('.test.cjs'))
  .map((n) => path.join(installed, '__test__', 'engine', n))
run('installed-contracts', process.execPath, ['--expose-gc', '--test', '--test-concurrency=1', ...tests])
run('installed-workers', process.execPath, [path.join(installed, '__test__', 'engine', 'worker-only.cjs')])
fs.writeFileSync(
  path.join(consumer, 'esm.mjs'),
  String.raw`import assert from 'node:assert/strict';
import {compile,createSession} from '@persevie/grimoire-css-sdk/engine';
const input={name:'p',sources:[{id:'a',text:'"width:2px"'}]};
assert.equal((await compile(input)).css, '.width\\:2px{width:2px}');
const s=await createSession(input);try{assert.equal((await s.updateSource({id:'a',version:1,text:'"width:3px"'})).css,'.width\\:3px{width:3px}');}finally{await s.close();}
`,
)
run('esm', process.execPath, ['esm.mjs'])
for (const name of ['preview-types.ts', 'type-controls.ts'])
  fs.copyFileSync(path.join(root, '__test__', 'engine', name), path.join(consumer, name))
const ts = {
  compilerOptions: {
    target: 'ES2022',
    module: 'NodeNext',
    moduleResolution: 'NodeNext',
    strict: true,
    exactOptionalPropertyTypes: true,
    noUncheckedIndexedAccess: true,
    noEmit: true,
    lib: ['ES2022'],
    types: ['node'],
    typeRoots: [path.join(root, 'node_modules', '@types')],
  },
  files: ['preview-types.ts', 'type-controls.ts'],
}
fs.writeFileSync(path.join(consumer, 'tsconfig.json'), JSON.stringify(ts))
const tsc = path.join(root, 'node_modules/typescript/bin/tsc')
const typescript = require('typescript/package.json').version
assert.match(typescript, /^7\./)
run('types', process.execPath, [tsc, '-p', 'tsconfig.json'])
// Negative control: without the @ts-expect-error directives, each line they guarded must fail.
const controls = path.join(consumer, 'type-controls.ts'),
  original = fs.readFileSync(controls, 'utf8')
const kept = [],
  guarded = new Set()
for (const line of original.split('\n'))
  if (line.includes('@ts-expect-error')) guarded.add(kept.length + 1)
  else kept.push(line)
assert(guarded.size > 0)
fs.writeFileSync(controls, kept.join('\n'))
const failed = new Set(
  [
    ...run('types-negative', process.execPath, [tsc, '-p', 'tsconfig.json'], consumer, true).matchAll(
      /^type-controls\.ts\((\d+),\d+\): error TS\d+/gm,
    ),
  ].map((m) => Number(m[1])),
)
assert.deepEqual(
  [...failed].sort((a, b) => a - b),
  [...guarded],
)
fs.writeFileSync(controls, original)
const infoPath = path.join(installed, 'engine-info.json'),
  infoBytes = fs.readFileSync(infoPath),
  info = JSON.parse(infoBytes)
info.targets[triple].engineSourceHash = '0'.repeat(64)
fs.writeFileSync(infoPath, JSON.stringify(info))
run('mismatch', process.execPath, [
  '-e',
  `const assert=require('node:assert/strict');const sdk=require('@persevie/grimoire-css-sdk/engine');sdk.compile({name:'p',sources:[]}).then(()=>{throw Error('accepted wrong metadata')},e=>assert.equal(e.details.code,'INCOMPATIBLE_ENGINE'));`,
])
fs.writeFileSync(infoPath, infoBytes)
console.log(
  JSON.stringify({
    outcome: 'Pass',
    archives,
    consumer,
    node: process.version,
    typescript,
    typeControls: guarded.size,
    target: triple,
    metadata: JSON.parse(infoBytes).targets[triple],
    optionalDependencies: published.optionalDependencies,
  }),
)
