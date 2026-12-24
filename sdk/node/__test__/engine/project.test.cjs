'use strict'
const test = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const native = require('../../index.js')

function project(html) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'gcss-project-'))
  fs.writeFileSync(path.join(root, 'index.html'), html)
  return root
}

test('init creates config and agent reference; build resolves with a summary', async () => {
  const root = project('<div class="display:flex gap:8px {:hover}colr:red"></div>')
  await native.init(root)
  assert.ok(fs.existsSync(path.join(root, 'grimoire/config/grimoire.config.json')))
  assert.ok(fs.existsSync(path.join(root, 'grimoire/AGENTS.md')))
  const configPath = path.join(root, 'grimoire/config/grimoire.config.json')
  const config = JSON.parse(fs.readFileSync(configPath, 'utf8'))
  config.projects[0] = { projectName: 'main', inputPaths: ['index.html'], output: 'dist/main.css' }
  fs.writeFileSync(configPath, JSON.stringify(config))
  const summary = await native.build(root)
  assert.deepEqual(summary.outputs, [path.join(root, 'dist/main.css')])
  assert.equal(summary.spellUses, 3)
  assert.deepEqual(summary.projectsWithoutSpells, [])
  assert.deepEqual(
    summary.spellWarnings.map((w) => [w.path, w.line, w.column, w.token]),
    [[path.join(root, 'index.html'), 1, 34, '{:hover}colr:red']],
  )
  assert.match(summary.spellWarnings[0].message, /'colr' is not a known CSS property/)
  assert.match(fs.readFileSync(path.join(root, 'dist/main.css'), 'utf8'), /display:flex/)
})

test('build rejects with the engine diagnostic instead of printing it', async () => {
  const root = project('<div class="display:flex_gap:8px"></div>')
  await native.init(root)
  const configPath = path.join(root, 'grimoire/config/grimoire.config.json')
  const config = JSON.parse(fs.readFileSync(configPath, 'utf8'))
  config.projects[0] = { projectName: 'main', inputPaths: ['index.html'], output: 'dist/main.css' }
  fs.writeFileSync(configPath, JSON.stringify(config))
  // Check the CLI diagnostic, including the source excerpt and the suggested fix.
  await assert.rejects(
    native.build(root),
    (error) =>
      /The value of 'display' contains another spell, 'gap:8px'\. An underscore joins these spells\./.test(
        error.message,
      ) &&
      /index\.html:1:13/.test(error.message) &&
      /help: Put a space between spells\./.test(error.message),
  )
})

test('runCli returns exit codes for the npm wrapper', () => {
  assert.equal(native.runCli(['--version']), 0)
  assert.equal(native.runCli(['no-such-command']), 1)
  assert.equal(typeof native.start, 'undefined')
})
