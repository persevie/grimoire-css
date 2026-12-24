'use strict'
// The engine sources of this checkout: the SDK builds with them and records their hash.
const fs = require('node:fs')
const path = require('node:path')
const crypto = require('node:crypto')
const engine = path.resolve(__dirname, '../../..')
function tree(directory, prefix = '') {
  return fs.readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const relative = prefix + entry.name
    if (entry.name === '.DS_Store') return []
    if (entry.isSymbolicLink()) throw new Error('Source hash does not follow symlinks')
    return entry.isDirectory() ? tree(path.join(directory, entry.name), relative + '/') : [relative]
  })
}
function hash(base, files) {
  const digest = crypto.createHash('sha256')
  for (const name of files.sort()) {
    const bytes = fs.readFileSync(path.join(base, name))
    digest.update(name + '\0' + bytes.length + '\0')
    digest.update(bytes)
  }
  return digest.digest('hex')
}
function engineIdentity(directory = engine) {
  const version = /^version = "([^"]+)"/m.exec(fs.readFileSync(path.join(directory, 'Cargo.toml'), 'utf8'))?.[1]
  if (!version) throw new Error('The engine Cargo.toml has no version')
  return {
    engineVersion: version,
    engineSourceHash: hash(
      directory,
      tree(path.join(directory, 'src'), 'src/').concat(['Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', 'build.rs']),
    ),
  }
}
module.exports = { engine, engineIdentity, hash, tree }
