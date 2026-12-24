//! Grimoire CSS engine.
//!
//! Entry points:
//! - [`build`], [`build_with`], [`init`] — filesystem projects; `build`
//!   returns a [`BuildSummary`].
//! - [`build_in_memory`] — one-shot compilation of in-memory sources, no file I/O.
//! - [`BuildSession`] — long-lived, incremental builds (editors, preview servers, SDKs).
//! - [`run_cli`] — the command-line interface used by the CLI binaries and npm's CLI
//!   wrapper; it prints status and diagnostics, so embedders should not call it.

#[cfg(doctest)]
#[doc = include_str!("../MIGRATION.md")]
struct MigrationGuide;

mod buffer;
mod commands;
mod core;
mod infrastructure;

#[cfg(feature = "analyzer")]
pub mod analyzer;

pub mod transmutator;

#[cfg(feature = "lsp")]
pub mod lsp;

#[cfg(feature = "mcp")]
pub mod mcp;

use commands::{handle_in_memory, process_mode_and_handle_with_options};
use console::style;
use core::{compiled_css::CompiledCssInMemory, config::ConfigInMemory};
use indicatif::{ProgressBar, ProgressStyle};
use infrastructure::{GrimoireCssDiagnostic, LightningCssOptimizer};
use miette::GraphicalReportHandler;
use std::io::IsTerminal;
use std::path::Path;
use std::time::{Duration, Instant};

pub use commands::InitOptions;
pub use commands::build::BuildOptions;
#[cfg(feature = "analyzer")]
pub use core::SourceFile;
pub use core::build_session::{
    BuildReport, BuildSession, Cancellation, Change, ChangeSet, CompiledOutput, MemorySettings,
    SessionCounters, SessionDiagnostic, SessionLimits, SessionOptions, SessionRequest,
};
pub use core::build_summary::{BuildSummary, SpellWarning};
pub use core::css_tokens::CssTokens;
#[cfg(feature = "analyzer")]
pub use core::parser::{
    IndexedClassGroup, IndexedOccurrence, IndexedPosition, IndexedRange, IndexedSource, Parser,
};
pub use core::{GrimoireCssError, color, component, config, spell::Spell};
pub use core::{PublicationRecovery, SourceText};

/// Spell guide printed by `grimoire_css guide` and saved by `init` in `grimoire/AGENTS.md`.
pub const AGENT_REFERENCE: &str = "\
# Grimoire CSS

Write spells in the class attribute. The spell's CSS class selector matches the element that carries it.

## How spells work

A spell is one class token: area__{clause}property:value. Separate spells with spaces.
The area and clause are optional. Braces enclose the selector clause.
For more properties under one area and clause, join them with ';' and no space.
  HTML: <button class=\"md__{:hover}color:red;opacity:0.8\">Open</button>
  The build applies both properties on hover from the md breakpoint.
  For a pseudo-element: <p class=\"{::first-letter}color:red;font-weight:700\">Text</p>
Without &, the clause follows the spell's class selector. '_' is a space.
  {:hover}color:red -> .class:hover   {_a}color:red -> .class a   {>a}color:red -> .class>a
  OR: {:hover,:focus}color:red   AND: {:disabled:hover}opacity:0.5
  md__{:hover_>_a}color:red -> @media (min-width: 768px) { .class:hover > a { color: red } }
  {::after}content:'' {::after}top:0
