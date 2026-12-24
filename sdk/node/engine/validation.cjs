'use strict'
// Snapshot DTO containers; source strings are immutable and are not concatenated.
const MiB = 1024 * 1024
const SOURCE_BYTES = 64 * MiB
const CAPTURE_BYTES = 256 * MiB
function fail(field, message) {
  const error = new Error(message)
  error.sdkArgument = field
  throw error
}
function resource(name, limit) {
  const error = new Error(name + ' exceeds ' + limit)
  error.sdkResource = { resource: name, limit }
  throw error
}
function text(value, field, nonempty = false, checkUnicode = true) {
  if (typeof value !== 'string' || (checkUnicode && !value.isWellFormed()) || (nonempty && !value.length))
    fail(field, 'Expected a well-formed ' + (nonempty ? 'nonempty ' : '') + 'string')
  return value
}
function record(value, allowed, field) {
  if (value === null || typeof value !== 'object' || ![Object.prototype, null].includes(Object.getPrototypeOf(value)))
    fail(field, 'Expected a plain DTO')
  const descriptors = Object.getOwnPropertyDescriptors(value)
  for (const key of Reflect.ownKeys(descriptors)) {
    if (typeof key !== 'string' || !Object.hasOwn(descriptors[key], 'value') || (allowed && !allowed.includes(key)))
      fail(field, 'Unknown field or accessor')
  }
  return descriptors
}
function value(descriptors, key) {
  return descriptors[key]?.value
}
function list(input, field, map, max = 100000) {
  if (!Array.isArray(input) || Object.getPrototypeOf(input) !== Array.prototype) fail(field, 'Expected a plain array')
  if (input.length > max) resource(field, max)
  const keys = Reflect.ownKeys(input)
  if (keys.length !== input.length + 1) fail(field, 'Expected a dense data array')
  const result = []
  result.length = input.length
  for (let index = 0; index < input.length; index++) {
    const descriptor = Object.getOwnPropertyDescriptor(input, String(index))
    if (!descriptor || !Object.hasOwn(descriptor, 'value')) fail(field, 'Expected array data elements')
    result[index] = map(descriptor.value)
  }
  return result
}
function stringMap(input, field) {
  if (input === undefined) return Object.create(null)
  const descriptors = record(input, null, field)
  return Object.fromEntries(
    Object.keys(descriptors).map((key) => [text(key, field, true), text(value(descriptors, key), field + '.' + key)]),
  )
}
function settings(input) {
  const d = record(
    input,
    ['variables', 'scrolls', 'customAnimations', 'browserslist', 'areas', 'clauses', 'tokens', 'tokenStyles'],
    'settings',
  )
  const variables = Object.entries(stringMap(value(d, 'variables'), 'variables')).map(([name, value]) => ({
    name,
    value,
  }))
  const scrolls = Object.create(null)
  const rawScrolls = value(d, 'scrolls')
  if (rawScrolls !== undefined) {
    const definitions = record(rawScrolls, null, 'scrolls')
    if (Object.keys(definitions).length > 4096) resource('scroll definitions', 4096)
    let spells = 0
    for (const name of Object.keys(definitions)) {
      text(name, 'scroll name', true)
      const def = record(value(definitions, name), ['spells', 'spellsByArgs'], 'scroll')
      const rawBody = value(def, 'spells')
      if (!Array.isArray(rawBody)) fail('scroll.spells', 'Expected an array')
      if (spells + rawBody.length > 100000) resource('scroll spells', 100000)
      const body = list(rawBody, 'scroll.spells', (item) => text(item, 'scroll spell'))
      spells += body.length
      const byArgs = value(def, 'spellsByArgs')
      const overloads = Object.create(null)
      if (byArgs !== undefined) {
        const args = record(byArgs, null, 'spellsByArgs')
        for (const arity of Object.keys(args)) {
          const rawOverload = value(args, arity)
          if (!Array.isArray(rawOverload)) fail('spellsByArgs', 'Expected an array')
          if (spells + rawOverload.length > 100000) resource('scroll spells', 100000)
          overloads[arity] = list(rawOverload, 'spellsByArgs', (item) => text(item, 'scroll spell'))
          spells += overloads[arity].length
        }
      }
      if (spells > 100000) resource('scroll spells', 100000)
      scrolls[name] = { spells: body, spellsByArgs: overloads }
    }
  }
  const query = value(d, 'browserslist')
  if (query !== undefined && query !== null) text(query, 'browserslist')
  return {
    variables,
    scrolls,
    customAnimations: stringMap(value(d, 'customAnimations'), 'customAnimations'),
    browserslist: query ?? undefined,
    areas: stringMap(value(d, 'areas'), 'areas'),
    clauses: stringMap(value(d, 'clauses'), 'clauses'),
    tokens: tokenPolicy(value(d, 'tokens')),
    tokenStyles: tokenStyles(value(d, 'tokenStyles')),
  }
}
function strings(input, field) {
  return input === undefined ? [] : list(input, field, (item) => text(item, field))
}
// The level is checked by the engine, so that an unknown level is its error with the key name.
function tokenPolicy(input) {
  if (input === undefined || input === null) return undefined
  if (typeof input === 'string') return { level: input, also: [], except: [] }
  const d = record(input, ['level', 'also', 'except'], 'tokens')
  return {
    level: text(value(d, 'level'), 'tokens.level'),
    also: strings(value(d, 'also'), 'tokens.also'),
    except: strings(value(d, 'except'), 'tokens.except'),
  }
}
function tokenStyles(input) {
  if (input === undefined) return []
  return list(input, 'tokenStyles', (css) => {
    text(css, 'tokenStyles')
    if (Buffer.byteLength(css, 'utf8') > SOURCE_BYTES) resource('source bytes', SOURCE_BYTES)
    return css
  })
}
// Source text is checked for well-formed Unicode and byte limits by source-bytes.cjs,
// in slices that yield to the event loop.
function project(input) {
  const d = record(input, ['name', 'sources', 'settings'], 'input')
  const name = text(value(d, 'name'), 'name', true)
  const rawSources = value(d, 'sources')
  if (!Array.isArray(rawSources)) fail('sources', 'Expected an array')
  if (rawSources.length > 10000) resource('memory document slots', 10000)
  const seen = new Set()
  const sources = list(
    rawSources,
    'sources',
    (source) => {
      const row = record(source, ['id', 'text'], 'source')
      const id = text(value(row, 'id'), 'id', true)
      if (seen.has(id)) fail('id', 'Duplicate source ID')
      seen.add(id)
      return { id, text: text(value(row, 'text'), 'text', false, false) }
    },
    10000,
  )
  const rawSettings = value(d, 'settings')
  return { kind: 'init', name, sources, settings: settings(rawSettings === undefined ? {} : rawSettings) }
}
function change(input, kind) {
  const d = record(input, kind === 'update' ? ['id', 'version', 'text'] : ['id', 'version'], 'change')
  const version = value(d, 'version')
  if (!Number.isSafeInteger(version) || version < 0) fail('version', 'Expected a nonnegative safe integer')
  const result = { kind, id: text(value(d, 'id'), 'id', true), version }
  if (kind === 'update') result.text = text(value(d, 'text'), 'text', false, false)
  return result
}
function options(input) {
  if (input === undefined) return undefined
  const d = record(input, ['signal'], 'options')
  const signal = value(d, 'signal')
  if (signal !== undefined && !(signal instanceof AbortSignal)) fail('signal', 'Expected AbortSignal')
  return signal
}
module.exports = {
  project,
  settings,
  change,
  options,
  resource,
  fail,
  SOURCE_BYTES,
  CAPTURE_BYTES,
}
