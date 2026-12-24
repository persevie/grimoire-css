// Run as a fresh normal Node process; keep forced GC and malloc flags out.
'use strict'
const assert = require('node:assert/strict')
const path = require('node:path')
const base = process.argv[2] || path.resolve(__dirname, '../..')
const sdk = require(path.join(base, 'engine/index.cjs'))
const native = require(path.join(base, 'index.js'))
assert.deepEqual(process.execArgv, [])
assert.equal(process.env.MallocLargeCache, undefined)
;(async () => {
  const text = '"width:2px"' + ' '.repeat(64 * 1024 * 1024 - 11)
  const changed = text.replace('width:2px', 'width:3px')
  const project = { name: 'memory', sources: [{ id: 'a', text }] }
  for (let i = 0; i < 25; i++) {
    const session = await sdk.createSession(project)
    try {
      assert.equal((await session.build()).css, '.width\\:2px{width:2px}')
      assert.equal((await session.updateSource({ id: 'a', version: 1, text: changed })).css, '.width\\:3px{width:3px}')
      assert.equal((await session.removeSource({ id: 'a', version: 2 })).css, '')
      assert.equal((await session.updateSource({ id: 'a', version: 3, text })).css, '.width\\:2px{width:2px}')
    } finally {
      await session.close()
    }
  }
  const counts = native.nativeStats()
  for (const key of ['resources', 'tasks', 'cleanups', 'faults']) assert.equal(counts[key], 0)
  const peak = process.resourceUsage().maxRSS * 1024
  console.log(JSON.stringify({ cycles: 25, peak_bytes: peak, counts, forced_GC: false }))
  assert.ok(peak <= 1024 ** 3, '25 large-source cycles must not accumulate >1GiB')
})().catch((error) => {
  console.error(error)
  process.exitCode = 1
})
