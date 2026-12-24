# Morrow Studio — Grimoire as a CSS engine

A working local editor for ten coworking locations. Change the brand, atmosphere,
layout, spacing, corners and available rooms. Each edit generates a new document
and compiles its CSS in memory; the iframe stays on the same document. Invalid
colors preserve the last valid preview. Each location retains its own settings.

The same renderer prepares a small monorepository for each stack:

```text
.output/grimoire/                    .output/tailwind/
  grimoire/config/grimoire.config.json
  apps/site-0/index.html               apps/site-0/index.html
  apps/site-0/site.css                 apps/site-0/site.css
  … site-1 through site-9              … site-1 through site-9
  packages/design/base.css            packages/design/base.css
```

The site data/renderer are shared, as in an SSG. These are ten CSS projects,
not ten package-manager installations. Their brands, spacing, corners and room
counts differ. Critical styles cover the header, hero and CTA; both versions
keep this first screen styled when every external CSS request is blocked.

## Run

From the repository root, with Rust 1.100.1 and Node.js 24.19.0:

```sh
cargo build --release --locked --bin grimoire_css
cargo build --release --locked --manifest-path examples/studio/engine/Cargo.toml
cd examples/studio
npm ci --ignore-scripts --no-audit --no-fund
npm run build
npm start
```

Open `http://127.0.0.1:8872/`. The engine selector runs the same product scenario
with Grimoire or Tailwind. “Open built site” opens that location's static build;
live changes deliberately stay in the preview. Stop the local server with Ctrl-C.
No hosting or external service is required. Build artifacts are ignored.

## What does the work?

| Responsibility | Grimoire | Tailwind 4.3.3 counterpart |
| --- | --- | --- |
| Ten CSS projects | One native file-build config and CLI invocation | Application loop over compiler instances |
| Shared CSS and critical delivery | Native `shared` / `critical`, inlining and candidate partition | Application selects candidates, compiles subsets, writes shared CSS and inserts style blocks |
| Live UI compilation | One public `BuildSession` with ten documents/projects | Public `compile` / `build`, compiler per project |
| Removed rules | Document replacement in the session | Adapter recreates compiler when candidate set shrinks; native `build` accumulates candidates |
| Parse a new brand, derive complementary accent | Public `color::Color` module | Added Culori 4.0.2 dependency |
| Surface, card, border, translucent shadow | `g-mix`, `g-rgba` in grouped spells | Application palette arithmetic and arbitrary-property utilities |
| Fluid heading | `mfs` | Authored clamp/calc arbitrary value |
| Form, markup, HTTP, preview updates, foreground contrast policy | Shared app responsibilities; Grimoire uses a Rust JSONL bridge | Shared app responsibilities |

The Node host exchanges one JSON object per line with the Rust application.
The application calls the public Grimoire API. The Tailwind example calls
its JavaScript compiler directly. Both use the same reset and editor shell.

The renderer selects the critical styles explicitly. The application
chooses a foreground color using the color channels returned by each
library. For compilation in a Web Worker, see the
[browser edition](../browser-editor/README.md).

## Validation and reproduction

From this directory, point PLAYWRIGHT at the installed playwright-core 1.64.1
`index.mjs` and CHROME at native Chrome. EVIDENCE must be outside the source tree.
The scripts start and stop their own ephemeral local servers:

```sh
PLAYWRIGHT=/absolute/path/to/playwright-core/index.mjs \
CHROME='/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' \
EVIDENCE=/absolute/path/to/new-evidence-run node check.mjs

PLAYWRIGHT=/absolute/path/to/playwright-core/index.mjs \
EVIDENCE=/absolute/path/to/new-visual-run node visual.mjs
```

The checker retains every API response, all latency samples, receipts and
screenshots. It verifies ten distinct outputs, repeat-build identity, actual
blocked-CSS delivery and negative controls, independently calculated color
channels, contrast, isolation of the other nine projects, current rule removal,
invalid input, latest queued changes, no iframe navigation and no file writes.
`visual.mjs` checks saved location settings and a 390 px preview/editor.
