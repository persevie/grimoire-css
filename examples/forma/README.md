# Forma, a complete site built with Grimoire CSS

This fictional product has three pages. The home page shows a sample project
board, the pricing page lets you select a billing period, and the signup page
confirms the form locally. The site combines light and dark themes, fluid
typography, responsive grids, shared components, and derived colors.

The [Tailwind counterpart](../forma-tailwind/README.md) uses the same browser
contract. See the [comparison of both implementations](../../docs/public/grimoire-css-overview.md).

## Run locally

From the repository root, build the current CLI with pinned Rust 1.100.1.

```sh
cargo build --release --locked
cd examples/forma
../../target/release/grimoire_css build --optimize
python3 -m http.server 4173 --bind 127.0.0.1
```

Open [Forma](http://127.0.0.1:4173/). If the CLI is already installed, run
`grimoire_css build --optimize` from the example directory. Use
`grimoire_css build --watch --optimize` to rebuild automatically. Run the
HTTP server and the watcher in separate terminals.

The site needs no Node, npm packages, external fonts, or network access.
Python serves the site locally. Any static HTTP server works. Press Ctrl-C
in the server terminal to stop it.

## What to try

1. Resize the home page. The heading size and gutters change continuously.
   The grid rearranges at 1000 px.
2. Switch themes in the header, then open the pricing page. The theme carries
   over to the new page.
3. Toggle Monthly / Yearly. Select Studio and confirm the signup form shows
   that plan.
4. Press Tab to navigate. Links, buttons, and fields show visible focus.
   Try submitting the empty form, then fill it in correctly.
5. Enable reduced motion in the system or browser settings. Content entrance
   animations and transitions stop.

The form neither sends data nor creates an account. The site stores only the
theme in localStorage. If storage is unavailable, switching themes still
works until the page reloads.

## Grimoire features in this example

| Feature | How Forma uses it | Source |
| --- | --- | --- |
| Declaration groups | Group related flex properties and apply multiple changes under one responsive condition | HTML, for example `wide__grid-template-columns:1fr_1fr;align-items:center` |
| Custom areas | `tablet` rearranges pricing, `wide` rearranges the home page, and `still` disables motion | `areas` in the config |
| Custom selector clauses | `dark` selects the derived theme surface and `current` styles active navigation | `clauses` in the config |
| Scrolls | Share `shell`, `title`, `card`, `field`, and `primary` across all pages | `scrolls` in the config |
| Scroll inheritance | `primary` and `secondary` inherit from `button`, which inherits from `focusable` | `extends` |
| Scroll arguments | `stack:$space-6` sets spacing and `badge:$brand` supplies a color and its translucent background | `stack` and `badge` scrolls |
| CSS tokens | `$paper`, `$ink`, and `$surface` retain runtime references and change with the theme | `grimoire/tokens.css` |
| Token validation | `tokens: "error"` checks token usage at build time | Config and the build and lint commands |
| `mfs` | Heading size grows from 42 to 76 px and section spacing grows from 40 to 80 px | `title` and `section` scrolls |
| `mrs` | Page gutters grow from 20 to 64 px using generated media rules | `shell` scroll |
| `g-mix` | Derives light and dark surfaces from one brand color | `tinted` scroll |
| `g-darken` | Derives the primary button hover color from the same brand color | `primary` scroll |
| `g-rgba` | Applies opacity to the brand color for the badge and soft board shadow | `badge` scroll and home page |
| Built-in animation | `fade-in` with a `prefers-reduced-motion` override | `reveal` scroll |
| Full build | Combines reset, tokens, spells, scrolls, and optimization into two linked CSS files | One JSON config and `build --optimize` |

Spells and scrolls define all interface properties. The sole authored CSS
file contains **only custom properties**. The demo uses no plain CSS
components, inline styles, JavaScript CSS generator, or additional CSS tools.
### Fluid sizes

The `title` scroll defines the heading size.

```text
font-size:mfs($title-min_$title-max_$fluid-start_$fluid-end)
```

The `shell` scroll defines the page gutters.

```text
padding-left:mrs($gutter-min_$gutter-max_$fluid-start_$fluid-end)
padding-right:mrs($gutter-min_$gutter-max_$fluid-start_$fluid-end)
```

`tokens.css` defines the bounds and sizes once. The engine generates the CSS
formulas and media rules. Between 360 and 1280 px, the heading grows from
42 to 76 px and the gutters grow from 20 to 64 px. Both sizes hold at their
respective limits outside that range.

### Derive two surfaces from one brand color

Set `brand` under `variables` in the config. The `tinted` scroll uses it in
both surface declarations.

```text
background-color:g-mix($brand_$white_8)
{$dark}background-color:g-mix($brand_$night_18)
```

The engine evaluates `g-mix`, `g-darken`, and `g-rgba` **at build time**.
The theme switch selects the generated rules through `data-theme`. The
browser resolves `$paper`, `$ink`, and other theme-dependent CSS tokens.
One brand setting supplies both phases.

### Change the whole site

Keep the three HTML files and `app.js` as they are.

1. In `grimoire/config/grimoire.config.json`, change `brand` from `#245c46`
   to `#713f64`.
2. In `grimoire/tokens.css`, set `--fluid-start` to `400px`, `--fluid-end`
   to `1200px`, and `--button-radius` to `20px`.
3. Rebuild the site.

Every page picks up the new brand and derived colors, a new fluid size range,
and a new button radius. The validation script makes exactly these edits in a
**separate copy**, saves the diff, and repeats the checks.

## Inspect the site with the CLI

Run these commands from the example directory with the installed CLI or use
`../../target/release/grimoire_css`.

```sh
grimoire_css lint
grimoire_css explain primary
grimoire_css explain tinted
grimoire_css explain shell
grimoire_css refs primary
grimoire_css suggest-scrolls
```

`explain` shows expanded rules, `refs` lists uses of a shared component,
and `lint` shows diagnostics. To see a diagnostic, change a token in a copy
of the example to an unknown name such as `color:$missing`. The build stops.

## Validate the contract

The QA tools are `check.mjs` and `contract.mjs`, which the Tailwind example
also uses. They require Node ≥20, Chrome, and `playwright-core` 1.64.1.
Install the browser tools in a separate directory. Run the check from the
repository root.

```sh
BENCH_DEPS=/absolute/path/to/browser-tools \
  node examples/forma/check.mjs \
  "$PWD/target/release/grimoire_css" /tmp/forma-check-01
```

`BENCH_DEPS` points to the directory with package.json and the installed
playwright-core package. `CHROME` can specify the full browser path. Use a
new result directory to preserve existing evidence.

The checks cover both themes, widths from 320 to 1600 px, grid breakpoints,
hover, keyboard focus, theme persistence, pricing, signup, reduced motion,
clean diagnostics, and the changed brand and tokens. Three negative controls
break sizing, theming, and one button. The checks must detect each failure.
The script stores results, screenshots, and a SHA-256 manifest outside the
repository.
