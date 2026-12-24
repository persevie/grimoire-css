'use strict'
const test = require('node:test')
const assert = require('node:assert/strict')
const { Worker } = require('node:worker_threads')
const { getEventListeners } = require('node:events')
const { setTimeout: delay } = require('node:timers/promises')
const sdk = require('@persevie/grimoire-css-sdk/engine')
const native = require('../../index.js')
const controlTest = typeof native.controlArm === 'function' ? test : test.skip
const CLEANUP = 3
const QUEUE = 8
const input = (width = '2px') => ({ name: 'preview', sources: [{ id: 'a', text: `"width:${width}"` }] })
const code = (e, c) => sdk.isEngineError(e) && e.details.code === c
async function until(check, what) {
  for (let i = 0; i < 2000; i++) {
    if (check()) return
    await delay(1)
  }
  throw new Error(what + ': ' + JSON.stringify(native.nativeStats()))
}
const reached = (id) => until(() => native.controlReached(id), 'native barrier not reached')
const waiting = (n) => until(() => native.nativeStats().waiting === n, 'waiting != ' + n)
async function clean() {
  await until(() => {
    const n = native.nativeStats()
    return !n.resources && !n.tasks && !n.cleanups && !n.waiting
  }, 'native state not released')
  assert.equal(native.nativeStats().faults, 0)
}
// Observe settlement at once, so a rejection before the final await is never unhandled.
const settle = (p) =>
  p.then(
    (value) => ({ status: 'fulfilled', value }),
    (reason) => ({ status: 'rejected', reason }),
  )
function track(promise) {
  const seen = { settled: false }
  promise.then(
    () => {
      seen.settled = true
    },
    () => {
      seen.settled = true
    },
  )
  return seen
}

controlTest('request during cleanup waits and runs exactly once after it', async () => {
  const a = await sdk.createSession(input())
  const b = await sdk.createSession(input('3px'))
  const gate = native.controlArm(CLEANUP)
  try {
    const closing = a.close()
    await reached(gate)
    const runs = native.controlRuns()
    const p = b.updateSource({ id: 'a', version: 1, text: '"width:4px"' })
    const seen = track(p)
    await waiting(1)
    await delay(5)
    assert.equal(seen.settled, false)
    assert.equal(native.controlRuns(), runs)
    native.controlRelease(gate)
    assert.equal((await p).css, '.width\\:4px{width:4px}')
    assert.equal(native.controlRuns(), runs + 1)
    await closing
  } finally {
    native.controlRelease(gate)
    await a.close()
    await b.close()
  }
  await clean()
})

controlTest('abort of a waiting request removes it and keeps the version', async () => {
  const a = await sdk.createSession(input())
  const b = await sdk.createSession(input('3px'))
  const gate = native.controlArm(CLEANUP)
  const abort = new AbortController()
  try {
    const closing = a.close()
    await reached(gate)
    const runs = native.controlRuns()
    const p = b.updateSource({ id: 'a', version: 1, text: '"width:4px"' }, { signal: abort.signal })
    await waiting(1)
    abort.abort()
    await assert.rejects(p, (e) => code(e, 'CANCELLED') && e.inputState === 'unchanged')
    assert.equal(native.nativeStats().waiting, 0)
    assert.equal(native.controlRuns(), runs)
    assert.equal(getEventListeners(abort.signal, 'abort').length, 0)
    native.controlRelease(gate)
    await closing
    assert.equal((await b.updateSource({ id: 'a', version: 1, text: '"width:5px"' })).css, '.width\\:5px{width:5px}')
  } finally {
    native.controlRelease(gate)
    await a.close()
    await b.close()
  }
  await clean()
})

controlTest('close of a waiting session cancels its request without running it', async () => {
  const a = await sdk.createSession(input())
  const b = await sdk.createSession(input('3px'))
  const gate = native.controlArm(CLEANUP)
  try {
    const closingA = a.close()
    await reached(gate)
    const runs = native.controlRuns()
    const p = b.build()
    const observed = p.catch((e) => e)
    await waiting(1)
    const closingB = b.close()
    await assert.rejects(b.build(), (e) => code(e, 'SESSION_CLOSED'))
    const error = await observed
    assert.ok(code(error, 'CANCELLED'), String(error))
    assert.equal(error.inputState, 'unchanged')
    assert.equal(native.nativeStats().waiting, 0)
    assert.equal(native.controlRuns(), runs)
    native.controlRelease(gate)
    await closingA
    await closingB
  } finally {
    native.controlRelease(gate)
    await a.close()
    await b.close()
  }
  await clean()
})

