'use strict'
const fs = require('node:fs')
const path = require('node:path')
const { setTimeout: delay } = require('node:timers/promises')
const validate = require('./validation.cjs')
const sourceBytes = require('./source-bytes.cjs')
const key = Symbol('engine factory')
const handles = new WeakMap()
let loaded
class EngineError extends Error {
  constructor(token, failure) {
    if (token !== key) throw new TypeError('EngineError is created by the SDK')
    super(failure.message)
    this.name = 'GrimoireEngineError'
    const { inputState, sourceId, offset, length, ...fields } = failure
    this.inputState = inputState
    this.details = Object.fromEntries(Object.entries(fields).filter(([, value]) => value != null))
    if (sourceId !== undefined && sourceId !== null) {
      this.details.source = { sourceId }
      if (offset != null && length != null) this.details.source.span = { encoding: 'utf8', offset, length }
    }
  }
}
function error(code, message, inputState = 'unchanged', fields = {}) {
  return new EngineError(key, { code, message, inputState, ...fields })
}
function fromError(cause, state = 'unchanged') {
  if (cause instanceof EngineError) return cause
  if (cause?.sdkArgument) return error('INVALID_ARGUMENT', cause.message, 'unchanged', { field: cause.sdkArgument })
  if (cause?.sdkResource) return error('RESOURCE_LIMIT', cause.message, 'unchanged', cause.sdkResource)
  if (typeof cause?.message === 'string' && cause.message.startsWith('GCSS_SDK:')) {
    try {
      return new EngineError(key, JSON.parse(cause.message.slice(9)))
    } catch {
      /* malformed private transport is an invariant failure */
    }
  }
  return error('INTERNAL_ERROR', cause?.message || String(cause), state)
}
function binding() {
  if (loaded) return loaded
  if (Number(process.versions.node.split('.')[0]) !== 24)
    throw error('INCOMPATIBLE_ENGINE', 'The SDK requires Node.js 24')
  let expected
  try {
    expected = JSON.parse(fs.readFileSync(path.join(__dirname, '../engine-info.json'), 'utf8'))
  } catch {
    throw error('INCOMPATIBLE_ENGINE', 'Missing SDK build metadata')
  }
  const native = require('../index.js')
  if (typeof native.engineInfo !== 'function' || typeof native.NativeSession !== 'function')
    throw error('INCOMPATIBLE_ENGINE', 'Native addon lacks the engine contract')
  const actual = native.engineInfo()
  expected = expected.targets?.[actual.target]
  if (!expected) throw error('INCOMPATIBLE_ENGINE', 'Native target is absent from SDK build metadata')
  for (const field of ['sdkContract', 'sdkVersion', 'engineVersion', 'engineSourceHash', 'bindingBuildId', 'target']) {
    if (actual[field] !== expected[field]) throw error('INCOMPATIBLE_ENGINE', 'Native metadata mismatch: ' + field)
  }
  if (actual.sdkContract !== 1) throw error('INCOMPATIBLE_ENGINE', 'Unsupported engine contract')
  loaded = { native, info: actual }
  return loaded
}
function get(session) {
  const owner = handles.get(session)
  if (!owner) throw error('INVALID_ARGUMENT', 'Invalid session receiver', 'unchanged', { field: 'session' })
  return owner
}
function publicResult(output) {
  return {
    name: output.name,
    css: output.css,
    snapshotId: output.snapshotId,
    configGeneration: output.configGeneration,
    changed: output.changed,
    diagnostics: output.diagnostics.map((d) =>
      d.code === 'stale_documents' ? { code: d.code, count: d.count } : { code: d.code, message: d.message },
    ),
  }
}
async function perform(owner, buildInput, options, creating = false) {
  if (owner.state === 'closing' || owner.state === 'closed')
    throw error('SESSION_CLOSED', 'Session is closing or closed', 'closed')
  if (owner.active)
    throw error('SERVER_BUSY', 'Session already has an active request', 'unchanged', { scope: 'session' })
  let signal
  let ticket
  let listener
  let output
  let failure
  try {
    signal = validate.options(options)
    if (signal?.aborted) throw error('CANCELLED', 'Request cancelled before dispatch')
    ticket = owner.native.reserve(creating)
    owner.ticket = ticket
    const input = buildInput() // Containers snapshotted synchronously, before the public call returns.
    listener = () => ticket.cancel()
    if (signal) {
      signal.addEventListener('abort', listener, { once: true })
      if (signal.aborted) ticket.cancel()
    }
    const checkpoint = () => {
      if (signal?.aborted || owner.state === 'closing' || owner.state === 'closed') {
        ticket.cancel()
        throw error('CANCELLED', 'Request cancelled before native dispatch')
      }
    }
    // A queued request waits for earlier cleanup and a task slot, then checks its state once.
    if (ticket.waiting()) {
      await ticket.admission()
      checkpoint()
    }
    if (input.kind === 'init' || input.kind === 'update') {
      await sourceBytes.check(input, checkpoint)
      checkpoint()
    }
    const result = await ticket.execute(input)
    if (result.error) {
      if (result.error.inputState === 'closed') owner.state = 'closed'
      throw new EngineError(key, result.error)
    }
    output = publicResult(result.output)
  } catch (cause) {
    failure = fromError(cause, creating ? 'unchanged' : 'may-be-dirty')
  } finally {
    // A caller can override AbortSignal methods. Always release the native reservation.
    owner.ticket = undefined
    if (signal && listener) {
      try {
        signal.removeEventListener('abort', listener)
      } catch (cause) {
        failure ??= fromError(cause, 'may-be-dirty')
      }
    }
    if (ticket) {
      try {
        ticket.release()
      } catch (cause) {
        const cleanup = fromError(cause, 'closed')
        if (failure) cleanup.cause = failure
        failure = cleanup
      }
    }
  }
  if (failure) throw failure
  return output
}
function dispatch(session, buildInput, options) {
  let owner
  try {
    owner = get(session)
  } catch (cause) {
    return Promise.reject(fromError(cause))
  }
  if (owner.active)
    return Promise.reject(
      error(
        owner.state === 'closing' ? 'SESSION_CLOSED' : 'SERVER_BUSY',
        'Session is unavailable',
        owner.state === 'closing' ? 'closed' : 'unchanged',
        owner.state === 'closing' ? {} : { scope: 'session' },
      ),
    )
  const request = perform(owner, buildInput, options)
  // perform has synchronously reserved/snapshotted before its first await.
  const active = request.finally(() => {
    if (owner.active === active) owner.active = undefined
  })
  owner.active = active
  return active
}
class Session {
  constructor(token, owner) {
    if (token !== key) throw new TypeError('Use createSession')
    handles.set(this, owner)
  }
  build(options) {
    return dispatch(this, () => ({ kind: 'build' }), options)
  }
  updateSource(change, options) {
    return dispatch(this, () => validate.change(change, 'update'), options)
  }
  removeSource(change, options) {
    return dispatch(this, () => validate.change(change, 'remove'), options)
  }
  replaceSettings(settings, options) {
    return dispatch(this, () => ({ kind: 'settings', settings: validate.settings(settings) }), options)
  }
  close() {
    let owner
    try {
      owner = get(this)
    } catch (cause) {
      return Promise.reject(fromError(cause))
    }
    if (owner.closePromise) return owner.closePromise
    owner.state = 'closing'
    owner.native.requestClose()
    owner.closePromise = (async () => {
      if (owner.active) {
        try {
          await owner.active
        } catch {
          /* close waits cleanup regardless of active result */
        }
      }
      while (owner.native.closeStatus() === 0) await delay(1)
      if (owner.native.closeStatus() === 2) throw error('INTERNAL_ERROR', 'Native cleanup invariant failed', 'closed')
      owner.state = 'closed'
    })()
    return owner.closePromise
  }
}
async function openSession(input, options) {
  let owner
  try {
    const { native } = binding()
    owner = {
      native: new native.NativeSession(),
      state: 'creating',
      active: undefined,
      ticket: undefined,
      closePromise: undefined,
    }
    const request = perform(owner, () => validate.project(input), options, true)
    owner.active = request
    let output
    try {
      output = await request
    } finally {
      owner.active = undefined
    }
    owner.state = 'idle'
    return { session: new Session(key, owner), output }
  } catch (cause) {
    if (owner) {
      const session = new Session(key, owner)
      await session.close()
    }
    throw fromError(cause)
  }
}
async function createSession(input, options) {
  return (await openSession(input, options)).session
}
async function compile(input, options) {
  const { session, output } = await openSession(input, options)
  try {
    const { name, css, diagnostics } = output
    return { name, css, diagnostics }
  } finally {
    await session.close()
  }
}
async function getEngineInfo() {
  try {
    return { ...binding().info }
  } catch (cause) {
    throw fromError(cause)
  }
}
module.exports = {
  compile,
  createSession,
  getEngineInfo,
  Session,
  EngineError,
  isEngineError: (value) => value instanceof EngineError,
}
