'use strict'
const assert = require('node:assert/strict')
const { performance } = require('node:perf_hooks')
const { setTimeout: delay } = require('node:timers/promises')
const native = require('../../index.js')
const validate = require('../../engine/validation.cjs')
const p95 = (a) => a.toSorted((a, b) => a - b)[Math.ceil(0.95 * a.length) - 1]
;(async () => {
  const idle = []
  let prior = performance.now()
  for (let i = 0; i < 20; i++) {
    await delay(1)
    const now = performance.now()
    idle.push(now - prior)
    prior = now
  }
  const input = validate.project({
    name: 'negative',
    sources: [{ id: 'a', text: '"width:2px"' + ' '.repeat(64 * 1024 * 1024 - 11) }],
  })
  const loaded = []
  for (let i = 0; i < 10; i++) {
    const start = performance.now()
    const reply = native.controlSyncCompile(input)
    assert.equal(reply.output.css, '.width\\:2px{width:2px}')
    assert.equal(reply.output.offThread, false)
    await delay(1)
    loaded.push(performance.now() - start)
  }
  const result = {
    idle_p95_ms: p95(idle),
    loaded_p95_ms: p95(loaded),
    delta_ms: p95(loaded) - p95(idle),
    budget_ms: 10,
  }
  console.log(JSON.stringify(result))
  assert.ok(result.delta_ms <= 10, 'synchronous-core variant must fail heartbeat budget')
})().catch((e) => {
  console.error(e)
  process.exitCode = 1
})
