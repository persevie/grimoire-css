'use strict'
const test = require('node:test')
const assert = require('node:assert/strict')
const sdk = require('@persevie/grimoire-css-sdk/engine')
const native = require('../../index.js')
const built = require('../../engine-info.json')
const basic = (text = '"width:2px"') => ({ name: 'preview', sources: [{ id: 'Card.tsx', text }] })
const theme = (wide) => ({ variables: { wide }, scrolls: { card: { spells: ['width:$'] } } })
const code = (value, expected) => sdk.isEngineError(value) && value.details.code === expected

function sparseSources(length) {
  const sources = []
  sources.length = length
  return sources
}

async function withSession(input, run) {
  const session = await sdk.createSession(input)
  try {
    return await run(session)
  } finally {
    await session.close()
  }
}

test('real compile, initial no-op, metadata, explicit targets', async () => {
  const input = basic('"user-select:none"')
  const none = '.user-select\\:none{user-select:none}'
  assert.equal((await sdk.compile(input)).css, none)
  for (const query of [undefined, null, '', 'chrome 120']) {
    assert.equal((await sdk.compile({ ...input, settings: { browserslist: query } })).css, none)
  }
  const prefixed = (await sdk.compile({ ...input, settings: { browserslist: 'safari 15' } })).css
  assert.equal(prefixed, '.user-select\\:none{-webkit-user-select:none;user-select:none}')
  assert.equal((await sdk.compile({ ...input, settings: { browserslist: 'defaults' } })).css, prefixed)
  await withSession(input, async (session) => {
    const a = await session.build()
    const b = await session.build()
    assert.equal(a.css, none)
    assert.equal(a.snapshotId, b.snapshotId)
    assert.equal(b.changed, false)
  })
  const info = await sdk.getEngineInfo()
  assert.deepEqual(info, built.targets[info.target])
  assert.equal(info.sdkContract, 1)
  assert.match(info.engineSourceHash, /^[a-f0-9]{64}$/)
})

test('edit/theme/delete/stale/recreate and JS-owned old output', async () => {
  const input = { ...basic('"card:$wide user-select:none"'), settings: theme('2px') }
  await withSession(input, async (session) => {
    const first = await session.build()
    assert.equal(first.css, '.card\\:\\$wide{width:2px}.user-select\\:none{user-select:none}')
    const updated = await session.updateSource({ id: 'Card.tsx', version: 1, text: '"card:$wide height:1px"' })
    assert.equal(updated.css, '.card\\:\\$wide{width:2px}.height\\:1px{height:1px}')
    const themed = await session.replaceSettings(theme('4px'))
    assert.equal(themed.css, '.card\\:\\$wide{width:4px}.height\\:1px{height:1px}')
    const removed = await session.removeSource({ id: 'Card.tsx', version: 2 })
    assert.equal(removed.css, '')
    const stale = await session.updateSource({ id: 'Card.tsx', version: 2, text: '"width:999px"' })
    assert.equal(stale.css, '')
    assert.deepEqual(stale.diagnostics, [{ code: 'stale_documents', count: 1 }])
    const restored = await session.updateSource({ id: 'Card.tsx', version: 3, text: '"card:$wide"' })
    assert.equal(restored.css, '.card\\:\\$wide{width:4px}')
    first.css = 'caller mutation'
    assert.equal((await session.build()).css, restored.css)
    await session.close()
    assert.equal(restored.css, '.card\\:\\$wide{width:4px}')
  })
})

test('failed settings remain Dirty and recover explicitly', async () => {
  await withSession(basic(), async (session) => {
    const old = await session.build()
    await assert.rejects(
      session.replaceSettings({ browserslist: 'this-browser-does-not-exist' }),
      (e) => code(e, 'INVALID_SETTINGS') && e.inputState === 'may-be-dirty',
    )
    await assert.rejects(session.build(), (e) => code(e, 'INVALID_SESSION_OPERATION'))
    assert.equal(old.css, '.width\\:2px{width:2px}')
    assert.equal((await session.replaceSettings({})).css, old.css)
    await assert.rejects(session.replaceSettings(), (e) => code(e, 'INVALID_ARGUMENT'))
    await assert.rejects(
      session.updateSource({ id: 'Card.tsx', version: 1, text: "<p class='color:red]'>" }),
      (e) => code(e, 'COMPILE_ERROR') && e.details.source.sourceId === 'Card.tsx',
    )
    await assert.rejects(session.build(), (e) => code(e, 'COMPILE_ERROR'))
    assert.equal(
      (await session.updateSource({ id: 'Card.tsx', version: 2, text: '"width:3px"' })).css,
      '.width\\:3px{width:3px}',
    )
  })
  await assert.rejects(
    sdk.createSession({ ...basic(), settings: { browserslist: 'this-browser-does-not-exist' } }),
    (e) => code(e, 'INVALID_SETTINGS') && e.inputState === 'unchanged',
  )
})

