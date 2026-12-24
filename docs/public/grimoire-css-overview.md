# Grimoire CSS vs. Tailwind CSS

Grimoire CSS is a CSS engine written in Rust. It combines a styling language,
CSS generation and optimization, browser compatibility processing, color and
sizing functions, project configuration, diagnostics, and embedding APIs.
Use it to build static stylesheets, manage multiple projects, or compile new
styles and themes inside a live application.

Tailwind CSS provides a utility-based styling system. The comparison below
shows how both approaches serve real interfaces and what each implementation
needs to deliver the same result.

## Choose an integration

Use the Grimoire CSS **2.0.0** CLI for static builds or embed the Rust library.
In a JavaScript project, `npm i -D @persevie/grimoire-css` installs the CLI binary, and
`npx @persevie/grimoire-css build` runs it. For Vite 7 and 8,
`@persevie/vite-plugin-grimoire-css` runs the CLI before a build and after each
change in the dev server. With webpack, Rollup or another bundler, run
`grimoire_css build --watch` next to the bundler and import the CSS output.
To call the engine from Node.js code, **JavaScript SDK 3.0.0** contains that
engine and requires **Node.js 24**; its native packages also use **3.0.0**. It is
`@persevie/grimoire-css-sdk` on npm and replaces the previous wrapper
`@persevie/grimoire-css-js`. The [Node SDK guide](../../sdk/node/README.md)
covers installation, in-memory sessions and disk builds. The browser WASM example
below is a separate integration, not the Node native package.

A static website delivers the generated CSS. It does not download the engine.
A browser editor that compiles new styles downloads the engine as part of
its application. Both delivery modes are measured separately below.

## Capabilities side by side

The Tailwind column describes the implementations used in the examples.
Utilities, variants, arbitrary values, and `@utility`/`@apply` remain their
primary styling tools.

| Task | Grimoire CSS | Tailwind implementation |
| --- | --- | --- |
| Properties and selectors | CSS properties and values in spells; selector clauses and named conditions | Utilities, arbitrary values, and variants |
| Several declarations under one condition | Grouped spells share the condition and selector | Individual variants or composition through a custom utility |
| Reusable styling | Scrolls with arguments and `extends` | `@utility` and `@apply`, combined with utilities |
| Design tokens | CSS tokens and configuration variables; optional token-policy warnings or errors | Theme variables and CSS custom properties |
| Fluid sizing | Built-in `mfs` and `mrs` functions | Authored `clamp()`/`calc()` expressions |
| Derived colors and live themes | Built-in functions and the public Color module | CSS formulas in static examples; Culori and a palette adapter in the editor |
| Animation | 730 built-in animations and custom animations | Authored keyframes for the matching demonstration |
| CSS optimization and compatibility | Integrated processing | CLI processing for static builds; an added optimizer and query resolver for the browser pipeline |
| Multiple projects and shared/critical CSS | Native configuration and output management | Application code manages compiler instances, candidate partitioning, and critical insertion |
| Live in-memory compilation | One-shot API or retained BuildSession | Public `compile/build`; the adapter recreates the compiler when candidates are removed |
| Project inspection and diagnostics | `explain`, `refs`, `lint`, JSON inspection, token checks, and conflict diagnostics | Source inspection and compilation; the tested CLI does not provide the same diagnostics |
| Browser execution | Rust engine compiled to WASM | ESM compiler with the additional processing tools |

## A styling language that keeps CSS explicit

Write a property directly, or apply several declarations under one condition:

```html
<div class="padding:24px md__padding:40px">
  Content
</div>
```

```text
md__{:hover}color:navy;opacity:0.8
```

The group shares one breakpoint and selector across both properties. Named
conditions let a project define concepts such as `wide`, `selected`, and
`still` once. Scrolls provide reusable component styles: a `primary` button
can inherit `button`, which inherits `focusable`.

Fluid sizes use explicit bounds:

```text
font-size:mfs(40px_64px_360px_1280px)
padding-inline:mrs(20px_48px_360px_1280px)
```

The engine produces the formulas and media rules. CSS tokens can remain
runtime variables, while configuration values and computed functions are
resolved during compilation. A new compilation recalculates those functions.

Generated rule order is independent of class-token order. For example,
`padding:8px padding-left:24px` keeps its longhand override in either order.
The tested Tailwind equivalent also preserves its result. The build lists
spells that override another spell on the same element.

## Real workflows

**Responsive product sites.** Forma combines three pages, light/dark themes,
fluid typography, responsive grids, shared components, and reduced motion.
Brand and sizing changes propagate through tokens, scrolls, and functions.
[Explore Forma](../../examples/forma/README.md).

**A theme derived from one brand.** The booking interface derives surfaces,
selected states, hover colors, borders, and translucent shadows with `g-mix`,
`g-darken`, `g-lighten`, `g-desaturate`, and `g-rgba`. Semantic availability
colors remain separate from branding. The live editor accepts new colors
and generates both appearances; invalid input preserves the last valid preview.
[Explore the color scenario](../../examples/booking/README.md).

**Ten sites, one configuration.** Studio gives each location its own brand,
spacing, and layout while sharing design resources. Grimoire manages ten CSS
outputs and critical CSS insertion. Application code selects the initial-viewport
styles; the engine partitions and delivers them. All ten sites retained their
initial-viewport styling when external CSS was blocked.
[Explore the monorepository](../../examples/studio/README.md).

