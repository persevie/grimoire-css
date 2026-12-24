'use strict'
const test = require('node:test')
const assert = require('node:assert/strict')
const { getEventListeners } = require('node:events')
const { setTimeout: delay } = require('node:timers/promises')
const sdk = require('@persevie/grimoire-css-sdk/engine')
const native = require('../../index.js')
const controlTest = typeof native.controlArm === 'function' ? test : test.skip
const input = () => ({ name: 'preview', sources: [{ id: 'a', text: '"width:2px"' }] })
const code = (e, c) => sdk.isEngineError(e) && e.details.code === c
async function reached(id) {
  for (let i = 0; i < 2000; i++) {
    if (native.controlReached(id)) return
    await delay(1)
  }
  throw new Error('native barrier not reached')
}
async function clean() {
  for (let i = 0; i < 1000; i++) {
    const n = native.nativeStats()
    if (!n.resources && !n.tasks && !n.cleanups && !n.waiting) {
      assert.equal(n.faults, 0)
      return
    }
    await delay(1)
  }
  assert.fail(JSON.stringify(native.nativeStats()))
}

controlTest('real worker pre-execution cancellation leaves version reusable', async () => {
  const s = await sdk.createSession(input())
  const a = new AbortController()
  const gate = native.controlArm(0)
  const p = s.updateSource({ id: 'a', version: 1, text: '"width:3px"' }, { signal: a.signal })
  try {
    await reached(gate)
    a.abort()
    native.controlRelease(gate)
    await assert.rejects(p, (e) => code(e, 'CANCELLED') && e.inputState === 'unchanged')
    assert.equal(getEventListeners(a.signal, 'abort').length, 0)
    assert.equal((await s.updateSource({ id: 'a', version: 1, text: '"width:3px"' })).css, '.width\\:3px{width:3px}')
  } finally {
    native.controlRelease(gate)
    await s.close()
  }
})
controlTest('cancel after ledger admission consumes version without invented slot', async () => {
  const s = await sdk.createSession(input())
  const a = new AbortController()
  const gate = native.controlArm(1)
  const p = s.updateSource({ id: 'failed', version: 0, text: '"color:red"' }, { signal: a.signal })
  try {
    await reached(gate)
    a.abort()
    native.controlRelease(gate)
    await assert.rejects(p, (e) => code(e, 'CANCELLED') && e.inputState === 'may-be-dirty')
    const stale = await s.updateSource({ id: 'failed', version: 0, text: '"width:999px"' })
    assert.equal(stale.css, '.width\\:2px{width:2px}')
    assert.deepEqual(stale.diagnostics, [{ code: 'stale_documents', count: 1 }])
    await s.updateSource({ id: 'other', version: 0, text: '"height:3px"' })
    assert.equal(
      (await s.updateSource({ id: 'failed', version: 1, text: '"color:red"' })).css,
      '.color\\:red{color:red}.height\\:3px{height:3px}.width\\:2px{width:2px}',
    )
  } finally {
    native.controlRelease(gate)
    await s.close()
  }
})
controlTest('abort after actual core commit reports success; listener freed', async () => {
  const s = await sdk.createSession(input())
  const a = new AbortController()
  const gate = native.controlArm(2)
  const p = s.updateSource({ id: 'a', version: 1, text: '"width:3px"' }, { signal: a.signal })
  try {
    await reached(gate)
    a.abort()
    native.controlRelease(gate)
    assert.equal((await p).css, '.width\\:3px{width:3px}')
    assert.equal((await s.build()).css, '.width\\:3px{width:3px}')
    assert.equal(getEventListeners(a.signal, 'abort').length, 0)
    a.abort()
  } finally {
    native.controlRelease(gate)
    await s.close()
  }
})
controlTest('abort between listener registration and post-registration check', async () => {
  const s = await sdk.createSession(input())
  const a = new AbortController()
  const original = a.signal.addEventListener.bind(a.signal)
  a.signal.addEventListener = (...args) => {
    original(...args)
    a.abort()
  }
  try {
    await assert.rejects(s.updateSource({ id: 'a', version: 1, text: '"width:3px"' }, { signal: a.signal }), (e) =>
      code(e, 'CANCELLED'),
    )
    assert.equal(getEventListeners(a.signal, 'abort').length, 0)
    assert.equal((await s.updateSource({ id: 'a', version: 1, text: '"width:3px"' })).css, '.width\\:3px{width:3px}')
  } finally {
    await s.close()
  }
})
controlTest('busy close waits actual worker and releases root; new requests closed', async () => {
  const s = await sdk.createSession(input())
  const gate = native.controlArm(1)
  const p = s.updateSource({ id: 'a', version: 1, text: '"width:3px"' })
  const observed = p.catch((e) => e)
  try {
    await reached(gate)
    let done = false
    const closing = s.close()
    closing.then(() => {
      done = true
    })
    assert.equal(s.close(), closing)
    await delay(5)
    assert.equal(done, false)
    await assert.rejects(s.build(), (e) => code(e, 'SESSION_CLOSED'))
    native.controlRelease(gate)
    assert.ok(code(await observed, 'CANCELLED'))
    await closing
    await clean()
  } finally {
    native.controlRelease(gate)
    await s.close()
  }
})
// The ninth waiting request must fail before the binding copies its input.
controlTest('process task reservation precedes full DTO copy; no unbounded queue', async () => {
  const gates = [],
    pending = []
  let trap = 0
  const settle = (p) =>
    p.then(
      (value) => ({ status: 'fulfilled', value }),
      (reason) => ({ status: 'rejected', reason }),
    )
  try {
    for (let i = 0; i < native.nativeStats().taskLimit; i++) {
      const g = native.controlArm(0)
      gates.push(g)
      pending.push(settle(sdk.createSession(input())))
      await reached(g)
    }
    for (let i = 0; i < 8; i++) pending.push(settle(sdk.createSession(input())))
    for (let i = 0; i < 1000 && native.nativeStats().waiting !== 8; i++) await delay(1)
    assert.equal(native.nativeStats().waiting, 8)
    const bad = {
      get name() {
        trap++
        throw Error('must not be copied')
      },
      sources: [],
    }
    await assert.rejects(sdk.createSession(bad), (e) => code(e, 'SERVER_BUSY') && e.details.scope === 'process')
    assert.equal(trap, 0)
    assert.equal(native.nativeStats().tasks, gates.length)
  } finally {
    gates.forEach((g) => native.controlRelease(g))
    const settled = await Promise.all(pending)
    // Twelve creations compete for four engine roots: the rest get core ServerBusy, never a hang.
    for (const x of settled) if (x.status === 'rejected') assert.ok(code(x.reason, 'SERVER_BUSY'), String(x.reason))
    await Promise.all(settled.filter((x) => x.status === 'fulfilled').map((x) => x.value.close()))
  }
  await clean()
})
controlTest('decimal u64 bridge preserves values above JS safe integer', () => {
  assert.equal(native.controlDecimal(), '9007199254740993')
})
controlTest('stale delete and repeated tombstone preserve highest version', async () => {
  const s = await sdk.createSession(input())
  try {
    await s.updateSource({ id: 'a', version: 2, text: '"width:3px"' })
    const stale = await s.removeSource({ id: 'a', version: 1 })
    assert.equal(stale.css, '.width\\:3px{width:3px}')
    assert.equal(stale.diagnostics[0].code, 'stale_documents')
    await s.removeSource({ id: 'a', version: 3 })
    await s.removeSource({ id: 'a', version: 4 })
    assert.equal((await s.updateSource({ id: 'a', version: 4, text: '"width:999px"' })).css, '')
    assert.equal((await s.updateSource({ id: 'a', version: 5, text: '"width:2px"' })).css, '.width\\:2px{width:2px}')
  } finally {
    await s.close()
  }
})
