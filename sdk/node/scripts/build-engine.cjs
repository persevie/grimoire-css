'use strict'
const fs = require('node:fs')
const path = require('node:path')
const { spawnSync } = require('node:child_process')
const root = path.resolve(__dirname, '..')
const platforms = require('./platforms.cjs')
const { engine, engineIdentity, hash, tree } = require('./engine-source.cjs')
const options = new Set(process.argv.slice(2))
for (const option of options)
  if (!['--controls', '--debug', '--check', '--offline'].includes(option))
    throw new Error('Unknown build option: ' + option)
const host = spawnSync('rustc', ['+1.100.1', '-vV'], { encoding: 'utf8' })
if (host.status !== 0) throw new Error(host.stderr)
const triple = host.stdout.match(/^host: (.+)$/m)?.[1]
const platformName = Object.keys(platforms).find((name) => platforms[name] === triple)
if (!platformName) throw new Error('Unsupported native build host: ' + triple)
const offline = options.has('--offline') ? ['--offline'] : []
const graph = spawnSync('cargo', ['metadata', ...offline, '--locked', '--format-version', '1'], {
  cwd: root,
  encoding: 'utf8',
})
if (graph.status !== 0) throw new Error(graph.stderr)
const metadata = JSON.parse(graph.stdout)
const source = engineIdentity()
const core = metadata.packages.filter((pkg) => pkg.name === 'grimoire_css')
if (
  core.length !== 1 ||
  core[0].version !== source.engineVersion ||
  fs.realpathSync(core[0].manifest_path) !== fs.realpathSync(path.join(engine, 'Cargo.toml'))
)
  throw new Error('Unexpected engine dependency')
if (metadata.resolve.nodes.find((node) => node.id === core[0].id).features.includes('analyzer'))
  throw new Error('Memory SDK unexpectedly enables analyzer')
for (const name of ['RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'RUSTC_BOOTSTRAP'])
  if (process.env[name]) throw new Error('Unexpected build override: ' + name)
const control = options.has('--controls')
const debug = options.has('--debug')
const info = {
  sdkContract: 1,
  sdkVersion: JSON.parse(fs.readFileSync(path.join(root, 'package.json'))).version,
  ...source,
}
const bindingFiles = [
  ...tree(path.join(root, 'src'), 'src/'),
  ...tree(path.join(root, 'engine'), 'engine/').filter((name) => !name.endsWith('.md')),
  'Cargo.toml',
  'Cargo.lock',
  'build.rs',
  'package.json',
  'scripts/build-engine.cjs',
  'scripts/engine-source.cjs',
  'scripts/platforms.cjs',
]
info.bindingBuildId = hash(root, bindingFiles) + (control ? '-controls' : '-normal') + (debug ? '-debug' : '-release')
const flags = control ? ['--features', 'sdk-controls'] : []
const check = options.has('--check')
const profile = debug ? [] : ['--release']
const args = check
  ? ['clippy', ...offline, '--locked', ...profile, '--all-targets', ...flags, '--', '-D', 'warnings']
  : ['build', ...offline, '--locked', ...profile, ...flags]
const env = {
  ...process.env,
  RUSTUP_TOOLCHAIN: '1.100.1',
  GCSS_ENGINE_VERSION: info.engineVersion,
  GCSS_ENGINE_SOURCE_HASH: info.engineSourceHash,
  GCSS_BINDING_BUILD_ID: info.bindingBuildId,
  GCSS_SDK_VERSION: info.sdkVersion,
}
const result = spawnSync('cargo', args, { cwd: root, env, stdio: 'inherit' })
if (result.status !== 0) process.exit(result.status ?? 1)
if (!check) {
  const target = process.env.CARGO_TARGET_DIR || path.join(root, 'target')
  const basename =
    process.platform === 'darwin'
      ? 'libgrimoire_css_sdk.dylib'
      : process.platform === 'win32'
        ? 'grimoire_css_sdk.dll'
        : 'libgrimoire_css_sdk.so'
  const binary = path.join(root, 'grimoire-css-sdk.' + platformName + '.node')
  fs.copyFileSync(path.join(target, debug ? 'debug' : 'release', basename), binary)
  const actual = require(binary).engineInfo()
  for (const [key, value] of Object.entries(info))
    if (actual[key] !== value) throw new Error('Native metadata mismatch: ' + key)
  if (actual.target !== triple) throw new Error('Native target mismatch')
  fs.writeFileSync(
    path.join(root, 'engine-info.json'),
    JSON.stringify({ targets: { [triple]: actual } }, null, 2) + '\n',
  )
  if (!control && !debug) {
    const artifact = path.join(root, 'artifacts', platformName)
    fs.mkdirSync(artifact, { recursive: true })
    fs.copyFileSync(binary, path.join(artifact, path.basename(binary)))
    fs.writeFileSync(path.join(artifact, 'engine-info.json'), JSON.stringify(actual, null, 2) + '\n')
  }
  console.log(JSON.stringify(actual))
}
