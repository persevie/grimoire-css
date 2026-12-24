# In-memory engine API

`@persevie/grimoire-css-sdk/engine` compiles sources held in memory with
Grimoire CSS 2.0.0. It exports `compile`, `createSession`, `getEngineInfo`,
`EngineError` and `isEngineError`, and requires Node.js 24. Install and disk
builds are described in the [SDK guide](../README.md).

```ts
import { createSession, isEngineError } from '@persevie/grimoire-css-sdk/engine'
const session = await createSession({
  name: 'preview',
  sources: [{ id: 'Card.tsx', text: 'user-select:none width:2px' }],
})
try {
  const result = await session.updateSource({
    id: 'Card.tsx',
    version: 1,
    text: 'user-select:none width:4px',
  })
  console.log(result.css)
} catch (error) {
  if (isEngineError(error)) console.error(error.details, error.inputState)
  else throw error
} finally {
  await session.close()
}
```

## Settings

- `browserslist`: omitted or null means no targets. Pass `'defaults'` explicitly
  when you want them.
- `areas` and `clauses`: the engine config keys of the same names, each an object
  of name to text. `areas: { tablet: '(width>=900px)' }` makes `tablet__gap:8px` a
  spell; `clauses: { dark: '[data-theme=dark]_&' }` makes `{$dark}color:white` a
  spell. An unknown name in a spell is an engine error.
- `tokens`: the token mode of the engine config key `tokens`: `'off'`, `'warn'`,
  `'error'` or `{ level, also, except }`; omitted or null means off. A wrong mode
  rejects with `INVALID_SETTINGS` and the engine text that names the key.
- `tokenStyles`: a list of CSS texts. Each `--name: value` declaration is the
  token `$name`, so `padding:$space-2` builds `padding:var(--space-2)`. A name in
  both `variables` and `tokenStyles` is an engine error.

`replaceSettings` replaces the entire settings object; omitted fields are reset.

## Versions and errors

Source versions are safe nonnegative integers and must strictly increase after
each admitted mutation, including a failed one. A stale change returns a
diagnostic and does not overwrite pending input. After a failure, correct the
inputs explicitly; `build` may keep rejecting while the session holds a failed
input (`inputState: 'may-be-dirty'`).

## Concurrency and limits

A session runs one request at a time; an overlapping call rejects with
`SERVER_BUSY` and scope `session`. A process holds at most four native sessions
and a bounded number of engine tasks. These limits protect the process; they do
not isolate the JS heap or tenants.

While another session's cleanup runs or all task slots are in use, a request
waits in a process-wide FIFO queue of 8 entries instead of failing. It waits only
for cleanups that started before it was queued. Its input is copied when the call
returns, and it consumes no version until admitted. Abort or close removes it
with `CANCELLED` and leaves the input unchanged. A full queue, or a fifth native
session, rejects with `SERVER_BUSY` and scope `process`: retry after a `close` or
a request settles. The queue has no timeout; pass an `AbortSignal` to stop waiting.

An `AbortSignal` requests cancellation; a result that was already committed may
still succeed. Await `close` to release the native session. It is idempotent;
garbage collection only cleans up sessions that were never closed.

## Ownership

A session handle belongs to the JS environment (main thread or worker) that
created it. Compilation and native cleanup run off the event loop; converting
the result to JS strings runs on it. Results own their JS strings, so keeping a
result after `close` does not keep native memory alive. Only the exports listed
above are the supported API; the raw native addon is not.
