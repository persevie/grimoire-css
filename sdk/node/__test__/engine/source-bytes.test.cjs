'use strict'
const test = require('node:test'),
  assert = require('node:assert/strict')
const { setImmediate: yieldTurn } = require('node:timers/promises')
const { getEventListeners } = require('node:events')
const sdk = require('../../engine/index.cjs'),
  native = require('../../index.js')
const validate = require('../../engine/validation.cjs')
const { SourceByteCounter, SLICE_UNITS } = require('../../engine/source-bytes.cjs')
const MiB = 1024 * 1024
const project = (text) => ({ name: 'quota-host', sources: [{ id: 'a', text }] })
const resource = (name) => (error) =>
  sdk.isEngineError(error) &&
  error.details.code === 'RESOURCE_LIMIT' &&
  error.details.resource === name &&
  error.inputState === 'unchanged'
const stats = () => {
  const s = native.nativeStats()
  for (const key of ['resources', 'tasks', 'cleanups', 'faults']) assert.equal(s[key], 0)
}
function count(input) {
  const counter = new SourceByteCounter(input)
  while (!counter.advance()) {}
  return counter.total
}
function padded(bytes) {
  return '"width:2px"' + ' '.repeat(bytes - 11)
}

test('exact UTF8 counting retains split surrogate pairs, NUL and empty sources', () => {
  const text = ' '.repeat(SLICE_UNITS - 1) + '😀é\0終' + 'x'.repeat(SLICE_UNITS + 3)
  const input = validate.project({
    name: 'unicode',
    sources: [
      { id: 'empty', text: '' },
      { id: 'one', text },
      { id: 'same', text },
    ],
  })
  assert.equal(count(input), 2 * Buffer.byteLength(text, 'utf8'))
  assert.equal(count(validate.change({ id: 'a', version: 1, text }, 'update')), Buffer.byteLength(text, 'utf8'))
  assert.throws(() => count(validate.project(project('\ud800'))), /well-formed/)
})

test('exact source and capture byte limits remain before native materialization', async () => {
  const exact = padded(64 * MiB),
    over = exact + ' ',
    nonAscii = '€'.repeat(Math.floor((64 * MiB) / 3) + 1)
  assert.equal(count(validate.project(project(exact))), 64 * MiB)
  assert.equal(
    count(
      validate.project({
        name: 'capture',
        sources: Array.from({ length: 4 }, (_, i) => ({ id: String(i), text: exact })),
      }),
    ),
    256 * MiB,
  )
  const original = native.NativeTicket.prototype.execute
  let reached = 0
  native.NativeTicket.prototype.execute = function () {
    reached++
    throw Error('native materialization must not run')
  }
  try {
    await assert.rejects(sdk.compile(project(over)), resource('source bytes'))
    await assert.rejects(sdk.compile(project(nonAscii)), resource('source bytes'))
    await assert.rejects(
      sdk.compile({
        name: 'capture',
        sources: [
          ...Array.from({ length: 4 }, (_, i) => ({ id: String(i), text: exact })),
          { id: 'overflow', text: 'x' },
        ],
      }),
      resource('capture bytes'),
    )
    assert.equal(reached, 0)
    const advance = SourceByteCounter.prototype.advance
    try {
      SourceByteCounter.prototype.advance = function () {
        return true
      }
      await assert.rejects(assert.rejects(sdk.compile(project(over)), resource('source bytes')), assert.AssertionError)
      assert.equal(reached, 1, 'removing the real quota check makes the public assertion fail')
    } finally {
      SourceByteCounter.prototype.advance = advance
    }
  } finally {
    native.NativeTicket.prototype.execute = original
  }
  assert.equal((await sdk.compile(project(exact))).css, '.width\\:2px{width:2px}')
  stats()
})

test('snapshot survives caller mutation across quota preparation turns', async () => {
  const input = project(padded(3 * MiB)),
    pending = sdk.createSession(input)
  input.name = 'changed'
  input.sources[0].id = 'changed'
  input.sources[0].text = '"width:999px"'
  input.sources.length = 0
  const session = await pending
  try {
    assert.equal((await session.build()).css, '.width\\:2px{width:2px}')
    assert.equal(
      (await session.updateSource({ id: 'a', version: 1, text: '"height:3px"' })).css,
      '.height\\:3px{height:3px}',
    )
  } finally {
    await session.close()
  }
  stats()
})

test('abort during preparation releases permit/listener before dispatch', async () => {
  const signal = new AbortController(),
    original = native.NativeTicket.prototype.execute
  let reached = 0
  native.NativeTicket.prototype.execute = function (...args) {
    reached++
    return Reflect.apply(original, this, args)
  }
  try {
    const pending = sdk.compile(project(padded(16 * MiB)), { signal: signal.signal })
    await yieldTurn()
    signal.abort()
    await assert.rejects(
      pending,
      (error) => sdk.isEngineError(error) && error.details.code === 'CANCELLED' && error.inputState === 'unchanged',
    )
    assert.equal(reached, 0)
    assert.equal(getEventListeners(signal.signal, 'abort').length, 0)
    stats()
  } finally {
    native.NativeTicket.prototype.execute = original
  }
})

test('cancel before update dispatch does not consume version; close waits preparation', async () => {
  const session = await sdk.createSession(project('"width:2px"'))
  const old = await session.build()
  try {
    const abort = new AbortController(),
      pending = session.updateSource({ id: 'a', version: 1, text: padded(16 * MiB) }, { signal: abort.signal })
    await yieldTurn()
    abort.abort()
    await assert.rejects(
      pending,
      (e) => sdk.isEngineError(e) && e.details.code === 'CANCELLED' && e.inputState === 'unchanged',
    )
    const result = await session.updateSource({ id: 'a', version: 1, text: '"height:3px"' })
    assert.equal(result.css, '.height\\:3px{height:3px}')
    assert.ok(!result.diagnostics.some((d) => d.code === 'stale_documents'))
    const closingWork = session.updateSource({ id: 'a', version: 2, text: padded(16 * MiB) })
    const close = session.close()
    await assert.rejects(
      closingWork,
      (e) => sdk.isEngineError(e) && e.details.code === 'CANCELLED' && e.inputState === 'unchanged',
    )
    await close
    assert.equal(old.css, '.width\\:2px{width:2px}')
    stats()
  } finally {
    await session.close()
  }
})

test('overquota source lists cannot force Unicode traversal of every body', async () => {
  const text = '終'.repeat(MiB),
    sources = Array.from({ length: 10000 }, (_, i) => ({ id: 'source-' + i, text }))
  const original = String.prototype.isWellFormed,
    execute = native.NativeTicket.prototype.execute,
    bound = 320 * MiB
  let units = 0,
    reached = 0
  String.prototype.isWellFormed = function (...args) {
    units += this.length
    if (units > bound) throw Error('Unicode traversal exceeded source/capture bound')
    return Reflect.apply(original, this, args)
  }
  native.NativeTicket.prototype.execute = function () {
    reached++
    throw Error('overquota input reached native materialization')
  }
  try {
    await assert.rejects(sdk.compile({ name: 'bounded-unicode', sources }), resource('capture bytes'))
    assert.ok(units <= bound)
    assert.equal(reached, 0)
  } finally {
    String.prototype.isWellFormed = original
    native.NativeTicket.prototype.execute = execute
  }
  stats()
})
