# Morrow Studio — browser edition

Edit ten coworking sites in the browser. A Web Worker builds the CSS and
brand palette. Each Grimoire editor keeps a Rust `BuildSession` in
WebAssembly. Editing replaces its document. Changing browser targets
recreates the compiler. The worker also exposes one-shot compilation and
theme generation.

The Tailwind editor uses the public ESM compiler, Culori for the palette,
Lightning CSS for optimization, and Browserslist for browser queries.
Both editors can process new values and queries offline after the initial
download. Invalid queries leave the last valid preview in place.

## Build and run

Run these commands from the repository root with Rust 1.100.1.

```sh
rustup target add wasm32-unknown-unknown --toolchain 1.100.1
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cd examples/browser-editor
npm ci --ignore-scripts --no-audit --no-fund
WASM_OPT=/absolute/path/to/binaryen-133/bin/wasm-opt npm run build
npm start
```

Open `http://127.0.0.1:8873/`. Use `?engine=tailwind` to start with Tailwind.
Set `WASM_BINDGEN` to the executable path if you installed it outside
`PATH`. Use [Binaryen 133](https://github.com/WebAssembly/binaryen/releases/tag/version_133).
The build checks both tool versions and applies `wasm-opt -O3` to both
modules. It removes debug and producer metadata. The browser uses Web
Crypto through the `getrandom` crate's `wasm_js` backend.

Serve the contents of `.output` as static files. All compilation runs
in the browser. The local server only delivers the files.

## Files and costs

- `engine/src/lib.rs`: retained `Compiler`, one-shot CSS compilation and brand data.
- `worker.mjs`: validated product state, shared renderer and actual engine call.
- `editor.mjs`: UI, latest-input queue, errors and preview updates.
- `tailwind-theme.mjs`: Culori-based counterpart palette.
- `tailwind-processing.mjs`: official optimizer and browser query resolver.
- `browserslist-env.cjs`: country/feature hooks backed by the full Caniuse datasets.
- `pipeline.mjs`: shared explicit browser-target default.
- `build.mjs`: builds WASM, copies Tailwind ESM, bundles the query data/adapter.
- `../studio/model.mjs`, `editor.css`, `index.html`: shared product source.
- `.output`: static editor, lazy compiler resources, JS glue and full WASM.

The browser downloads the compiler as well as the editor. Include the
optimizer, browser data, JavaScript and WebAssembly when estimating the
download size. In the [recorded measurements](../../docs/public/grimoire-css-overview.md#complete-browser-css-pipelines),
the editor and selected engine together used 1,675,894 compressed bytes
for Grimoire and 4,184,264 for Tailwind. Rebuild and measure the current
assets before using those figures for a deployment budget.

## Verify

```sh
PLAYWRIGHT=/absolute/path/to/playwright-core/index.mjs \
CHROME='/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' \
EVIDENCE=/absolute/new/evidence/path npm run check
PLAYWRIGHT=/absolute/path/to/playwright-core/index.mjs \
CHROME='/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' \
EVIDENCE=/absolute/new/processing-evidence/path npm run check:processing
```

The check loads each selected engine, disables networking, changes layout,
spacing, radius, room count and HSL brand in both appearances, verifies computed
colors, rejects invalid input without erasing the preview, checks latest input,
mobile overflow, no iframe navigation and unchanged files. All observed resource
URLs and SHA-256 payloads are recorded.
