# Node SDK example

A server that uses the in-memory API of the [Node SDK](../../sdk/node/README.md).
Two fixed projects share source IDs and Scroll names while keeping their styles and
themes independent. It runs with Node.js 24 on the platforms of the SDK: macOS (arm64
and x64), Linux (arm64 and x64, glibc) and Windows x64. It is not published to npm.

The example uses the built-in Node HTTP server and no runtime framework. Its development
dependencies are TypeScript 7.0.2 and the Node 24.19.5 types.

## Setup

The example uses the SDK packages built from this checkout, not packages from npm. Build
them for your machine with Rust 1.100.1:

```sh
cd sdk/node
npm ci
npm run build
npm run assemble
```

Then install and start the example:

```sh
cd ../../examples/node-sdk
npm run setup
npm run check
npm test
npm start
```

`npm run setup` installs the locked development dependencies, then packs the SDK package
and the native package of your machine and installs them into `node_modules`. The two SDK
packages are not in `package.json` or in the lock file, so run `npm run setup` again after
each new SDK build and after `npm install` or `npm ci`. In your own project, run
`npm i @persevie/grimoire-css-sdk` instead.

## Use

Open http://127.0.0.1:4173 after npm start. Edit a Spell class list, apply it,
change the theme, delete/restore a source or close/reopen its session. Northstar
and Fieldnotes keep independent styles. **Try an error** preserves the last accepted
preview and exposes the structured diagnostic; **Restore source** recovers. The
preview uses a fixed dashboard DOM with synthetic data, not executable user HTML.
The Export report button is illustrative.

## HTTP API

The server exposes `GET /api/projects`, `GET /api/projects/:id`, text/plain
`PUT /api/projects/:id/sources/:source`, `DELETE` at the same path, `POST` to
`.../sources/:source/restore`, `.../theme/daylight`, `.../theme/midnight`, and
`.../cancel`, `.../close`, `.../open`. Only northstar/fieldnotes and the five fixed
source IDs are available. Requests use the displayed 127.0.0.1 origin.

A failed engine mutation keeps the last accepted CSS. Correct its affected source
with a higher allocated version, or close/reopen explicitly; unrelated changes do
not silently accept a dirty draft. Theme changes send full settings including the
Scroll definitions. Source text is data; the preview never executes it as HTML/JS.
No Grimoire project config or CSS output file is required.
