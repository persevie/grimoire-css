# Forma, the Tailwind CSS comparison

This is the same three-page product as [Grimoire Forma](../forma/README.md),
with responsive layouts, two themes, fluid sizing, pricing, and a local signup
form. The example pins Tailwind CSS and its CLI to **4.3.3**. See the
[comparison of both implementations](../../docs/public/grimoire-css-overview.md).

## Run locally

```sh
cd examples/forma-tailwind
npm ci
npm run build
python3 -m http.server 4174 --bind 127.0.0.1
```

Open [Forma on Tailwind](http://127.0.0.1:4174/).
After installation, `npm run build` is the only build command.
The build uses Node and two direct dependencies, `tailwindcss` and
`@tailwindcss/cli`. The result is a static site with no runtime packages or
external resources. `app.js` is byte-for-byte identical to the Grimoire
version and changes only UI state.

## Tailwind features used here

- Layout and typography use `flex`, `grid`, `gap-*`, `text-*`, `font-*`,
  and utilities with arbitrary values.
- Responsive layouts use `tablet:` and `wide:` with breakpoints from `@theme`.
- Themes and states use `dark:`, `current:`, `hover:`, `focus-visible:`,
  `aria-pressed:`, and `motion-reduce:`.
- Shared definitions use `@utility` and `@apply`. Examples include `button`,
  `primary`, and `card`. These definitions contain no raw CSS component
  properties.
- `@theme` and `@theme inline` connect colors and sizes to the utilities.
  Tailwind scans only the three HTML files and supplies the reset.

The example uses documented [Tailwind directives](https://tailwindcss.com/docs/functions-and-directives)
and [theme variables](https://tailwindcss.com/docs/theme). The validation ran
the installed 4.3.3 release.

## Definitions supplied by the example

The Tailwind example defines the following styles in `styles.css`.

| Requirement | Tailwind Forma | Grimoire Forma |
| --- | --- | --- |
| Fluid heading size, gutters, and vertical spacing | `--fluid-unit` and three authored `clamp(calc(...))` formulas | Calls to built-in `mfs` and `mrs` with size and viewport bounds |
| Hover color and derived brand surfaces | Relative HSL, `color-mix`, and an opacity modifier evaluated by the browser | `g-darken`, `g-mix`, and `g-rgba` evaluated at build time |
| Content entrance animation | Authored `@keyframes fade-in` | Built-in `fade-in` animation |
| Token validation | Source review and browser checks for this example | `tokens: error` and the CLI `lint` command |

The example uses no additional generators, plugins, or CSS tools. Plain CSS
selectors set custom properties only. Validation of relative colors covered
Chrome on macOS.

## Change the site

Change only these four inputs in `styles.css`.

```css
--brand: #713f64;
--fluid-start: 400;
--fluid-end: 1200;
--button-radius: 20px;
```

Run `npm run build` again. Keep the HTML, JavaScript, and formulas as they are.
Both examples keep these settings in one place.

## Validate the example

Run from the repository root after `npm ci` in the example directory.

```sh
BENCH_DEPS=/absolute/path/to/browser-tools \
  node examples/forma-tailwind/check.mjs \
  "$PWD/examples/forma-tailwind" /tmp/forma-tailwind-check-01
```

The first argument is the directory with the pinned Tailwind packages. The
second is a new output directory. `BENCH_DEPS` contains playwright-core
1.64.1. Set `CHROME` if you need to specify the browser path. QA packages
are separate from the site and build dependencies.

The adapter shares the [browser oracle](../forma/contract.mjs) with
Grimoire Forma. It checks the base and changed variants and three negative
controls. It saves sources, logs, diffs, screenshots, results, and hashes.
The checks leave the example directory intact.
