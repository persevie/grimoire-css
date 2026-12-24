'use strict'
const fs = require('node:fs')
const path = require('node:path')
const platforms = require('./platforms.cjs')
const { engineIdentity } = require('./engine-source.cjs')
const fields = ['sdkContract', 'sdkVersion', 'engineVersion', 'engineSourceHash', 'bindingBuildId']
// The source manifest is private and names no native packages, so npm installs the development
// tools without the unpublished platform versions. The published manifest is written here.
function manifest(pkg) {
  const published = { ...pkg, optionalDependencies: {} }
  delete published.private
  for (const name of Object.keys(platforms)) published.optionalDependencies[pkg.name + '-' + name] = pkg.version
  return published
}
// `source` is the identity of the engine sources that every native binary must come from.
function assemble(root, directory, source, all = false) {
  const pkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json')))
  const targets = {}
  let reference
  const entries = []
  for (const [name, target] of Object.entries(platforms)) {
    const input = path.join(directory, name)
    if (!fs.existsSync(input)) {
      if (all) throw new Error('Missing platform: ' + name)
      continue
    }
    const info = JSON.parse(fs.readFileSync(path.join(input, 'engine-info.json')))
    if (
      info.target !== target ||
      info.sdkContract !== 1 ||
      info.sdkVersion !== pkg.version ||
      info.engineVersion !== source.engineVersion ||
      info.engineSourceHash !== source.engineSourceHash ||
      !/^[a-f0-9]{64}-normal-release$/.test(info.bindingBuildId)
    )
      throw new Error('Invalid normal release identity: ' + name)
    if (reference && fields.some((field) => reference[field] !== info[field]))
      throw new Error('Mixed platform builds: ' + name)
    reference = info
    const platform = JSON.parse(fs.readFileSync(path.join(root, 'npm', name, 'package.json')))
    if (platform.name !== pkg.name + '-' + name || platform.version !== pkg.version)
      throw new Error('Platform package version mismatch: ' + name)
    const binary = path.join(input, 'grimoire-css-sdk.' + name + '.node')
    if (!fs.statSync(binary).isFile() || fs.statSync(binary).size === 0)
      throw new Error('Missing native binary: ' + name)
    entries.push({ name, binary })
    targets[target] = info
  }
  if (!entries.length) throw new Error('No native artifacts')
  // Validate the whole set before writing any package files.
  for (const { name, binary } of entries) fs.copyFileSync(binary, path.join(root, 'npm', name, path.basename(binary)))
  // The root package is packed and published from dist/, which holds only the published files.
  const dist = path.join(root, 'dist')
  fs.rmSync(dist, { recursive: true, force: true })
  fs.mkdirSync(dist)
  for (const file of ['README.md', 'LICENSE', ...pkg.files.filter((file) => file !== 'engine-info.json')])
    fs.cpSync(path.join(root, file), path.join(dist, file), { recursive: true })
  fs.writeFileSync(path.join(dist, 'engine-info.json'), JSON.stringify({ targets }, null, 2) + '\n')
  fs.writeFileSync(path.join(dist, 'package.json'), JSON.stringify(manifest(pkg), null, 2) + '\n')
  return Object.keys(targets)
}
if (require.main === module)
  console.log(
    JSON.stringify(
      assemble(
        path.resolve(__dirname, '..'),
        path.resolve(process.argv[2] || 'artifacts'),
        engineIdentity(),
        process.argv.includes('--all'),
      ),
    ),
  )
module.exports = { assemble }