test('settings areas and clauses name spells in compile and session', async () => {
  const names = { areas: { tablet: '(width>=900px)' }, clauses: { dark: '[data-theme=dark]_&' } }
  const input = { ...basic('"tablet__gap:8px {$dark}color:white"'), settings: names }
  const compiled = (await sdk.compile(input)).css
  assert.match(compiled, /@media \(width>=900px\)\{\.tablet__gap\\:8px\{gap:8px\}\}/)
  assert.match(compiled, /\[data-theme=dark\] \.\\\{\\\$dark\\\}color\\:white\{color:#fff\}/)
  await withSession(input, async (session) => {
    assert.equal((await session.build()).css, compiled)
    const unknown = session.updateSource({ id: 'Card.tsx', version: 1, text: '<p class="{$nope}color:red">' })
    await assert.rejects(unknown, (e) => code(e, 'COMPILE_ERROR') && /Unknown clause name '\$nope'/.test(e.message))
    const renamed = await session.replaceSettings({ clauses: { nope: '[data-theme=dark]_&' } })
    assert.match(renamed.css, /\[data-theme=dark\] \.\\\{\\\$nope\\\}color\\:red\{color:red\}/)
  })
  await assert.rejects(sdk.compile({ ...input, settings: { areas: { tablet: 1 } } }), (e) =>
    code(e, 'INVALID_ARGUMENT'),
  )
})

test('settings tokens is the token mode; a wrong mode is an engine error with the key', async () => {
  const input = (tokens) => ({ ...basic('<p class="color:#1d4ed8">'), settings: { tokens } })
  await assert.rejects(
    sdk.compile(input('error')),
    (e) => code(e, 'COMPILE_ERROR') && /Color #1d4ed8 in 'color:#1d4ed8' is not a token\./.test(e.message),
  )
  const literal = '.color\\:\\#1d4ed8{color:#1d4ed8}'
  for (const tokens of ['warn', 'off', null, undefined, { level: 'error', except: ['color'] }]) {
    assert.equal((await sdk.compile(input(tokens))).css, literal)
  }
  await assert.rejects(
    sdk.compile(input('strict')),
    (e) => code(e, 'INVALID_SETTINGS') && /Config key "tokens": 'strict' is not a level/.test(e.message),
  )
  await assert.rejects(
    sdk.compile(input({ level: 'warn', also: ['colr'] })),
    (e) => code(e, 'INVALID_SETTINGS') && /Config key "tokens\.also": 'colr'/.test(e.message),
  )
  await assert.rejects(sdk.compile(input({ level: 'warn', only: [] })), (e) => code(e, 'INVALID_ARGUMENT'))
  await assert.rejects(sdk.compile(input(1)), (e) => code(e, 'INVALID_ARGUMENT'))
  await withSession(input('warn'), async (session) => {
    assert.equal((await session.build()).css, literal)
    await assert.rejects(
      session.replaceSettings({ tokens: 'nope' }),
      (e) => code(e, 'INVALID_SETTINGS') && e.inputState === 'unchanged' && /Config key "tokens"/.test(e.message),
    )
    assert.equal((await session.build()).css, literal)
    await assert.rejects(session.replaceSettings({ tokens: 'error' }), (e) => code(e, 'COMPILE_ERROR'))
  })
})

test('settings tokenStyles declare the tokens $name', async () => {
  const tokenStyles = [':root{--space-2:8px;--brand:#5759ff}']
  const text = '<p class="padding:$space-2 color:g-rgba($brand_0.5)">'
  const css = (await sdk.compile({ ...basic(text), settings: { tokenStyles } })).css
  assert.equal(css, '.padding\\:\\$space-2{padding:var(--space-2)}.color\\:g-rgba\\(\\$brand_0\\.5\\){color:#5759ff80}')
  await assert.rejects(
    sdk.compile(basic('<p class="padding:$space-2">')),
    (e) => code(e, 'COMPILE_ERROR') && /Unknown variable '\$space-2'/.test(e.message),
  )
  await assert.rejects(
    sdk.compile({ ...basic(text), settings: { variables: { 'space-2': '4px' }, tokenStyles } }),
    (e) => code(e, 'INVALID_SETTINGS') && /Token 'space-2' is set in two places/.test(e.message),
  )
  await withSession({ ...basic('<p class="padding:$space-2">'), settings: { tokenStyles } }, async (session) => {
    const declared = '.padding\\:\\$space-2{padding:var(--space-2)}'
    assert.equal((await session.build()).css, declared)
    await assert.rejects(session.replaceSettings({}), (e) => code(e, 'COMPILE_ERROR'))
    assert.equal((await session.replaceSettings({ tokenStyles: [':root{--space-2:4px}'] })).css, declared)
  })
  await assert.rejects(sdk.compile({ ...basic(text), settings: { tokenStyles: [1] } }), (e) =>
    code(e, 'INVALID_ARGUMENT'),
  )
})

test('failed new slot, another source, recovery preserve actual ledger', async () => {
  await withSession(basic(), async (session) => {
    await assert.rejects(
      session.updateSource({ id: 'bad', version: 0, text: 'width:' + '1'.repeat(65535) }),
      (e) => code(e, 'RESOURCE_LIMIT') && e.details.resource === 'token bytes',
    )
    await assert.rejects(session.updateSource({ id: 'second', version: 0, text: '"height:3px"' }), (e) =>
      code(e, 'RESOURCE_LIMIT'),
    )
    const repaired = await session.updateSource({ id: 'bad', version: 1, text: '"color:red"' })
    // Spells with equal coverage sort by spelling regardless of source order.
    assert.equal(repaired.css, '.color\\:red{color:red}.height\\:3px{height:3px}.width\\:2px{width:2px}')
    const next = await session.updateSource({ id: 'third', version: 0, text: '"display:block"' })
    assert.equal(
      next.css,
      '.color\\:red{color:red}.display\\:block{display:block}.height\\:3px{height:3px}.width\\:2px{width:2px}',
    )
  })
})

test('caller mutations after return do not affect native snapshot', async () => {
  const input = { ...basic('"card:$wide"'), settings: theme('2px') }
  const pending = sdk.createSession(input)
  input.sources[0].text = '"width:999px"'
  input.settings.variables.wide = '999px'
  input.settings.scrolls.card.spells[0] = 'height:$'
  const session = await pending
  try {
    assert.equal((await session.build()).css, '.card\\:\\$wide{width:2px}')
    const update = { id: 'Card.tsx', version: 1, text: '"width:3px"' }
    const result = session.updateSource(update)
    update.text = '"width:999px"'
    assert.equal((await result).css, '.width\\:3px{width:3px}')
  } finally {
    await session.close()
  }
})

test('overlap refusal, pre-cancel version reuse, idempotent close', async () => {
  const session = await sdk.createSession(basic())
  try {
    const abort = new AbortController()
    abort.abort()
    await assert.rejects(
      session.updateSource({ id: 'Card.tsx', version: 1, text: '"width:999px"' }, { signal: abort.signal }),
      (e) => code(e, 'CANCELLED') && e.inputState === 'unchanged',
    )
    const pending = session.updateSource({ id: 'Card.tsx', version: 1, text: '"width:3px"' })
    await assert.rejects(session.build(), (e) => code(e, 'SERVER_BUSY') && e.details.scope === 'session')
    assert.equal((await pending).css, '.width\\:3px{width:3px}')
    const close = session.close()
    assert.equal(session.close(), close)
    await assert.rejects(session.build(), (e) => code(e, 'SESSION_CLOSED'))
    await close
  } finally {
    await session.close()
  }
})

test('independent owners and fifth-root failure', async () => {
  const sessions = []
  try {
    for (const wide of ['2px', '20px', '30px', '40px'])
      sessions.push(await sdk.createSession({ ...basic('"card:$wide"'), settings: theme(wide) }))
    await assert.rejects(sdk.createSession(basic()), (e) => code(e, 'SERVER_BUSY') && e.details.scope === 'process')
    const results = await Promise.all(
      sessions.slice(0, 2).map((session, index) => session.replaceSettings(theme(index ? '21px' : '3px'))),
    )
    assert.equal(results[0].css, '.card\\:\\$wide{width:3px}')
    assert.equal(results[1].css, '.card\\:\\$wide{width:21px}')
  } finally {
    await Promise.all(sessions.map((session) => session.close()))
  }
  assert.equal((await sdk.compile(basic())).css, '.width\\:2px{width:2px}')
})

test('UTF-8 source spans, non-BMP/NUL text and strict DTO failures', async () => {
  const prefix = "😺\n\0 <p class='"
  const malformed = prefix + "color:red]'>"
  await assert.rejects(sdk.compile(basic(malformed)), (e) => {
    assert.ok(code(e, 'COMPILE_ERROR'))
    assert.equal(e.details.source.sourceId, 'Card.tsx')
    assert.deepEqual(e.details.source.span, {
      encoding: 'utf8',
      offset: Buffer.byteLength(prefix),
      length: Buffer.byteLength('color:red]'),
    })
    return true
  })
  assert.equal((await sdk.compile(basic('😺\0 "width:2px"'))).css, '.width\\:2px{width:2px}')
  for (const input of [
    null,
    { ...basic(), inputPaths: ['secret'] },
    { ...basic(), sources: [basic().sources[0], basic().sources[0]] },
    basic('\ud800'),
    { ...basic(), sources: sparseSources(2) },
  ]) {
    await assert.rejects(sdk.compile(input), (e) => code(e, 'INVALID_ARGUMENT'))
  }
  await withSession(basic(), async (session) => {
    for (const version of [-1, 0.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1])
      await assert.rejects(session.removeSource({ id: 'Card.tsx', version }), (e) => code(e, 'INVALID_ARGUMENT'))
    await assert.rejects(session.build({ signal: {} }), (e) => code(e, 'INVALID_ARGUMENT'))
    await assert.rejects(session.removeSource({ id: 'unknown', version: 1 }), (e) => code(e, 'INVALID_ARGUMENT'))
    await assert.rejects(sdk.Session.prototype.build.call({}), (e) => code(e, 'INVALID_ARGUMENT'))
  })
})

test('no native resource/ticket/cleanup leaks after explicit lifecycle', () => {
  const stats = native.nativeStats()
  assert.equal(stats.resources, 0)
  assert.equal(stats.tasks, 0)
  assert.equal(stats.cleanups, 0)
  assert.equal(stats.faults, 0)
})

test('source and retained-slot preflight caps reject without consuming resources', async () => {
  await assert.rejects(
    sdk.compile(basic(' '.repeat(64 * 1024 * 1024 + 1))),
    (e) => code(e, 'RESOURCE_LIMIT') && e.details.resource === 'source bytes' && e.details.limit === 64 * 1024 * 1024,
  )
  await assert.rejects(
    sdk.createSession({ name: 'over', sources: sparseSources(10001) }),
    (e) => code(e, 'RESOURCE_LIMIT') && e.details.resource === 'memory document slots',
  )
  assert.equal(native.nativeStats().resources, 0)
  assert.equal(native.nativeStats().tasks, 0)
})

test('listener errors release the native reservation and preserve the first failure', async () => {
  await withSession(basic(), async (session) => {
    const { signal } = new AbortController()
    signal.addEventListener = () => {
      throw new Error('listener setup failed')
    }
    signal.removeEventListener = () => {
      throw new Error('listener cleanup failed')
    }
    await assert.rejects(
      session.build({ signal }),
      (e) => code(e, 'INTERNAL_ERROR') && e.message === 'listener setup failed',
    )
    assert.equal(native.nativeStats().tasks, 0)
    assert.match((await session.build()).css, /width:2px/)
  })
})