In a clause with &, & marks the position of the spell's class selector. Give other elements plain classes.
  card ... {.card:hover_&}opacity:1 -> .card:hover .class
  State on the element with the spell: {&[data-theme=dark]}color:white -> .class[data-theme=dark]
  State on an ancestor (put the spell on the descendant):
    {[data-theme=dark]_&}color:white -> [data-theme=dark] .class
  {#more:checked~&}display:block
  With a checkbox of class switch, its label, and then a panel, put
  display:none {.switch:checked_+_label_+_&}display:block on the panel.
  This gives .switch:checked + label + .class. Preview the selector with explain.
To style a child or a later sibling, you can also put the spell on the element with the state:
  card {:hover_.icon}color:red  details {[open]_.icon}opacity:1
  input {:checked_~_.panel}display:block   {:has(#more:checked)_.panel}display:block
A class is a spell or a plain class name. There is no other syntax.
The selector #a:checked_+_& used as a class stops the build.
The build scans class attributes and other input text such as code strings.
It skips style attributes and <style> contents.

## Write spells by hand

1. Choose which HTML to serve. In <head>, link stylesheets relative to each served page.
   For a source index.html in the project root, use dist/base.css then dist/styles.css.
   If you serve only dist, set links for the copies before copying. See grimoire_css guide build.
   To inspect or edit a new config first, run grimoire_css init --auto.
   It writes grimoire/config/grimoire.config.json.
   The default dist/base.css sets border-box sizing and starts with zero margins,
   padding and border widths. It makes button backgrounds transparent.
2. Write all spells of an element at one time, including areas, states and themes.
   If a spell styles a descendant, include that descendant in each affected clause.
3. If the site has a theme, write each color that the theme changes as var(--name) from the
   start. Put \"cssVariables\" inside a \"shared\" entry.
   In the default config, use the entry for dist/base.css.
4. Run grimoire_css build. The build writes the configured stylesheets.
   If the config is missing, build detects source files and creates it.
5. Scrolls are optional. Use one to edit a repeated set of spells in one place.
   grimoire_css suggest-scrolls shows the sets that repeat.

## Spells

Separate spells with spaces. Use full CSS property names. In values and names,
encode spaces as '_' and underscores as '|_'. Keep CSS quotes and use single
quotes inside class=\"…\". Write other characters as in CSS.
  --my|_var:1 color:var(--my|_var) url(a|_b.png) font-family:'Open_Sans',_serif
  Correct:   class=\"display:flex gap:8px padding:12px_20px\"
  Incorrect: class=\"display:flex_gap:8px\"
  More: margin-top:8px color:#2563eb border:1px_solid_#e5e7eb width:calc(100%_-_8px)
  grid-template-areas:'a_b'_'c_d' content:'→' --accent:#0ea5e9 color:var(--accent)
  -webkit-line-clamp:2 color:red_!important
A spell uses a known CSS property, custom property (--name), vendor property
(-webkit-…) or config \"properties\" name. Other names before ':' form plain classes.
- area: md__gap:8px (min-width sm 640, md 768, lg 1024, xl 1280, 2xl 1536px)
  Breakpoints are mobile first. md__ starts at 768px.
  font-size:18px md__font-size:22px md__display:none
  The area in (width>=900px)__gap:8px tests the viewport width.
  To test a container's width, put container-type:inline-size on an ancestor.
  Put @container_(width>=480px)__gap:8px on the descendant.
  print__color:black (prefers-color-scheme:dark)__color:white
  An area can be a built-in name, media query in (), media type or @-rule.
  Areas nest in written order. md__@supports_(display:grid)__gap:8px
- fluid size with clamp(). font-size:mfs(16px_24px_320px_1600px)
  This grows from 16px at 320px to 24px at 1600px.
  mrs uses media rules. font-size:mrs(12px_24px_480px_1280px)
- clause: {:hover}color:#1d4ed8 {:disabled}opacity:0.5 {:focus:hover}opacity:0.8
  md__{:hover}color:red {_>_p}color:red {[aria-current]}font-weight:700 {::placeholder}color:gray
  Start a descendant with '_'. {_a}text-decoration:none {_.block|_|_item}color:red
- variable of the config: color:$brand
- color functions resolve at build time. Write percentages with or without %.
  color:g-darken(#2563eb_10) color:g-darken(#2563eb_10%) color:g-lighten(#2563eb_10) color:g-rgba(#2563eb_0.5)
  color:g-mix(#000000_#ffffff_50) color:g-invert(#000000) color:g-grayscale(#2563eb)
  In box-shadow:0_3px_12px_g-rgba(#203040_0.25), the function supplies the shadow color.
  Also: g-complement(color) g-adjust-hue(color_degrees) g-saturate g-desaturate g-opacify
  g-fade-in g-transparentize g-fade-out (color_amount), g-adjust-color g-change-color
  g-scale-color (color_name_value…). An alpha (g-rgba, g-opacify, g-fade-in, g-transparentize,
  g-fade-out) is a fraction from 0 to 1 without %. Errors show the accepted form.
- About 730 animations are built in, including fade-in, bounce and pulse.
  animation:fade-in_1s runs a built-in animation. pulse scales the element only.
  Inspect keyframes with grimoire_css explain animation:pulse_1s.
  For animation:x_1s, put @keyframes x {…} in grimoire/animations/x.css.
  Animation files accept keyframes and an optional .GRIMOIRE_CSS_ANIMATION { … } block.
  g-anim:x emits that block for the class. Set animation-name: x in custom blocks.
  Built-in blocks set animation-name.
  Disable motion with (prefers-reduced-motion:reduce)__animation:none
These stop the build: hover:color:red md:gap:8px {a}color:red
  width:calc(100%-8px) display:flex_gap:8px #a:checked_+_& {{:hover}}color:red

### Build warning examples

- a class that looks like a spell but is not one: 'colr:red' (did you mean color:red?),
  'color:' (no value), 'color:red;' (the ';' is removed), hover__color:red ({:hover} is meant)
- unknown pseudo-class ({:hoverr}) or a name continuing the class after & ({&div})
- conflicting spells or a repeated spell in one class attribute
- a split value such as margin:0 0 8px. Write margin:0_0_8px.
- a value that does not fit its property: display:flx (did you mean display:flex?)
- missing stylesheet link, no matched inputPaths, or matched inputs without spells
- class=\"…\" inside another attribute value

## Order of the rules

CSS order is independent of class order.
- Base rules first, then widths from smallest to largest, other media rules and other at-rules.
- Within an area, scrolls precede single spells. Spells without clauses come first.
  Shorthands precede the narrower properties they set.
  If these rules tie, the compiler compares the original spell texts byte by byte.
With padding:8px padding-top:0, the top padding is 0 in either class order.
The browser applies the CSS cascade, including selector specificity. Different
conditions can match at the same time. The later rule wins when the other
cascade criteria tie. Use disjoint conditions or selector specificity to express precedence.
For a base outline and a keyboard focus override, use
  <button class=\"outline:none {:focus-visible}outline:2px_solid_currentColor\">Continue</button>
The focus-visible selector has greater specificity.
Keyboard focus can match both :focus and :focus-visible. A :focus rule with
the same specificity can compete with the focus-visible rule.
The conflict warning compares the same property, area and clause in one class attribute.

## Build messages

Errors stop the build. Warnings flag suspicious classes, conflicts, split values,
missing inputs or missing stylesheet links. See grimoire_css guide advanced for examples.

Link checks use the configured HTML inputs.

### Clean release builds that copy HTML

If you serve only dist, set hrefs for the delivered pages and copy the HTML unchanged.
Use styles.css from dist/index.html and ../styles.css from dist/rooms/index.html.
Use the same prefixes for base.css if you include the reset.
If you also serve the sources, adjust links in the copies as needed.

Set inputPaths to the copies so the build reads their spells and checks their links.
  {\"inputPaths\": [\"dist/index.html\", \"dist/rooms/index.html\"], \"output\": \"dist/styles.css\"}
Copy the HTML files before running grimoire_css build.

## Config: grimoire/config/grimoire.config.json

- \"projects\": [{\"inputPaths\": [\"*.html\"], \"output\": \"dist/styles.css\"}]
  inputPaths accepts paths and globs. An output ending in '/' writes one file per input.
  Give each project a \"projectName\" when using multiple projects.
  \"excludeImplicitInputs\": true (init --auto sets it) skips hidden files, node_modules and links.
- \"shared\": [{\"output\": \"dist/base.css\", \"reset\": true}]. init writes this entry.
  The Preflight reset clears margins, padding, borders and list markers.
  A shared file can always include \"styles\": [\"spell\", …].
- \"critical\": [{\"fileToInlinePaths\": [\"index.html\"], \"styles\": [\"display:grid\"]}]
  Inlines <style data-grimoire-critical-css> in the matching page heads.
  Also accepts \"reset\" and \"cssVariables\".
- \"variables\": {\"brand\": \"#2563eb\"}. Use: color:$brand
- Top-level \"scrolls\": [{\"name\": \"chip\", \"spells\": [\"padding:4px\", \"color:$\"]}]. Use: chip:#333
  Separate arguments with '_'. Use a bare name for a scroll without arguments.
  $ takes the next argument, even within a spell such as \"padding:$_$\".
  $1 and $2 select argument positions. $name refers to a config variable.
  Argument markers occur at the start of a value or after '_', '(' or ','.
  {\"name\": \"tag\", \"spells\": [\"padding:$\", \"color:$\"]}. Use tag:4px_#333.
  Scrolls accept areas and clauses. md__chip:#333 {:hover}chip:#333
  \"extends\": [\"chip\"] prepends the inherited spells.
  {\"name\": \"box\", \"spells\": [], \"spellsByArgs\": {\"0\": [\"padding:4px\"], \"1\": [\"padding:$\"]}}
  \"spellsByArgs\" adds spells for the argument count. \"spells\" always apply. Use box box:8px.
- \"properties\": [\"my-prop\"]: your own names of properties. Use: my-prop:1
- \"areas\": {\"tablet\": \"(width>=900px)\"}: your own names of areas. Use: tablet__gap:8px
  A key sm, md, lg, xl or 2xl replaces that width. If a name equals a BEM block,
  classes such as block__name:value become spells.
- \"clauses\": {\"dark\": \"[data-theme=dark]_&\"}: your own names of clauses.
  Use: {$dark}color:white {$dark:hover}color:white. Text after the name joins the value.
- A --name that a CSS file in \"styles\" or \"cssVariables\" declares is a token: write
  padding:$space-2 and the CSS gets var(--space-2), so themes work. g-* and mfs take the
  value at build time and need a token that the CSS sets once; a later override of it
  in JS or other CSS does not change them. One name, one place.
- \"tokens\": \"warn\" (or \"error\"): the token mode. Colors, and lengths of padding, margin,
  gap, font-size and border-radius, must be $name: color:$brand, not
  color:#1d4ed8. 0, 1px and var(--x) pass. Details: {\"level\", \"also\", \"except\"}.
- In shared \"cssVariables\", map selectors to values. {\":root\": {\"bg\": \"#fff\"},
  \"[data-theme=dark]\": {\"bg\": \"#111\"}}
  For a system theme, nest selectors in \"@media (prefers-color-scheme: dark)\": {\":root\": {\"bg\": \"#111\"}}.
  Use background-color:var(--bg).
- \"optimize\": true applies build --optimize every time. Targets come from .browserslistrc
  or default to Safari 16.4, Chrome 111 and Firefox 128.
- \"lock\": true tracks CSS outputs for removal when the build no longer produces them.

## Commands

- grimoire_css init [--auto] [--tokens] creates the config and grimoire/AGENTS.md. The default config enables the shared reset.
  --auto fills inputPaths with detected sources. --tokens adds grimoire/tokens.css (a scale: $space-2, $text-sm,
  $radius-md) and \"tokens\": \"warn\".
- grimoire_css build [--watch] [--optimize] [--dry-run] compiles spells. --optimize minifies CSS.
  --dry-run runs the build with the same messages and writes no file.
  --watch rebuilds on change. Use --watch --poll to force polling. init and build reject unknown options.
- Preview: grimoire_css explain <spell>: show the CSS of a spell and the spells of a scroll.
- grimoire_css suggest-scrolls [--top N]: the sets of spells that repeat (JSON). Also the colors and
  lengths written as literals: those that repeat (--min-uses N, default 3) and those that a token has.
- grimoire_css transmute --content '<css>' (or --paths <files>): make spells from CSS (JSON).
- grimoire_css draft <file>: publish ordinary CSS for a flat HTML project.
  Draft creates its own config. See grimoire_css draft --help for setup.
- JSON inspection commands include lint (diagnostics), stats (use counts), index (spells, scrolls and locations),
  refs <name> (locations of a spell or scroll), list scrolls, list vars, list areas, list clauses and config (resolved config).
  lint checks each class on its own. For conflicting spells, class placement, split values
  and stylesheet links, run build --dry-run.
- grimoire_css guide prints this guide. build uses the current folder.
  explain, suggest-scrolls and the JSON inspection commands require an existing project config.
  Use --root <dir> to select a project.
";

const DRAFT_HELP: &str = concat!(
    include_str!("draft_help.txt"),
    "\nDraft manages its generated config, animation files and the two stylesheets.
Keep the draft source available for regeneration. The ownership lock is
local to this project directory. Draft uses native ownership on Unix.
"
);

const INIT_HELP: &str = "\
Usage: grimoire_css init [--auto] [--tokens]

Create the project config and spell guide. The default config enables the shared reset.
The build writes the configured stylesheets.
Use --auto to detect the source files. Use --tokens to add grimoire/tokens.css, a scale
of spacing, text sizes and radii, and to turn on the token mode.
Read the guide with grimoire_css guide.
";

const BUILD_HELP: &str = "\
Usage: grimoire_css build [--optimize | --watch]

Compile the spells in the current project. Use --optimize to minify the CSS
or --watch to rebuild on changes. Read the spell syntax with grimoire_css guide.
Use --watch --poll to force polling.
";

const GUIDE_HELP: &str = "\
Usage: grimoire_css guide [topic]

With no topic, print the full handbook.
  quick      core spell syntax, manual setup and cascade
  advanced   extra syntax after quick (color functions, animations and rejected forms)
  spells     complete spell topic (includes quick and advanced)
  build      build messages and copied HTML
  config     project configuration, themes, variables and scrolls
  commands   command reference
  tailwind   the Tailwind CSS forms and the spells for them
  frameworks spells in Svelte, Jinja2, Nunjucks and other template languages
";

/// `grimoire_css guide frameworks`. It is not a part of the handbook.
const FRAMEWORKS_GUIDE: &str = "\
# Spells in template languages

A spell must reach the page as one class, byte for byte. Most template languages keep it:
Vue, JSX, Angular, Astro, Handlebars and Liquid need no change. Two cases need another form.

## Svelte: a clause in a literal class

Svelte reads '{' in class=\"…\" as code. A spell without a clause is not affected.
Write a spell with a clause as a string:
  <a class={\"{:hover}color:red\"}>
  <a class={['display:flex', '{:hover}color:red']}>
  <a class={active && '{:hover}color:red'}>
Do not write <a class=\"{:hover}color:red\">. The build warns about it in a .svelte file.

## Jinja2, Nunjucks, Twig: a clause that starts with '#'

'{#' starts a comment in these languages. Put the class value in a raw block:
  <p class=\"{% raw %} {#more:checked~&}display:block {% endraw %}\">
Keep the spaces: the spell must be a whole class in the source file.
Or start the clause with another selector:
  <p class=\"{:is(#more):checked~&}display:block\">
The build warns about a spell that starts with '{#' in .jinja, .jinja2, .j2, .njk and .twig files.
A .html file gets no warning: the build does not know which engine renders it.

Twig, Blade, ERB and Pug are not tested.
";

/// `grimoire_css guide tailwind`. It is not a part of the handbook, so the handbook
/// does not grow. A test builds the spell of each row that has `=>`.
const TAILWIND_GUIDE: &str = "\
# From Tailwind CSS to Grimoire CSS

A Tailwind class names a utility. A spell is the CSS itself: [area__][{clause}]property:value.
'_' is a space. Each row is a Tailwind form and the spell for it.

## Variants

  md:hover:underline          =>  md__{:hover}text-decoration:underline
  first:mt-0                  =>  {:first-child}margin-top:0
  odd:opacity-50              =>  {:nth-child(odd)}opacity:0.5
  has-[:checked]:font-bold    =>  {:has(:checked)}font-weight:700
  data-[state=open]:block     =>  {[data-state=open]}display:block
  aria-expanded:font-bold     =>  {[aria-expanded=true]}font-weight:700
  [&>svg]:w-4                 =>  {>svg}width:16px
  group-hover:opacity-100     =>  {.group:hover_&}opacity:1
  peer-checked:block          =>  {.peer:checked_~_&}display:block
  dark:text-white             =>  {[data-theme=dark]_&}color:white
  dark:text-white (system)    =>  (prefers-color-scheme:dark)__color:white
  print:hidden                =>  print__display:none
  motion-reduce:animate-none  =>  (prefers-reduced-motion:reduce)__animation:none
  supports-[display:grid]:grid  =>  @supports_(display:grid)__display:grid
  @md:flex                    =>  @container_(width>=28rem)__display:flex
  !block                      =>  display:block_!important

One prefix can set several properties. Join them with ';':
  md:hover:underline md:hover:opacity-80  =>  md__{:hover}text-decoration:underline;opacity:0.8

## Your own names

Name a clause or an area once in the config, then use the name:
  \"clauses\": {\"group-hover\": \".group:hover_&\", \"peer-checked\": \".peer:checked_~_&\",
              \"dark\": \"[data-theme=dark]_&\"}
  \"areas\": {\"tablet\": \"(width>=900px)\", \"motion-reduce\": \"(prefers-reduced-motion:reduce)\"}

  group-hover:opacity-100     =>  {$group-hover}opacity:1
  peer-checked:block          =>  {$peer-checked}display:block
  dark:hover:text-white       =>  {$dark:hover}color:white
  a custom screen             =>  tablet__gap:16px
  motion-reduce:animate-none  =>  motion-reduce__animation:none

## Scale and tokens

Grimoire CSS has no built-in scale. grimoire_css init --tokens writes a starting scale to
grimoire/tokens.css. A spell reads a token as $name, and the CSS gets var(--name):
  p-4                         =>  padding:$space-4
  gap-2                       =>  gap:$space-2
  text-lg                     =>  font-size:$text-lg
  rounded-lg                  =>  border-radius:$radius-md
An arbitrary value needs no brackets: p-[13px] is padding:13px. With \"tokens\": \"warn\" in the
config, a color or a spacing length that is not a token gives a warning.

## Components

@apply and component classes are scrolls. Put the spells in \"scrolls\" in the config:
  {\"name\": \"btn\", \"spells\": [\"padding:$space-2_$space-4\", \"border-radius:$radius-md\"]}
  a component class           =>  btn
  md:btn                      =>  md__btn
  @layer components           =>  @layer_components__display:flex

## What Grimoire CSS does not have

- A color palette. Put your colors in a CSS file as --name values and write color:$name.
- Plugins. A scroll or your own property name in \"properties\" covers a reused set.
- A class sorter. It is not needed: the order of classes does not change the CSS.
";

const ADVANCED_SPELLS_START: &str = "- color functions resolve at build time.";
const SPELL_ORDER_HEADING: &str = "## Order of the rules\n";

fn guide_topic(topic: &str) -> Option<&'static str> {
    let [build, config, commands] = ["## Build messages\n", "## Config: ", "## Commands\n"]
        .map(|heading| AGENT_REFERENCE.find(heading).expect("handbook heading"));
    match topic {
        "spells" => Some(&AGENT_REFERENCE[..build]),
        "advanced" => {
            let start = AGENT_REFERENCE
                .find(ADVANCED_SPELLS_START)
                .expect("color functions in the handbook");
            let end = AGENT_REFERENCE
                .find(SPELL_ORDER_HEADING)
                .expect("cascade section in the handbook");
            Some(&AGENT_REFERENCE[start..end])
        }
        "build" => Some(&AGENT_REFERENCE[build..config]),
        "config" => Some(&AGENT_REFERENCE[config..commands]),
        "commands" => Some(&AGENT_REFERENCE[commands..]),
        "tailwind" => Some(TAILWIND_GUIDE),
        "frameworks" => Some(FRAMEWORKS_GUIDE),
        _ => None,
    }
}

fn print_quick_guide() {
    let spells = guide_topic("spells").expect("spell topic");
    let (mut core, advanced) = spells
        .split_once(ADVANCED_SPELLS_START)
        .expect("color functions in the handbook");
    let (_, cascade) = advanced
        .split_once(SPELL_ORDER_HEADING)
        .expect("cascade section in the handbook");
    // Keep extended examples in the full spell topic. Derive quick from the
    // same grammar and workflow text.
    for (examples, resume) in [
        ("  md__{:hover_>_a}color:red ->", "In a clause with &"),
        (
            "  {#more:checked~&}display:block",
            "A class is a spell or a plain class name.",
        ),
        ("- fluid size with clamp().", "- clause:"),
    ] {
        let (essential, details) = core.split_once(examples).expect("examples in the handbook");
        let next = details.find(resume).expect("rule following the examples");
        print!("{essential}");
        core = &details[next..];
    }
    print!(
        "{}\n\n{SPELL_ORDER_HEADING}{cascade}For color functions, animations and rejected forms, run grimoire_css guide advanced.\nFor configuration, themes and scrolls, run grimoire_css guide config.\nFor more selector examples and fluid sizing, run grimoire_css guide spells.\n",
        core.trim_end()
    );
}

/// Workflows, commands, and the guide pointer printed by `--help`.
pub const CLI_HELP: &str = "\
Grimoire CSS compiles spells in your source files into CSS.

Usage: grimoire_css <command>
  draft PATH [--variables PATH]   generate and build a project from a CSS draft
  init [--auto] [--tokens]   create the project config and spell guide
  build [--watch] [--optimize] [--dry-run]   compile spells into CSS
  guide [topic]   print the handbook or one topic
  explain <spell>...    preview: show the CSS of a spell or expand a scroll
  suggest-scrolls [--top N]   find repeated sets of spells (JSON)
  lint | index | refs <q> | stats | list scrolls|vars|areas|clauses | config   (JSON)
  transmute | -h, --help | -V, --version

explain, suggest-scrolls and the JSON inspection commands require an existing project config.

Manual spell authoring
Start with grimoire_css guide quick for setup, core spell syntax and cascade.
Add grimoire_css guide advanced for color functions, animations and rejected forms.
Guide topics are quick, advanced, spells, build, config, commands, tailwind and frameworks.
Alternatively, grimoire_css guide spells covers both quick and advanced in one topic.
Run grimoire_css guide --help for topic descriptions.
The full reference is available from grimoire_css guide and grimoire/AGENTS.md.
The default config enables the shared reset. The build writes the configured stylesheets.

For the CSS draft workflow, run grimoire_css draft --help.
";

static GRIMM_CALM: &str = " |(• ε •)|";
static GRIMM_HAPPY: &str = " ヽ(• ε •)ﾉ";
static GRIMM_CURSED: &str = " |(x ~ x)|";
static GRIMM_CASTING: [&str; 8] = [
    GRIMM_CALM,
    " (|¬ヘ¬)|",
    " \\(°o°)/",
    " (∩¬ロ¬)⊃━▪ ～",
    " (∩¬ロ¬)⊃━▪ ～·",
    " (∩¬ロ¬)⊃━▪ ～·•",
    " (∩¬ロ¬)⊃━▪ ～·•●",
    GRIMM_HAPPY,
];

/// Builds the project rooted at `root` and returns what was written and what to check.
pub fn build(root: &Path) -> Result<BuildSummary, GrimoireCssError> {
    build_with(root, &BuildOptions::default())
}

/// Builds the project rooted at `root` with explicit options.
pub fn build_with(root: &Path, options: &BuildOptions) -> Result<BuildSummary, GrimoireCssError> {
    commands::build::build(root, "build", *options)
}

/// Initializes the project rooted at `root` without inputs, as CLI `init`.
pub fn init(root: &Path) -> Result<(), GrimoireCssError> {
    init_with(root, &InitOptions::default())
}

/// Initializes the project rooted at `root` with explicit options; `auto` writes the inputs it finds.
pub fn init_with(root: &Path, options: &InitOptions) -> Result<(), GrimoireCssError> {
    commands::init_project(root, "init", *options).map(|_| ())
}

/// Compiles in-memory sources once (no filesystem); see [`BuildSession`] for incremental use.
pub fn build_in_memory(
    config: &ConfigInMemory,
) -> Result<Vec<CompiledCssInMemory>, GrimoireCssError> {
    let css_optimizer = LightningCssOptimizer::new_from(
        config.browserslist_content.as_deref().unwrap_or_default(),
    )?;

    handle_in_memory(config, &css_optimizer)
}

/// Copies the messages queued on this thread without clearing them.
pub fn get_logged_messages() -> Vec<String> {
    buffer::read_messages()
}

/// The name of the command for messages: the file name of `executable` without `.exe`.
pub(crate) fn program_name(executable: Option<&String>) -> &str {
    executable
        .and_then(|path| Path::new(path).file_name())
        .and_then(|name| name.to_str())
        .map_or("grimoire_css", |name| {
            name.strip_suffix(std::env::consts::EXE_SUFFIX)
                .unwrap_or(name)
        })
}

/// Runs a CLI command with the executable name as the first argument.
/// Prints progress and diagnostics. For programmatic use, call [`build`],
/// [`init`], [`build_in_memory`] or [`BuildSession`] directly.
///
/// # Errors
///
/// Returns an error for invalid arguments or a failed command.
///
/// ```
/// grimoire_css_lib::run_cli(vec!["grimoire_css".into(), "--version".into()])?;
/// # Ok::<(), grimoire_css_lib::GrimoireCssError>(())
/// ```
pub fn run_cli(args: Vec<String>) -> Result<(), GrimoireCssError> {
    let bin_name = program_name(args.first());

    // Agents, CI and pipes get plain output without banner, art or spinner.
    let plain = !std::io::stdout().is_terminal();

    if args.get(1).is_some_and(|a| a == "--version" || a == "-V") {
        println!("{bin_name} {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    // `init --help` asks about the command; it must not run it.
    if args.get(1).is_some_and(|a| a == "help")
        || args.iter().skip(1).any(|a| a == "--help" || a == "-h")
    {
        let help = match args.get(1).map(String::as_str) {
            Some("draft") => DRAFT_HELP,
            Some("init") => INIT_HELP,
            Some("build") if args.iter().skip(2).any(|arg| arg == "--watch") => {
                commands::watch::HELP
            }
            Some("build") => BUILD_HELP,
            Some("guide") => GUIDE_HELP,
            _ => CLI_HELP,
        };
        print!("{help}");
        return Ok(());
    }

    if args.get(1).is_some_and(|a| a == "guide") {
        let guide = match &args[2..] {
            [] => Some(AGENT_REFERENCE),
            [topic] if topic == "quick" => {
                print_quick_guide();
                return Ok(());
            }
            [topic] => guide_topic(topic),
            _ => None,
        };
        if let Some(text) = guide {
            print!("{text}");
            return Ok(());
        }
        let message = format!(
            "guide takes one topic: quick, advanced, spells, build, config, commands, tailwind, frameworks. Run {bin_name} guide --help for descriptions."
        );
        eprintln!("{bin_name} guide: error\n  x {message}");
        return Err(GrimoireCssError::InvalidInput(message));
    }

    if let Some(result) = commands::process_machine_readable_mode(&args) {
        return result;
    }

    if args.iter().any(|arg| arg == "--watch") {
        return commands::watch::run_cli(&args).map_err(|error| {
            eprintln!("Error: {error}");
            error
        });
    }

    // Build and init take only their own options; another one stops them before any work.
    if let Some(mode) = args.get(1) {
        let allowed: &[&str] = match mode.as_str() {
            "build" => &["--optimize", "--dry-run"],
            "init" => &["--auto", "--tokens"],
            _ => &[],
        };
        if matches!(mode.as_str(), "build" | "init")
            && let Some(unknown) = args[2..]
                .iter()
                .find(|arg| !allowed.contains(&arg.as_str()))
        {
            let takes = if mode == "build" {
                "--optimize, --dry-run or --watch"
            } else {
                "--auto or --tokens"
            };
            let message = format!("Unknown option for {mode}: {unknown}. {mode} takes {takes}.");
            eprintln!("{bin_name} {mode}: error\n  x {message}");
            return Err(GrimoireCssError::InvalidInput(message));
        }
    }

    if args.len() < 2 && plain {
        println!("{bin_name}: no mode provided\n");
        print!("{CLI_HELP}");
        return Err(GrimoireCssError::InvalidInput("No mode provided".into()));
    }

    if plain {
        return run_plain_cli(&args, bin_name);
    }

    println!();

    println!(
        "{}  Ritual initiated",
        style(" Grimoire CSS ").white().on_color256(55).bright(),
    );

    if args.len() < 2 {
        let message = format!(
            "{}  {} ",
            style(" Cursed! ").white().on_red().bright(),
            format_args!("No mode provided")
        );

        println!();
        println!("{GRIMM_CURSED}");
        println!();
        println!("{message}");
        println!();
        print!("{CLI_HELP}");

        return Err(GrimoireCssError::InvalidInput(message));
    }

    println!();

    let pb = ProgressBar::new_spinner();
    pb.set_style(ProgressStyle::default_spinner().tick_strings(&GRIMM_CASTING));
    pb.set_draw_target(indicatif::ProgressDrawTarget::stdout_with_hz(10));
    if !pb.is_hidden() {
        pb.enable_steady_tick(Duration::from_millis(220));
    }

    let start_time = Instant::now();

    let mode = args[1].as_str();

    let cli_options = commands::CliOptions {
        optimize: mode == "build" && args.iter().any(|a| a == "--optimize"),
        dry_run: mode == "build" && args.iter().any(|a| a == "--dry-run"),
        auto: mode == "init" && args.iter().any(|a| a == "--auto"),
        tokens: mode == "init" && args.iter().any(|a| a == "--tokens"),
    };

    // Proceed with the main function, passing the first argument (mode)
    let current_dir = std::env::current_dir()?;
    match process_mode_and_handle_with_options(mode, &current_dir, cli_options) {
        Ok(_) => {
            pb.finish_and_clear();

            print!("\r\x1b[2K{GRIMM_HAPPY}  Spells cast successfully.\n");

            let duration = start_time.elapsed();

            output_saved_messages();

            println!();

            println!(
                "{}",
                style(format!(
                    "{}",
                    style(format!(" Enchanted in {duration:.2?}! "))
                        .white()
                        .on_color256(55)
                        .bright(),
                ))
            );

            println!();

            Ok(())
        }
        Err(e) => {
            pb.finish_and_clear();
            print!("\r\x1b[2K{GRIMM_CURSED}\n");

            println!();
            println!("{}", style(" Cursed! ").white().on_red().bright());
            println!();

            let diagnostic: GrimoireCssDiagnostic = (&e).into();
            let mut out = String::new();
            GraphicalReportHandler::new()
                .render_report(&mut out, &diagnostic)
                .unwrap();
            println!("{out}");

            Err(e)
        }
    }
}

/// Plain CLI run for non-terminal stdout: a status line, build messages and, on
/// failure, the diagnostic without box drawing or color.
fn run_plain_cli(args: &[String], bin_name: &str) -> Result<(), GrimoireCssError> {
    let start_time = Instant::now();
    let mode = args[1].as_str();
    let cli_options = commands::CliOptions {
        optimize: mode == "build" && args.iter().any(|a| a == "--optimize"),
        dry_run: mode == "build" && args.iter().any(|a| a == "--dry-run"),
        auto: mode == "init" && args.iter().any(|a| a == "--auto"),
        tokens: mode == "init" && args.iter().any(|a| a == "--tokens"),
    };
    let current_dir = std::env::current_dir()?;
    let result = process_mode_and_handle_with_options(mode, &current_dir, cli_options);
    match &result {
        Ok(()) => println!("{bin_name} {mode}: ok ({:.2?})", start_time.elapsed()),
        Err(_) => println!("{bin_name} {mode}: error"),
    }
    for msg in get_logged_messages() {
        println!("- {msg}");
    }
    if let Err(e) = &result {
        println!("{}", e.report());
    }
    result
}

fn output_saved_messages() {
    let messages = get_logged_messages();

    if !messages.is_empty() {
        println!();
        for msg in &messages {
            println!("  • {msg}");
        }
    }
}
