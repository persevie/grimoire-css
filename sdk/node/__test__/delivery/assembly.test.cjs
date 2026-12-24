'use strict'
const fs = require('node:fs'),
  path = require('node:path'),
  os = require('node:os')
const test = require('node:test'),
  assert = require('node:assert/strict')
const { assemble } = require('../../scripts/assemble.cjs')
const platforms = require('../../scripts/platforms.cjs')
// The identity of the checkout that assembles the packages.
const source = { engineVersion: '7.8.9', engineSourceHash: 'a'.repeat(64) }
function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'gcss-assembly-'))
  t.after(() => fs.rmSync(root, { recursive: true, force: true }))
  for (const [name, target] of Object.entries(platforms)) {
    const packageName = '@persevie/grimoire-css-sdk-' + name
    fs.mkdirSync(path.join(root, 'npm', name), { recursive: true })
    fs.mkdirSync(path.join(root, 'artifacts', name), { recursive: true })
    fs.writeFileSync(
      path.join(root, 'npm', name, 'package.json'),
      JSON.stringify({ name: packageName, version: '3.0.0' }),
    )
    fs.writeFileSync(
      path.join(root, 'artifacts', name, 'engine-info.json'),
      JSON.stringify({
        sdkContract: 1,
        sdkVersion: '3.0.0',
        ...source,
        bindingBuildId: 'b'.repeat(64) + '-normal-release',
        target,
      }),
    )
    fs.writeFileSync(path.join(root, 'artifacts', name, 'grimoire-css-sdk.' + name + '.node'), 'test-only payload')
  }
  for (const file of ['README.md', 'LICENSE', 'index.js']) fs.writeFileSync(path.join(root, file), file)
  fs.writeFileSync(
    path.join(root, 'package.json'),
    JSON.stringify({
      name: '@persevie/grimoire-css-sdk',
      version: '3.0.0',
      private: true,
      files: ['index.js', 'engine-info.json'],
    }),
  )
  return root
}
test('package assembly retains five target identities and rejects incomplete release', (t) => {
  const root = fixture(t)
  assert.equal(assemble(root, path.join(root, 'artifacts'), source, true).length, 5)
  const info = JSON.parse(fs.readFileSync(path.join(root, 'dist', 'engine-info.json')))
  assert.equal(Object.keys(info.targets).length, 5)
  assert.deepEqual(fs.readdirSync(path.join(root, 'dist')).sort(), [
    'LICENSE',
    'README.md',
    'engine-info.json',
    'index.js',
    'package.json',
  ])
  const published = JSON.parse(fs.readFileSync(path.join(root, 'dist', 'package.json')))
  assert.equal(published.private, undefined)
  assert.deepEqual(published.optionalDependencies, {
    '@persevie/grimoire-css-sdk-darwin-arm64': '3.0.0',
    '@persevie/grimoire-css-sdk-darwin-x64': '3.0.0',
    '@persevie/grimoire-css-sdk-linux-arm64-gnu': '3.0.0',
    '@persevie/grimoire-css-sdk-linux-x64-gnu': '3.0.0',
    '@persevie/grimoire-css-sdk-win32-x64-msvc': '3.0.0',
  })
  assert.equal(JSON.parse(fs.readFileSync(path.join(root, 'package.json'))).optionalDependencies, undefined)
  fs.rmSync(path.join(root, 'artifacts', 'win32-x64-msvc'), { recursive: true })
  assert.throws(() => assemble(root, path.join(root, 'artifacts'), source, true), /Missing platform/)
})
for (const [field, value] of [
  ['sdkVersion', '3.0.1'],
  ['engineVersion', '7.8.10'],
  ['engineSourceHash', 'c'.repeat(64)],
  ['bindingBuildId', 'b'.repeat(64) + '-controls-release'],
  ['bindingBuildId', 'c'.repeat(64) + '-normal-release'],
  ['target', 'wrong'],
])
  test('reject ' + field + ' ' + value, (t) => {
    const root = fixture(t),
      p = path.join(root, 'artifacts', 'darwin-x64', 'engine-info.json')
    const info = JSON.parse(fs.readFileSync(p))
    info[field] = value
    fs.writeFileSync(p, JSON.stringify(info))
    assert.throws(() => assemble(root, path.join(root, 'artifacts'), source, true))
    assert(!fs.existsSync(path.join(root, 'dist')))
  })
test('reject binaries of one engine source that is not the source of this checkout', (t) => {
  const root = fixture(t)
  for (const other of [
    { ...source, engineSourceHash: 'd'.repeat(64) },
    { ...source, engineVersion: '7.9.0' },
  ])
    assert.throws(() => assemble(root, path.join(root, 'artifacts'), other, true), /Invalid normal release identity/)
  assert(!fs.existsSync(path.join(root, 'dist')))
})
test('reject binaries of another SDK version', (t) => {
  const root = fixture(t),
    p = path.join(root, 'package.json')
  fs.writeFileSync(p, JSON.stringify({ ...JSON.parse(fs.readFileSync(p)), version: '3.0.1' }))
  assert.throws(() => assemble(root, path.join(root, 'artifacts'), source, true), /Invalid normal release identity/)
})
test('reject a platform package of another version', (t) => {
  const root = fixture(t),
    p = path.join(root, 'npm', 'linux-x64-gnu', 'package.json')
  fs.writeFileSync(p, JSON.stringify({ name: '@persevie/grimoire-css-sdk-linux-x64-gnu', version: '2.0.0' }))
  assert.throws(() => assemble(root, path.join(root, 'artifacts'), source, true), /Platform package version mismatch/)
  assert(!fs.existsSync(path.join(root, 'dist')))
})
