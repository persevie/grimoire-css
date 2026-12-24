'use strict'
const fs = require('node:fs'),
  path = require('node:path'),
  os = require('node:os')
const test = require('node:test'),
  assert = require('node:assert/strict')
const { engine, engineIdentity } = require('../../scripts/engine-source.cjs')
function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'gcss-engine-'))
  t.after(() => fs.rmSync(root, { recursive: true, force: true }))
  fs.mkdirSync(path.join(root, 'src/core'), { recursive: true })
  fs.writeFileSync(path.join(root, 'Cargo.toml'), '[package]\nname = "grimoire_css"\nversion = "7.8.9"\n')
  for (const file of ['Cargo.lock', 'rust-toolchain.toml', 'build.rs', 'src/lib.rs', 'src/core/a.css'])
    fs.writeFileSync(path.join(root, file), file)
  return root
}
test('the SDK uses the engine of this checkout', () => {
  assert.equal(engine, path.resolve(__dirname, '../../../..'))
  assert.match(fs.readFileSync(path.join(engine, 'Cargo.toml'), 'utf8'), /^name = "grimoire_css"$/m)
  assert.deepEqual(engineIdentity(), engineIdentity(engine))
})
test('the engine version comes from Cargo.toml', (t) => {
  const root = fixture(t)
  assert.equal(engineIdentity(root).engineVersion, '7.8.9')
  fs.writeFileSync(path.join(root, 'Cargo.toml'), '[package]\nname = "grimoire_css"\n')
  assert.throws(() => engineIdentity(root), /has no version/)
})
for (const file of ['Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', 'build.rs', 'src/lib.rs', 'src/core/a.css'])
  test('the source hash covers ' + file, (t) => {
    const root = fixture(t)
    const before = engineIdentity(root).engineSourceHash
    fs.appendFileSync(path.join(root, file), '\n')
    assert.notEqual(engineIdentity(root).engineSourceHash, before)
  })
test('the source hash covers added files and ignores files outside the engine sources', (t) => {
  const root = fixture(t)
  const before = engineIdentity(root).engineSourceHash
  fs.writeFileSync(path.join(root, 'README.md'), 'text')
  fs.mkdirSync(path.join(root, 'sdk/node/src'), { recursive: true })
  fs.writeFileSync(path.join(root, 'sdk/node/src/lib.rs'), 'text')
  assert.equal(engineIdentity(root).engineSourceHash, before)
  fs.writeFileSync(path.join(root, 'src/new.rs'), '')
  assert.notEqual(engineIdentity(root).engineSourceHash, before)
})
