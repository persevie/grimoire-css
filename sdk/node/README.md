# Grimoire CSS for Node.js

`@persevie/grimoire-css-sdk` calls the Grimoire CSS engine from Node.js code.
SDK 3.0.0 embeds Grimoire CSS 2.0.0 and requires Node.js 24. It compiles CSS
with optimization, browser targets, design tokens, color functions, animations
and incremental sessions.

```sh
npm i @persevie/grimoire-css-sdk
```

npm installs the native engine for macOS (arm64 and x64), Linux (arm64 and x64,
glibc) or Windows x64 as an optional dependency. The package loads it at import
and downloads nothing.

## Compile sources in memory

```js
import { compile, createSession } from '@persevie/grimoire-css-sdk/engine'

const project = {
  name: 'preview',
  sources: [{ id: 'Card.html', text: '<div class="width:2px color:red"></div>' }],
  settings: { browserslist: 'defaults' },
}
console.log((await compile(project)).css)

const session = await createSession(project)
try {
  const result = await session.updateSource({
    id: 'Card.html', version: 1,
    text: '<div class="width:4px color:navy"></div>',
  })
  console.log(result.css)
} finally {
  await session.close()
}
```

See the [in-memory API](engine/README.md) for settings replacement, tokens,
diagnostics, cancellation, concurrency and ownership. The
[example server](https://github.com/persevie/grimoire-css/tree/main/examples/node-sdk)
edits the sources and themes of two projects through real sessions.

## Build projects from disk

This example assumes `projects[].inputPaths` in
`grimoire/config/grimoire.config.json` lists your source files. In a new project,
call `init()` first, configure those paths (for example `["index.html"]`), then
call `build()`. Initialization creates an empty input list; it does not discover
files automatically.

```js
import { build, init } from '@persevie/grimoire-css-sdk'
await init() // creates missing configuration
const summary = await build()
console.log(summary.outputs, summary.spellUses, summary.spellWarnings)
```

Both calls accept a project root and run the engine off the Node event loop.
The SDK has no bundler plugins. For Vite, use `@persevie/vite-plugin-grimoire-css`
from the [Grimoire CSS repository](https://github.com/persevie/grimoire-css#use-it-with-a-bundler).
For webpack, Rollup and other bundlers, run `grimoire_css build --watch` next to the
bundler and import the generated CSS.

The CLI uses the same engine:

```sh
grimoire-css-sdk init
grimoire-css-sdk build
grimoire-css-sdk --version
```

Configuration lives in `grimoire/config/grimoire.config.json`.
See the [engine guide](https://github.com/persevie/grimoire-css#configure-a-project)
and [v2 migration guide](https://github.com/persevie/grimoire-css/blob/main/MIGRATION.md).
This package replaces `@persevie/grimoire-css-js`, whose last version 2.0.0 is a wrapper
without the Grimoire CSS 2 engine. The
[release notes](https://github.com/persevie/grimoire-css/blob/main/sdk/node/releases/v3.0.0.md)
list the breaking changes of SDK 3.0.0.

## Develop this package

The package lives in `sdk/node` of the
[Grimoire CSS repository](https://github.com/persevie/grimoire-css) and builds with the
engine sources of the same checkout. Use Node.js 24 and Rust 1.100.1. From `sdk/node`:

```sh
npm ci
npm run build
npm test
npm run assemble
npm run test:package -- /absolute/path/to/empty/directory
```

`npm run assemble` writes the publishable root package to `dist/`; its manifest
names the five native packages at the same version. It accepts only native binaries
built from the engine sources of this checkout. `npm run test:package` packs
`dist/` and the native package of this machine, installs them offline in a new
consumer and checks CommonJS, ES modules, TypeScript, sessions and the rejection
of mismatched native metadata.
