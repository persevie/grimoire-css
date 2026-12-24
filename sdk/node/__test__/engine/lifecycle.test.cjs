'use strict'
const test = require('node:test')
const assert = require('node:assert/strict')
const { Worker } = require('node:worker_threads')
const { setTimeout: delay } = require('node:timers/promises')
const { getEventListeners } = require('node:events')
const sdk = require('@persevie/grimoire-css-sdk/engine')
const native = require('../../index.js')
const input = () => ({ name: 'p', sources: [{ id: '__proto__', text: '"width:2px"' }] })
async function empty() {
  for (let n = 0; n < 2000; n++) {
    const s = native.nativeStats()
    if (!s.resources && !s.tasks && !s.cleanups) {
      assert.equal(s.faults, 0)
      return
    }
    await delay(1)
  }
  assert.fail(JSON.stringify(native.nativeStats()))
}
test('GC fallback releases four abandoned roots and keeps old JS output', async () => {
  assert.equal(typeof global.gc, 'function')
  const old = await (async () => {
    const sessions = []
    for (let i = 0; i < 4; i++) sessions.push(await sdk.createSession(input()))
    return (await sessions[0].build()).css
  })()
  for (let i = 0; i < 30 && native.nativeStats().resources; i++) {
    global.gc()
    await delay(10)
  }
  await empty()
  assert.equal(old, '.width\\:2px{width:2px}')
  assert.equal((await sdk.compile(input())).css, old)
})
test('two real JS Worker environments use isolated owners', async () => {
  const modulePath = require.resolve('@persevie/grimoire-css-sdk/engine')
  const source = `const {parentPort,workerData}=require('node:worker_threads');const sdk=require(workerData.modulePath);(async()=>{const s=await sdk.createSession({name:'p',sources:[{id:'same',text:'"width:'+workerData.width+'px"'}]});parentPort.postMessage('ready');parentPort.once('message',async()=>{const a=await s.build();await s.close();parentPort.postMessage(a.css);parentPort.close();});})().catch(e=>{throw e});`
  const workers = [2, 3].map((width) => new Worker(source, { eval: true, workerData: { modulePath, width } }))
  try {
    await Promise.all(
      workers.map(
        (w) =>
          new Promise((res, rej) => {
            w.once('error', rej)
            w.once('message', (m) => {
              assert.equal(m, 'ready')
              res()
            })
          }),
      ),
    )
    const results = workers.map(
      (w) =>
        new Promise((res, rej) => {
          w.once('error', rej)
          w.once('message', res)
        }),
    )
    workers.forEach((w) => w.postMessage('go'))
    assert.deepEqual(await Promise.all(results), ['.width\\:2px{width:2px}', '.width\\:3px{width:3px}'])
  } finally {
    await Promise.all(workers.map((w) => w.terminate()))
  }
  await empty()
})
test('real normal-addon timer cancellation and listener release', async () => {
  const s = await sdk.createSession(input())
  const controller = new AbortController()
  try {
    const p = s.updateSource(
      { id: '__proto__', version: 1, text: '"width:3px"' + ' '.repeat(64 * 1024 * 1024 - 11) },
      { signal: controller.signal },
    )
    setImmediate(() => controller.abort())
    try {
      const r = await p
      assert.equal(r.css, '.width\\:3px{width:3px}')
    } catch (e) {
      assert.ok(sdk.isEngineError(e))
      assert.equal(e.details.code, 'CANCELLED')
    }
    assert.equal(getEventListeners(controller.signal, 'abort').length, 0)
    assert.equal(
      (await s.updateSource({ id: '__proto__', version: 2, text: '"width:2px"' })).css,
      '.width\\:2px{width:2px}',
    )
  } finally {
    await s.close()
  }
  await empty()
})
test('empty project, own sentinel IDs, safe integer version and accessor rejection', async () => {
  const s = await sdk.createSession({ name: 'empty', sources: [] })
  try {
    assert.equal((await s.build()).css, '')
    await s.updateSource({ id: 'constructor', version: Number.MAX_SAFE_INTEGER, text: '"width:2px"' })
    assert.equal(
      (await s.removeSource({ id: 'constructor', version: Number.MAX_SAFE_INTEGER })).diagnostics[0].code,
      'stale_documents',
    )
    let calls = 0
    const change = {
      id: 'x',
      version: 0,
      get text() {
        calls++
        return '"width:999px"'
      },
    }
    await assert.rejects(s.updateSource(change), (e) => e.details.code === 'INVALID_ARGUMENT')
    assert.equal(calls, 0)
  } finally {
    await s.close()
  }
  await empty()
})
test('actual native compute thread and incremental counters', async () => {
  const validate = require('../../engine/validation.cjs')
  const s = new native.NativeSession()
  async function call(input, creating = false) {
    const t = s.reserve(creating)
    try {
      const r = await t.execute(input)
      assert.equal(r.error, undefined)
      assert.equal(r.output.offThread, true)
      return r.output
    } finally {
      t.release()
    }
  }
  try {
    const a = await call(validate.project(input()), true)
    assert.equal(a.capturedSources, 1)
    assert.equal(a.extractedSources, 1)
    const no = await call({ kind: 'build' })
    assert.equal(no.capturedSources, 0)
    assert.equal(no.extractedSources, 0)
    const b = await call(validate.change({ id: '__proto__', version: 1, text: '"width:3px"' }, 'update'))
    assert.equal(b.capturedSources, 1)
    assert.equal(b.extractedSources, 1)
    assert.equal(b.css, '.width\\:3px{width:3px}')
  } finally {
    s.requestClose()
    while (s.closeStatus() === 0) await delay(1)
  }
  await empty()
})
