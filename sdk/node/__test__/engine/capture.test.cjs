'use strict'
const test = require('node:test')
const assert = require('node:assert/strict')
const sdk = require('@persevie/grimoire-css-sdk/engine')
const native = require('../../index.js')
test('real capture-budget failed append retains actual slot and recovers without gaps', async () => {
  const sessions = []
  const text = '"width:2px"' + ' '.repeat(64 * 1024 * 1024 - 11)
  try {
    for (let i = 0; i < 4; i++) sessions.push(await sdk.createSession({ name: 'p', sources: [{ id: 'a', text }] }))
    const s = sessions[0]
    await assert.rejects(
      s.updateSource({ id: 'failed', version: 0, text: '"color:red"' }),
      (e) =>
        sdk.isEngineError(e) && e.details.code === 'RESOURCE_LIMIT' && e.details.resource === 'captured content bytes',
    )
    await sessions.pop().close()
    await assert.rejects(s.build(), (e) => sdk.isEngineError(e))
    // Another source can materialize while the earlier invalid slot keeps build Dirty.
    await assert.rejects(s.updateSource({ id: 'other', version: 0, text: '"height:3px"' }), (e) => sdk.isEngineError(e))
    // Spells with equal coverage sort by spelling regardless of source order.
    assert.equal(
      (await s.updateSource({ id: 'failed', version: 1, text: '"color:red"' })).css,
      '.color\\:red{color:red}.height\\:3px{height:3px}.width\\:2px{width:2px}',
    )
    assert.equal(
      (await s.updateSource({ id: 'last', version: 0, text: '"display:block"' })).css,
      '.color\\:red{color:red}.display\\:block{display:block}.height\\:3px{height:3px}.width\\:2px{width:2px}',
    )
  } finally {
    await Promise.all(sessions.map((s) => s.close()))
  }
  assert.equal(native.nativeStats().resources, 0)
  assert.equal(native.nativeStats().faults, 0)
})
