# Morrow workspace booking

This booking form derives surfaces, time selection, hover and focus states,
borders, and shadows from a single brand color. Both implementations validate
two themes and a brand change. The availability status keeps its semantic
color. Selection and receipt generation happen locally. The page sends no
booking or payment.

## Run locally

Run these commands from the repository root with Rust 1.100.1.

```sh
cargo build --release --locked --bin grimoire_css
(cd examples/booking/grimoire && ../../../target/release/grimoire_css build --optimize)
(cd examples/booking/tailwind && npm ci && npm run build)
python3 -m http.server 8871 --bind 127.0.0.1 --directory examples/booking
```

Open `http://127.0.0.1:8871/grimoire/index.html` or
`http://127.0.0.1:8871/tailwind/index.html`. The two stacks share app.js in
their parent directory, so serve from booking. Grimoire needs no npm
installation. The Tailwind package and CLI are pinned to 4.3.3.

## How the engine derives colors

The [config](grimoire/grimoire/config/grimoire.config.json) defines one input
color, `variables.brand`. The `palette` scroll computes the color roles.

```text
--surface:g-mix($brand_$white_6)
--selected:g-mix($brand_$white_12)
--edge:g-mix($brand_$white_32)
--hover:g-darken($brand_8)
--shadow:g-rgba($brand_0.12)
--disabled-edge:g-desaturate($brand_25)
{$dark}--accent-text:g-lighten($brand_45)
```

The engine evaluates the functions at build time. Consumers use
`var(--surface)` and other runtime custom properties so themes can switch
without a rebuild. `$brand` is a compiler input. Generated `--role`
properties do not automatically become `$role` token inputs. The explicit
`var()` reference marks that boundary.

In [Tailwind](tailwind/styles.css), the author defines the same roles with
color-mix and relative HSL/RGB. Utility and variant classes use them, and the
browser evaluates the formulas. The source measurements count these authored
formulas and definitions. Components use only @apply.

To rebrand, replace `#245c46` with `#713f64` in one place, in the Grimoire
config or Tailwind styles.css, and rebuild. The markup, JavaScript, formulas,
and green availability status stay the same. Validation covers the derived
light and dark colors and contrast for these two brands. Check contrast when
choosing another brand color.

## Cascade examples

The terms card uses `card padding-left:32px`. Its scroll sets 24 px padding
and the local declaration changes only the left padding. The date row uses
`padding:16px padding-left:24px`. Both examples produce the same result if
you reverse their class order.

Grimoire sorts scrolls before individual spells, broader properties before
narrower ones, and base rules before conditional rules. The final CSS cascade
still applies importance, layers, specificity, and conditions. The checks
cover the selector conflicts in this example.

Tailwind `card pl-8` and `p-4 pl-6` produce the same observable results.
Repeating tokens in an earlier fragments.txt, reversing source order, and
reversing class order preserve CSS bytes for both stacks in plain and
optimized builds. The .txt input retains the `class="…"` context so the
groups keep their meaning. Grimoire can read arbitrary text files whose
contents follow the scanner rules.

## Inspect the example with the CLI

Run from this example's `grimoire/` directory.

```sh
../../../target/release/grimoire_css explain slot palette
../../../target/release/grimoire_css refs slot
../../../target/release/grimoire_css list vars
../../../target/release/grimoire_css config
../../../target/release/grimoire_css stats
../../../target/release/grimoire_css index
../../../target/release/grimoire_css lint
../../../target/release/grimoire_css build --optimize --dry-run
../../../target/release/grimoire_css suggest-scrolls --top 3
```

`refs slot` returns three uses with file names and positions. `explain`
expands inheritance, states, and computed colors. A dry run checks the build
without writing files. Validation checked file contents, modification times,
and inodes across the entire tree.

In separate copies, Grimoire detects `$missing`, an invalid `g-darken`
argument, and two padding declarations with identical conditions. Errors
include a location and explanation. The conflict produces a warning that
explains the cascade. Tailwind CLI 4.3.3 accepts the corresponding tested
inputs without these messages. The Tailwind evidence includes `--help` and
a source search for `slot`. The comparison covers these CLI runs. It does
not assess IDEs, plugins, or subjective ease of use.

## Validation

Run the check from the repository root after building both stacks. It
needs Node ≥20, Chrome, and `playwright-core` 1.64.1 installed in a separate
directory.

```sh
BENCH_DEPS=/absolute/path/to/browser-tools \
  node examples/booking/check.mjs \
  "$PWD/target/release/grimoire_css" /tmp/booking-check-01
```

`BENCH_DEPS` points to the directory with package.json and the installed
playwright-core package. `CHROME` can specify the full browser path. The
second argument is a new output directory. `TAILWIND_DEPS` can name another
directory that contains the pinned Tailwind packages. The [browser oracle](contract.mjs)
defines the expected behavior. The
[comparison overview](../../docs/public/grimoire-css-overview.md) reports the results.

The checks cover 32 viewport, theme, and brand cases, real interactions, four
cascade identity checks, and six detected negative controls. The expected
colors come from independent RGB/HSL formulas. Validation covers keyboard
interaction, disabled state, reduced motion, and contrast. Lighthouse adds an
external audit of the finished page alongside the functional checks and
manual visual review. Linux, Windows, and browsers other than the specified
Chrome version were Not run.