controlTest('overflow of the bounded queue rejects before copying input', async () => {
  const a = await sdk.createSession(input())
  const gate = native.controlArm(CLEANUP)
  const pending = []
  let trap = 0
  try {
    const closing = a.close()
    await reached(gate)
    for (let i = 0; i < QUEUE; i++) pending.push(settle(sdk.createSession(input())))
    await waiting(QUEUE)
    const bad = {
      get name() {
        trap++
        throw Error('must not be copied')
      },
      sources: [],
    }
    await assert.rejects(sdk.createSession(bad), (e) => code(e, 'SERVER_BUSY') && e.details.scope === 'process')
    assert.equal(trap, 0)
    assert.equal(native.nativeStats().waiting, QUEUE)
    native.controlRelease(gate)
    await closing
  } finally {
    native.controlRelease(gate)
    const settled = await Promise.all(pending)
    // Eight creations compete for four engine roots: the rest get core ServerBusy, never a hang.
    for (const r of settled) if (r.status === 'rejected') assert.ok(code(r.reason, 'SERVER_BUSY'), String(r.reason))
    assert.ok(settled.some((r) => r.status === 'fulfilled'))
    await Promise.all(settled.filter((r) => r.status === 'fulfilled').map((r) => r.value.close()))
    await a.close()
  }
  await clean()
})

controlTest('a cleanup that starts later does not delay a waiting request', async () => {
  const a = await sdk.createSession(input())
  const b = await sdk.createSession(input('3px'))
  const c = await sdk.createSession(input('4px'))
  const first = native.controlArm(CLEANUP)
  const second = native.controlArm(CLEANUP)
  try {
    const closingA = a.close()
    await reached(first)
    const p = b.build()
    await waiting(1)
    const closingC = c.close() // Its cleanup priority starts after B was queued.
    native.controlRelease(first)
    await reached(second)
    assert.equal(native.nativeStats().cleanups, 1)
    assert.equal((await p).css, '.width\\:3px{width:3px}')
    native.controlRelease(second)
    await closingA
    await closingC
  } finally {
    native.controlRelease(first)
    native.controlRelease(second)
    await a.close()
    await b.close()
    await c.close()
  }
  await clean()
})

controlTest('terminating a Worker with a waiting request releases it', async () => {
  const a = await sdk.createSession(input())
  const gate = native.controlArm(CLEANUP)
  const modulePath = require.resolve('@persevie/grimoire-css-sdk/engine')
  const source = `const {parentPort,workerData}=require('node:worker_threads');const sdk=require(workerData.modulePath);sdk.createSession({name:'p',sources:[{id:'a',text:'"width:9px"'}]}).catch(()=>{});parentPort.postMessage('queued');setInterval(()=>{},1000);`
  let worker
  try {
    const closing = a.close()
    await reached(gate)
    worker = new Worker(source, { eval: true, workerData: { modulePath } })
    await new Promise((res, rej) => {
      worker.once('error', rej)
      worker.once('message', res)
    })
    await waiting(1)
    await worker.terminate()
    worker = undefined
    await waiting(0)
    native.controlRelease(gate)
    await closing
  } finally {
    native.controlRelease(gate)
    if (worker) await worker.terminate()
    await a.close()
  }
  await clean()
})

controlTest('requests beyond the task pool wait instead of failing', async () => {
  const limit = native.nativeStats().taskLimit
  const gates = []
  const held = []
  const queued = []
  try {
    for (let i = 0; i < limit; i++) {
      const g = native.controlArm(0)
      gates.push(g)
      held.push(sdk.createSession(input()))
      await reached(g)
    }
    for (let i = 0; i < 2; i++) queued.push(sdk.compile(input(`${i + 5}px`)))
    await waiting(2)
    assert.equal(native.nativeStats().tasks, limit)
    native.controlRelease(gates[0])
    const results = await Promise.all(queued)
    assert.deepEqual(
      results.map((r) => r.css),
      ['.width\\:5px{width:5px}', '.width\\:6px{width:6px}'],
    )
  } finally {
    gates.forEach((g) => native.controlRelease(g))
    const settled = await Promise.allSettled([...held, ...queued])
    await Promise.all(settled.filter((r) => r.status === 'fulfilled' && r.value.close).map((r) => r.value.close()))
  }
  await clean()
})

controlTest('the pool grants queued requests in arrival order', async () => {
  const limit = native.nativeStats().taskLimit
  const gates = []
  const held = []
  const queued = []
  const enqueue = (tag) => {
    native.controlTag(tag)
    queued.push(settle(sdk.compile(input(`${tag + 4}px`))))
  }
  native.controlAdmitted()
  try {
    for (let i = 0; i < limit; i++) {
      const g = native.controlArm(0)
      gates.push(g)
      held.push(settle(sdk.createSession(input())))
      await reached(g)
    }
    for (const tag of [1, 2, 3, 4]) enqueue(tag)
    await waiting(4)
    // Free slots last-armed first; each granted request frees its slot again when it ends.
    for (let i = limit - 1; i >= 0; i--) native.controlRelease(gates[i])
    await waiting(0)
    assert.deepEqual(native.controlAdmitted(), [1, 2, 3, 4])
  } finally {
    gates.forEach((g) => native.controlRelease(g))
    const settled = await Promise.all([...held, ...queued])
    for (const r of settled) if (r.status === 'rejected') assert.ok(code(r.reason, 'SERVER_BUSY'), String(r.reason))
    await Promise.all(settled.filter((r) => r.status === 'fulfilled' && r.value.close).map((r) => r.value.close()))
  }
  await clean()
})