**A live editor without a compilation server.** The WASM engine compiles new
layout values and themes in a Worker. BuildSession retains engine state between
edits; changing browser targets creates a new session. Both implementations
continue working after networking is disabled. Grimoire brings generation,
color handling, and CSS processing into the same engine.
[Run the browser editor](../../examples/browser-editor/README.md).

**Feedback before opening the browser.** Use `explain` to see generated CSS,
`refs` to find consumers, and `lint` for diagnostics. In a fixed set of 20 typos,
Grimoire's CLI diagnosed 18 and Tailwind's Node CLI diagnosed 0. Unknown variables,
invalid color arguments, and conflicting properties were also checked. These
results describe the tested CLI workflows, not every possible error or IDE.

## Measured efficiency

### Native builds and static output

Forma's clean builds use new CLI processes with a warm filesystem cache.
The larger inputs repeat three page designs.

| Pages | Grimoire CLI | Tailwind Node CLI |
| --- | ---: | ---: |
| 3 | 10.7 ms | 97.7 ms |
| 30 | 12.0 ms | 100.7 ms |
| 300 | 24.2 ms | 109.4 ms |
| 1,500 | 77.7 ms | 146.3 ms |
| 5,000 | 236.6 ms | 245.7 ms |
| 5,000 in 500 nested directories | 260.3 ms | 259.5 ms |

These are medians, with 24 observations per cell. For three pages, median
peak RSS was **13.8 MiB versus 90.0 MiB**. The speed advantage varies with
workload: approximately 9.1× at three pages, 4.5× at 300 and 1.04× at 5,000.
With nested directories at 5,000 pages the two are equal.

All three static demonstrations have smaller Grimoire deliveries:

| Built application | Grimoire, gzip9 bytes | Tailwind, gzip9 bytes |
| --- | ---: | ---: |
| Forma: three pages | 11,219 | 11,443 |
| Booking: one page | 5,899 | 6,533 |
| Studio: ten sites | 23,856 | 31,799 |
| **All 14 pages** | **40,974** | **49,775** |

These totals include HTML, CSS, and application JavaScript. Inline critical
CSS is counted once. Studio's outputs use the same CSS optimization and browser
targets. Compilers and build dependencies are excluded from static delivery.

### Complete browser CSS pipelines

Both pipelines generate CSS and colors, optimize and minify CSS, and handle
browser compatibility queries. Grimoire integrates these tasks. The matching
Tailwind pipeline uses **Tailwind + Culori + Lightning CSS WASM + Browserslist,
compatibility data, and adapters**.

| Metric | Grimoire | Complete Tailwind pipeline |
| --- | ---: | ---: |
| Editor delivery, uncompressed | **7,452,660 bytes** | 17,789,617 bytes |
| Editor delivery, gzip9 | **1,675,894 bytes** | 4,184,264 bytes |
| First styled DOM, median | **124.05 ms** | 256.50 ms |
| UI update, Worker median / p95 | **1.10 / 2.70 ms** | 2.10 / 2.70 ms |
| Theme generation, Worker median / p95 | **1.00 / 2.40 ms** | 2.10 / 2.80 ms |
| Retained RSS increase after loading | **298.59 MiB** | 710.96 MiB |
| Retained RSS increase after UI edits | **326.48 MiB** | 815.63 MiB |
| Retained RSS increase after theme edits | **325.23 MiB** | 820.98 MiB |

In this comparison, Grimoire has approximately **60% less compressed delivery**,
**58–60% less incremental memory use**, and **48–52% lower median update latency**.
Initial styled DOM latency is approximately half that of the complete Tailwind
pipeline. UI p95 is not distinguishable statistically; theme p95 favors Grimoire.

Delivery includes the selected compiler, shared editor UI, Worker, and processing
resources. Gzip9 is a per-file codec estimate. Memory is the sum of Chrome process
RSS relative to a blank Chrome baseline, not the engine's isolated heap.
Worker latency includes generation, processing, and result transfer; it is not
paint time.

System-counter diagnostics with the one-shot API also measured **34–37% fewer
Worker instructions** than the complete Tailwind pipeline. Core type and frequency
affected latency, so p95 alone does not describe computational cost. This is a
separate diagnostic measurement, not an instruction count for BuildSession or
an energy-consumption claim.

## Comparison scope

Results use Grimoire 2.0.0 and Tailwind 4.3.3 on Apple M2 Pro, 32 GiB RAM,
macOS, and Chrome 157. The browser pipeline includes Culori 4.0.2,
Lightning CSS WASM 1.32.0, and Browserslist 4.29.5. Default CSS targets are
Chrome 111, Firefox 128, and Safari 16.4; runtime validation was in Chrome.

Browser timing covers **144 visits and 4,320 operations** in balanced orders;
memory uses **36 separate visits and 1,080 operations**. Timing tails varied
between visits and did not pass the stability criterion. Paired intervals
support the stated theme-p95 result; memory passed its stability criterion.
The measured sources are the examples in this repository. Raw series and
measurement scripts are not published.

Both stacks passed the tested cascade scenarios and scored **100/100/100/100**
in Lighthouse audits of Forma and the booking page. Tailwind's formatted
styling source was shorter in Forma: **9,579 versus 13,117 bytes**.

The Grimoire project conducted this comparison using working examples. Other devices,
operating systems, and browsers, as well as a full IDE/LSP/MCP comparison and
CSS migration benchmark, are outside the measured scope.

For setup and syntax, start with the [Grimoire CSS guide](../../README.md).
For runnable code, choose [Forma](../../examples/forma/README.md),
[Studio](../../examples/studio/README.md), or the
[browser editor](../../examples/browser-editor/README.md).
