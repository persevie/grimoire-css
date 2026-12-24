<!-- START HERO IMAGE -->
<div align="center">
<img height="128" alt="Grimoire CSS logo" src="./assets/grimoire-css-logo.svg">
</div>

---
<!-- END HERO IMAGE -->

<!-- START BADGES -->
[![Current Crates.io Version](https://img.shields.io/crates/v/grimoire_css.svg)](https://crates.io/crates/grimoire_css)
[![Crates.io Downloads](https://img.shields.io/crates/d/grimoire_css.svg)](https://crates.io/crates/grimoire_css)
[![Test Status](https://github.com/persevie/grimoire-css/actions/workflows/quality.yml/badge.svg)](https://github.com/persevie/grimoire-css/actions/workflows/quality.yml)
[![codecov](https://codecov.io/github/persevie/grimoire-css/graph/badge.svg?token=3QE08UYS3S)](https://codecov.io/github/persevie/grimoire-css)
![license](https://shields.io/badge/license-MIT-blue)

---
<!-- END BADGES -->

# Grimoire CSS

Grimoire CSS is a CSS engine, not a utility framework. It has no class
vocabulary of its own: you write CSS declarations in your markup, and the
engine turns them into a finished stylesheet. It orders the rules, removes
repetition, minifies the result and compiles it for your browser targets,
all in one native binary.

```html
<a href="/start" class="padding:12px_20px border-radius:8px color:white
  font-size:mfs(16px_20px_360px_1280px)
  background-color:#1d4ed8
  {:hover}background-color:g-darken(#1d4ed8_8);transform:translateY(-1px)
  md__padding:16px_28px">
  Get started
</a>
```

Each class is a declaration: property, colon, value, with `_` for spaces.
`mfs` scales the font from 16 px at a 360 px viewport to 20 px at 1280 px.
`g-darken` computes the hover color from the base color. `{:hover}` puts two
declarations under one selector, and `md__` adds a breakpoint. Grimoire calls
such a class a **spell**.

- **The whole of CSS in a class.** Any property, any selector and any
  at-rule, nested if you need it, written the way CSS writes it.
  [See the syntax](#the-whole-of-css-in-a-class)
- **The toolchain is inside.** No preprocessor, PostCSS, Autoprefixer,
  minifier or purge step: one binary takes source files and writes the CSS
  you ship. [What it replaces](#the-toolchain-is-inside)
- **Design systems live in the configuration.** Tokens, components with
  arguments and inheritance, named breakpoints and themes are plain JSON and
  CSS files that you can share between projects.
  [See how](#components-and-design-systems)
- **Fluid sizes, a color engine and 730 animations are built in.** The
  color functions run on a CSS Color Module Level 4 implementation.
- **A build takes 11 ms.** A three-page site compiles in 10.7 ms on 14 MiB
  of memory, and 5,000 pages take a quarter of a second.
  [See the numbers](#performance)
- **It catches what browsers silently ignore.** A mistyped value is reported
  with its file, line and column, and with the likely fix.
- **The same engine runs anywhere.** A CLI from npm or Cargo, a Vite plugin,
  Rust, Node.js, and WASM in a browser with no server behind it.

<!-- START NOTE -->
> [Open the interactive guide](https://grimoirecss.com/) to preview animations and search CSS properties.
<!-- END NOTE -->

<!-- START doctoc generated TOC please keep comment here to allow auto update -->
<!-- DON'T EDIT THIS SECTION, INSTEAD RE-RUN doctoc TO UPDATE -->

- [The problem](#the-problem)
- [What Grimoire CSS does](#what-grimoire-css-does)
  - [The whole of CSS in a class](#the-whole-of-css-in-a-class)
  - [One condition, several declarations](#one-condition-several-declarations)
  - [Fluid sizes, colors and animations](#fluid-sizes-colors-and-animations)
  - [Components and design systems](#components-and-design-systems)
  - [The toolchain is inside](#the-toolchain-is-inside)
  - [A build that checks your work](#a-build-that-checks-your-work)
  - [One engine in every environment](#one-engine-in-every-environment)
- [Performance](#performance)
- [Install](#install)
- [Build your first page](#build-your-first-page)
- [Use it with a bundler](#use-it-with-a-bundler)
- [Write spells](#write-spells)
  - [Breakpoints and other conditions](#breakpoints-and-other-conditions)
  - [States and other selectors](#states-and-other-selectors)
- [Which rule wins](#which-rule-wins)
- [Configure a project](#configure-a-project)
  - [Variables, tokens and themes](#variables-tokens-and-themes)
  - [Scrolls, CSS files and animations](#scrolls-css-files-and-animations)
  - [Release builds and templates](#release-builds-and-templates)
- [When something looks wrong](#when-something-looks-wrong)
- [Bring your existing CSS](#bring-your-existing-css)
- [Use the engine from code](#use-the-engine-from-code)
- [For AI coding assistants](#for-ai-coding-assistants)
- [Where to read more](#where-to-read-more)

<!-- END doctoc generated TOC please keep comment here to allow auto update -->

## The problem

There are two usual ways to style the button from the first example.

**A stylesheet with class names.**

```css
.cta {
  padding: 12px 20px;
  border-radius: 8px;
  color: white;
  background-color: #1d4ed8;
  font-size: clamp(16px, 0.4348vw + 14.43px, 20px);
}
.cta:hover { background-color: #1841b4; transform: translateY(-1px); }
@media (min-width: 768px) { .cta { padding: 16px 28px; } }
```

You invent a name, keep the styles in a second file, and derive the `clamp()`
coefficients and the darker color by hand. When the markup goes away the CSS
stays, and the order of rules across files decides which one wins.

Then the stylesheet needs a toolchain before it can ship: a preprocessor for
variables and nesting, PostCSS with Autoprefixer for browser support, a
minifier, a step that removes unused rules and another that extracts critical
CSS. Each one is a dependency to install, configure and keep compatible with
the others.

**Utility classes.**

```html
<a class="px-5 py-3 rounded-lg text-white bg-[#1d4ed8]
  text-[clamp(16px,0.4348vw+14.43px,20px)]
  hover:bg-[#1841b4] hover:-translate-y-px md:px-7 md:py-4">
```

The styles now sit next to the markup, but in a second language: `px-5` is
20 px and `rounded-lg` is 8 px. The vocabulary covers a part of CSS. What it
does not cover goes into a bracket syntax of its own, each hover declaration
repeats its variant, and the formula and the darker color are still yours to
compute.

Both approaches work, and each solves a real problem: a stylesheet gives you
all of CSS, and utilities keep styles where they are used. Grimoire CSS is
built to give you both at once, and to do the computing and the toolchain
work itself.

## What Grimoire CSS does

### The whole of CSS in a class

```text
area__{clause}property:value
```

The property and the value are CSS. The optional area is a breakpoint or any
at-rule. The optional clause is any selector. Nothing else to learn.

| Spell | CSS |
| --- | --- |
| `grid-template-columns:2fr_1fr` | `grid-template-columns: 2fr 1fr` |
| `--accent:#1d4ed8` | A custom property on the element |
| `md__gap:16px` | `gap: 16px` from 768 px |
| `@container_(width>=400px)__gap:8px` | `gap: 8px` in a container query |
| `(width>=900px)__@supports_(display:grid)__display:grid` | `@supports` nested in `@media` |
| `{:hover}color:navy` | `color: navy` on hover |
| `{:has(>_img)}padding:0` | `padding: 0` when the element has an image child |
| `{&:not(:last-child)::after}content:'/'` | A separator after every item but the last |
| `{[data-theme=dark]_&}color:white` | `color: white` inside `[data-theme=dark]` |

Selectors, pseudo-elements, container queries and nested at-rules are written
as CSS writes them, without a plugin or a second syntax.

### One condition, several declarations

Join declarations with `;`. They share the breakpoint and the selector.

```html
<a class="md__{:hover}color:navy;text-decoration:underline">Docs</a>
```

### Fluid sizes, colors and animations

| You write | Without it you maintain |
| --- | --- |
| `font-size:mfs(16px_20px_360px_1280px)` | `clamp(16px, 0.4348vw + 14.43px, 20px)` and the arithmetic behind both coefficients |
| `padding:mrs(20px_40px_360px_1280px)` | A base rule, a `calc()` rule in a media query and a cap in a second one |
| `background-color:g-darken($brand_8)` | A second color picked by hand, and picked again when the brand changes |
| `animation:tada_1s` | A `@keyframes` block copied into your CSS |

The 17 color functions (`g-darken`, `g-lighten`, `g-mix`, `g-rgba`,
`g-saturate`, `g-adjust-hue`, `g-scale-color` and others) are not string
tricks. They run on `grimoire_css_color_toolkit`, a color engine that parses
and converts hex, named, `rgb()`, `hsl()` and `hwb()` colors as CSS Color
Module Level 4 defines them. It is a standalone Rust crate, and the engine
exposes it in its public API.

`$brand` is a variable: change it once and every derived color follows on the
next build. Of the 730 built-in animations only the ones you use reach the
stylesheet.

### Components and design systems

A **scroll** is a named list of spells. It can take arguments and extend
another scroll.

```json
{
  "variables": { "brand": "#1d4ed8" },
  "scrolls": [
    {
      "name": "button",
      "spells": [
        "padding:12px_20px",
        "border-radius:8px",
        "color:white",
        "background-color:$brand",
        "{:hover}background-color:g-darken($brand_8)"
      ]
    },
    {
      "name": "badge",
      "spells": ["color:$1", "background-color:g-rgba($1_0.12)"]
    }
  ]
}
```

```html
<a href="/start" class="button md__padding:16px_28px">Get started</a>
<span class="badge:$brand">New</span>
```

`button` is one class with five declarations, and the spell beside it still
overrides its padding from `md`. `badge:$brand` passes the brand color as
`$1`.

The configuration holds the rest of a design system as well:

- **Tokens.** A custom property declared in a CSS file you list becomes
  `$name` in spells. With `"tokens": "error"` a literal color or length where
  a token belongs stops the build.
- **Themes.** `cssVariables` maps selectors and media queries to values, so a
  theme switches in the browser without a rebuild.
- **Named conditions.** `"tablet": "(width>=900px)"` gives `tablet__gap:16px`.
  `"dark": "[data-theme=dark]_&"` gives `{$dark}color:white`.
- **Your own CSS and animations.** List CSS files in `styles`, and put
  `@keyframes` files in `grimoire/animations`.
- **Sharing.** Scrolls and variables can live in
  `grimoire.<name>.scrolls.json` and `grimoire.<name>.variables.json` beside
  the configuration. A design system is a few JSON and CSS files that you copy
  or publish, with no JavaScript in it.

`grimoire_css suggest-scrolls` finds the sets of spells that already repeat
in your sources.
[A complete booking interface built this way](https://github.com/persevie/grimoire-css/blob/main/examples/booking/README.md).

### The toolchain is inside

One command reads your source files and writes the CSS you ship.

| Usually a separate tool | In Grimoire CSS |
| --- | --- |
| Preprocessor for variables, functions and nesting | Variables, functions, scrolls and clauses |
| PostCSS, Autoprefixer and a browser list | `--optimize` compiles for the targets in `.browserslistrc` |
| Minifier | `--optimize` |
| Removal of unused CSS | Nothing to remove: only the spells in your sources are generated |
| Critical CSS extraction | The `critical` entry inlines the styles you name into the pages |
| A reset stylesheet | `"reset": true` |
| Watcher | `build --watch` |

The engine also orders the rules. The order of classes in an attribute never
changes the result: `padding:8px padding-top:0` and `padding-top:0
padding:8px` produce the same page.

### A build that checks your work

A browser drops a declaration it cannot parse and says nothing. Grimoire
reports it:

```text
warning: index.html:6:27: The value of 'display:flx' is not valid for display,
so browsers ignore it. Did you mean display:flex?
```

The build also reports conflicting spells on one element, unknown variables
and stylesheets that a page does not link. `grimoire_css explain '<spell>'`
prints the CSS of any spell or scroll before you build.

### One engine in every environment

- **CLI.** One binary with no runtime to install, from npm, Cargo or the
  release assets.
- **Bundlers.** The Vite plugin runs the CLI before a build and after each
  change in the dev server. Next to another bundler, `grimoire_css build
  --watch` writes the CSS that your code imports.
  [Bundlers](#use-it-with-a-bundler)
- **Several projects, one configuration.** Separate inputs and outputs share
  scrolls, variables and styles. In the ten-site
  [Studio example](https://github.com/persevie/grimoire-css/blob/main/examples/studio/README.md)
  every site keeps its first-screen styling with external CSS blocked.
- **Rust and Node.js.** Compile strings in memory or keep a `BuildSession`
  for incremental edits.
- **Browser.** The same Rust engine compiled to WASM powers a
  [live site editor](https://github.com/persevie/grimoire-css/blob/main/examples/browser-editor/README.md)
  that builds new layouts and themes offline.
- **Existing CSS.** `transmute` converts supported CSS into scrolls, and
  `draft` builds a project from a CSS draft.

## Performance

Measured on an Apple M2 Pro with Grimoire CSS 2.0.0.

**Builds.** Clean CLI builds of a product site, each in a new process:

| Pages | Build time, median |
| --- | ---: |
| 3 | **10.7 ms** |
| 30 | **12.0 ms** |
| 300 | **24.2 ms** |
| 1,500 | **77.7 ms** |
| 5,000 | **236.6 ms** |

The three-page build peaks at 13.8 MiB of memory. A native binary has no
runtime to start and no packages to load, so the fixed cost of a build is
about 10 ms. Files are read and scanned on up to seven threads, and each
page adds about 0.05 ms.

**In the browser.** The engine compiled to WASM generates, optimizes and
targets CSS in a Web Worker, with no server:

| Live site editor | Result |
| --- | ---: |
| Complete download, gzip | **1.68 MB** |
| First styled DOM, median | **124 ms** |
| Layout or theme update, median | **1.0–1.1 ms** |

**For scale.** The same interfaces were built with Tailwind CSS 4.3.3, the
most widely used tool for styling in markup.

| | Grimoire CSS | Tailwind CSS |
| --- | ---: | ---: |
| Build, 3 pages | **10.7 ms** | 97.7 ms |
| Build, 300 pages | **24.2 ms** | 109.4 ms |
| Build, 1,500 pages | **77.7 ms** | 146.3 ms |
| Peak memory, 3 pages | **13.8 MiB** | 90.0 MiB |
| Browser editor download, gzip | **1,675,894 bytes** | 4,184,264 bytes |
| Memory added by editing in the browser | **326 MiB** | 816 MiB |
| Seeded typos reported, out of 20 | **18** | 0 |
| Static output of 14 pages, gzip | **40,974 bytes** | 49,775 bytes |

In the browser Grimoire is one WASM module. The Tailwind editor needs the
compiler plus Culori, Lightning CSS and Browserslist to do the same work.

Things to know:

- The lead in build time narrows as a project grows: 9 times at three pages,
  1.9 times at 1,500, and about equal at 5,000.
- The p95 of a UI update in the browser editor is the same for both, 2.7 ms.
- Both implementations pass the same cascade checks and score 100 in all
  four Lighthouse categories.

[Method and every metric](https://github.com/persevie/grimoire-css/blob/main/docs/public/grimoire-css-overview.md)

## Install

In a JavaScript project, install the CLI from npm. npm installs the binary for
macOS (arm64 and x64), Linux x64 with glibc or Windows x64, without an install
script. The package needs Node.js 20.19 or later in the 20 line, or 22.12 or
later.

```sh
npm i -D @persevie/grimoire-css
npx @persevie/grimoire-css --version
```

Or download the v2 CLI binary for your platform from the
[release assets](https://github.com/persevie/grimoire-css/releases). Put `grimoire_css` on your PATH
and run `grimoire_css --version`.

Or build it with Cargo and Rust 1.100.1 or later. `--locked` uses the
dependency versions that the release was tested with.

```sh
cargo install grimoire_css --locked
```

For an existing v1 project, update the configuration and spell syntax before
building with v2. [Migration guide](https://github.com/persevie/grimoire-css/blob/main/MIGRATION.md)

## Build your first page

Save a page as `index.html`.

```html
<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>Grimoire CSS example</title>
    <link rel="stylesheet" href="dist/base.css">
    <link rel="stylesheet" href="dist/styles.css">
  </head>
  <body>
    <main class="padding:24px md__padding:40px">
      <h1 class="margin-bottom:16px font-size:28px">Grimoire CSS</h1>
      <a href="#details" class="display:inline-block padding:12px_16px
        border-radius:8px background-color:#1d4ed8 color:white
        text-decoration:none {:hover}background-color:#1e40af
        {:focus-visible}outline:2px_solid_#1e3a8a outline-offset:3px">
        Read more
      </a>
      <p id="details" class="margin-top:16px">Styles come from the spells above.</p>
    </main>
  </body>
</html>
```

Run two commands in that directory.

```sh
grimoire_css init --auto
grimoire_css build
```

With the npm package, start each command with `npx @persevie/grimoire-css`, for
example `npx @persevie/grimoire-css build`.

`init --auto` writes `grimoire/config/grimoire.config.json` with the detected
inputs and a spell guide for coding agents in `grimoire/AGENTS.md`. It also
creates `AGENTS.md` in the project directory with a pointer to that guide, or
appends the pointer to an existing `AGENTS.md` that does not name it. The build
writes `dist/base.css` with the default reset and `dist/styles.css` with your
spells. Link the reset first, as in the example.

Open `index.html`. The main padding grows from 24 px to 40 px at a viewport
width of 768 px. Hover over the link, then press Tab to see the focus outline.

To rebuild on every change, run `grimoire_css build --watch`. The standard
macOS CLI uses file events and falls back to polling when the watcher fails.
Use `grimoire_css build --watch --poll` to select polling explicitly.

## Use it with a bundler

For Vite 7 and 8, install the plugin next to the CLI in a project that has a
Grimoire configuration.

```sh
npm i -D @persevie/grimoire-css @persevie/vite-plugin-grimoire-css
```

```js
// vite.config.js
import grimoire from '@persevie/vite-plugin-grimoire-css';

export default { plugins: [grimoire()] };
```

The plugin builds the CSS before `vite build` loads modules and before the dev
server answers. In the dev server it builds again after each file change. CSS
that a module imports updates without a page reload; a page reloads when an
output that only a `<link>` loads changes. An error shows in the terminal and in
the error overlay. The option `bin` takes the path of a binary from another
install, for example `cargo install`.
[Plugin options](https://github.com/persevie/grimoire-css/blob/main/npm/vite-plugin-grimoire-css/README.md)

With webpack, Rollup or another bundler, run the watcher next to the bundler
and import the CSS output from your code. The bundler then sees each new
output as a changed module.

```sh
npx @persevie/grimoire-css build --watch
```

## Write spells

Put spells in `class` or `className`, separated by spaces, with full CSS
property names. A spell has no spaces inside, so it writes a few things
differently:

| In CSS | In a spell |
| --- | --- |
| A space: `padding: 12px 20px` | `_`: `padding:12px_20px` |
| An underscore: `var(--brand_color)` | `\|_`: `color:var(--brand\|_color)` |
| A string: `font-family: 'Open Sans', serif` | The same quotes: `font-family:'Open_Sans',_serif` |
| Two declarations in one rule | `;` between them: `{:hover}color:navy;opacity:0.8` |

The build reads your files as text and finds a spell only when the source
contains it whole. `isError ? 'color:red' : 'color:blue'` works.
`'color:' + color` does not. A class that is not a spell, such as `card`, stays
free for your scripts and selectors.

### Breakpoints and other conditions

What stands before `__` says when the spell applies. This part is the **area**.

| Spell | Applies |
| --- | --- |
| `md__gap:16px` | From 768 px |
| `(width>=900px)__gap:16px` | From a width of your own |
| `print__display:none` | In print |
| `@container_(width>=400px)__gap:16px` | When the container is at least 400 px wide |

The built-in breakpoints are `sm` 640 px, `md` 768 px, `lg` 1024 px, `xl`
1280 px and `2xl` 1536 px. Each one applies from its width up.

### States and other selectors

What stands in braces is a selector. This part is the **clause**. It follows
the element that has the spell. Write `&` to put that element elsewhere in the
selector.

| Spell | Applies to |
| --- | --- |
| `{:hover}color:navy` | The element, when hovered |
| `{::first-letter}font-weight:700` | Its first letter |
| `{_a}text-decoration:none` | The links inside it |
| `{&[aria-expanded=true]}font-weight:700` | The element, when it has this attribute value |
| `{[data-theme=dark]_&}color:white` | The element, inside a dark theme |

An area goes before a clause: `md__{:hover}color:navy`. Both belong to one
spell and do not carry over to the next one.

## Which rule wins

The order of classes does not matter. The build sorts the rules:

```html
<p class="md__padding:16px padding-top:0 padding:8px">
```

The paragraph gets 8 px of padding with 0 at the top, and 16 px on every side
from the `md` breakpoint. Three rules explain it, for spells in the same state:

1. A longhand such as `padding-top` beats its shorthand `padding`.
2. A breakpoint beats the base, and a wider breakpoint beats a narrower one.
3. A spell on the element beats the same property from a scroll.

After that the browser applies the usual CSS cascade. Take care when two states
can be true at the same time, such as `:hover` and `:focus`, and both set the
same property. Exclude one of them: `{:hover:not(:focus)}color:navy`.

To see the CSS of a spell, ask the engine:

```sh
grimoire_css explain 'md__{:hover}background-color:#1e40af'
```

## Configure a project

`grimoire_css init --auto` writes a working configuration to
`grimoire/config/grimoire.config.json`. This one shows the parts that you are
most likely to add:

```json
{
  "projects": [
    { "inputPaths": ["index.html", "src/**/*.jsx"], "output": "dist/styles.css" }
  ],
  "shared": [
    {
      "output": "dist/base.css",
      "reset": true,
      "styles": ["grimoire/theme.css"]
    }
  ],
  "variables": { "brand": "#1d4ed8" },
  "areas": { "tablet": "(width>=900px)" },
  "clauses": { "dark": "[data-theme=dark]_&" },
  "scrolls": [
    { "name": "button", "spells": ["padding:12px_20px", "background-color:$brand"] }
  ]
}
```

```html
<a class="button tablet__padding:16px_28px {$dark}color:white">Get started</a>
```

| Key | What it is for |
| --- | --- |
| `projects` | The files that contain spells, and the stylesheet they produce |
| `shared` | A stylesheet for all pages: the reset, your CSS files, theme variables |
| `variables` | Values that the build puts in place of `$name` |
| `areas` | Your own names for breakpoints and other conditions |
| `clauses` | Your own names for selectors |
| `scrolls` | Your own classes made of spells |
| `tokens` | A check that colors and spacing come from your scale |
| `critical` | Styles to inline into the pages for the first screen |

`grimoire_css guide config` has an example of each key. Editors can check the
file with the
[configuration schema](https://github.com/persevie/grimoire-css/blob/main/src/core/config/config-schema.json).

### Variables, tokens and themes

There are two kinds of `$name`:

- **A variable** from `variables` is replaced during the build.
  `background-color:$brand` becomes `background-color:#1d4ed8`.
- **A token** is a custom property from one of your CSS files. With
  `--space-2: 8px` in `grimoire/theme.css`, `padding:$space-2` becomes
  `padding:var(--space-2)`. Its value can change in the browser, so use tokens
  for themes.

A `$name` that does not exist stops the build. `g-darken`, `mfs` and the other
built-in functions compute their result during the build, so a token that they
use must have one value.

`grimoire_css init --tokens` starts a new project with a scale of spacing, text
sizes and radii. To keep everybody on the scale, set `"tokens": "warn"`: then
`color:#1d4ed8` gives a warning that names `$brand`. `"error"` stops the build.

### Scrolls, CSS files and animations

A scroll can take arguments and extend another scroll.
[See an example](#components-and-design-systems). When the list grows, move
scrolls and variables to files beside the configuration, named
`grimoire.<name>.scrolls.json` and `grimoire.<name>.variables.json`. The build
loads all of them.

A CSS file in `styles` goes to the output as it is. Use this for fonts, for a
theme, or for CSS that you do not want to convert.

An animation of your own goes to `grimoire/animations/name.css` as
`@keyframes name { … }`. Then `animation:name_1s` works like a built-in one.

### Release builds and templates

`grimoire_css build --optimize` writes minified CSS for your browser targets.
If your release copies HTML to another directory, see `grimoire_css guide build`
for the order of the steps.

Some template languages read braces themselves. In Svelte, write a spell with a
clause as a string: `class={"{:hover}color:red"}`. In Jinja2, Nunjucks and Twig,
a clause cannot start with `#`. The build warns about both, and
`grimoire_css guide frameworks` shows what to write.

## When something looks wrong

Read the output of the build first. An error stops it. A warning names the
file, the line and often the fix: `display:flx` gives
`Did you mean display:flex?`

| What you see | What to check |
| --- | --- |
| The build finds no files | `inputPaths` starts from the project root |
| It finds files but no spells | The syntax is v2, and each spell is whole in the source |
| The CSS is there but the page is unstyled | The `<link>` address is relative to the page that you open |
| A hover or theme style does not work | `explain` shows the selector. Compare it with the element that has the state |
| Another rule wins | [Which rule wins](#which-rule-wins) |

| Command | What it shows |
| --- | --- |
| `grimoire_css explain '<spell>'` | The CSS of a spell or a scroll |
| `grimoire_css lint` | Every problem, as JSON |
| `grimoire_css refs '<spell-or-scroll>'` | Every place that uses it, as JSON |

## Bring your existing CSS

You do not have to convert anything to start: list your CSS files in `styles`,
and write new parts as spells.

- **Convert classes to scrolls.** `grimoire_css transmute` reads your CSS and
  writes a scroll for each class. It stops where a conversion could change
  the result, so review what it reports.
  [Migration limits](https://github.com/persevie/grimoire-css/blob/main/docs/mcp/README.md#migration-limits)
- **Start a new site from ordinary CSS.** Write a CSS draft for plain HTML
  pages, and `grimoire_css draft` makes the project from it. The steps are in
  `grimoire_css draft --help`.

## Use the engine from code

The CLI is one way to run the engine. You can also call it from your program:

- **Rust.** `build_in_memory` compiles source strings and returns the CSS.
  `BuildSession::open_in_memory` does it again after each change.
  [Runnable example](https://github.com/persevie/grimoire-css/tree/main/examples/embedded-engine)
- **Node.js.** SDK 3.0.0 contains Grimoire CSS 2.0.0 and needs Node.js 24. It
  compiles in memory, in incremental sessions and on disk. The
  package `@persevie/grimoire-css-sdk` replaces `@persevie/grimoire-css-js`.
  [SDK and installation](https://github.com/persevie/grimoire-css/tree/main/sdk/node),
  [example server](https://github.com/persevie/grimoire-css/tree/main/examples/node-sdk)
- **The browser.** [Morrow Studio](https://github.com/persevie/grimoire-css/blob/main/examples/browser-editor/README.md)
  is a site editor that runs the engine as WASM in a Web Worker, with no
  server. After loading it works offline, tested in Chrome on macOS.
  [Comparison with Tailwind CSS](https://github.com/persevie/grimoire-css/blob/main/docs/public/grimoire-css-overview.md#complete-browser-css-pipelines)

For a bundler you need none of these: [use the plugin or the watcher](#use-it-with-a-bundler).

## For AI coding assistants

- **The spell is the CSS.** A model that knows CSS can write
  `grid-template-columns:2fr_1fr` without looking up a utility name.
- **The project carries its handbook.** `init` writes `grimoire/AGENTS.md`
  with the syntax and the rules and points to it from the project's
  `AGENTS.md`, which agents load. `grimoire_css guide quick` prints the short
  version, and `grimoire_css guide tailwind` maps utilities to spells.
- **Checks return JSON.** `lint` returns diagnostics with file, line and
  column, and `refs` returns every use of a spell or scroll. `explain` prints
  the CSS of a spell before a build.
- **MCP.** The local `grimoire_css_mcp` server exposes spell validation,
  project inspection and builds.
  [MCP setup](https://github.com/persevie/grimoire-css/tree/main/docs/mcp)
- **VS Code.** Toolkit 2 with the v2 LSP server shows previews and
  diagnostics in the editor.
  [Toolkit setup](https://github.com/persevie/grimoire-css/tree/main/extensions/vscode)

<!-- START DESK -->
> Try the [Playground and Transmutator](https://grimoirecss.com/#try-it-live) to compile HTML or convert CSS in your browser.
<!-- END DESK -->

## Where to read more

The CLI carries its own handbook, so the answer always fits the version you
have installed. `grimoire_css guide --help` lists the topics:
`guide tailwind` if you come from Tailwind CSS, `guide frameworks` for Svelte
and template languages, `guide advanced` for color functions and animations.

What changed is in the
[release notes](https://github.com/persevie/grimoire-css/blob/main/RELEASES.md)
and the [changelog](https://github.com/persevie/grimoire-css/blob/main/CHANGELOG.md).
Found a bug or missing something?
[Open an issue](https://github.com/persevie/grimoire-css/issues).

Grimoire CSS is made by [Persevie](https://github.com/persevie) and free to use
under the [MIT license](https://github.com/persevie/grimoire-css/blob/main/LICENSE).

<!-- START SLOGAN -->
Craft Your Code, Cast Your Spells
<!-- END SLOGAN -->
