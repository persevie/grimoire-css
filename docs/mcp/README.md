# Grimoire CSS MCP

Use the local MCP server to inspect a project, preview CSS, validate spells
and write stylesheets from an editor or coding agent. The server ships with
Grimoire CSS 2.0.0 when you enable the `mcp` feature.

## What the server works on

You start the server with one project directory, and every request works on
that project until the server stops. The server reads spells, the config and
build rules exactly as the CLI does, so both give the same results.

See the [tool and resource reference](tool-surface.md) for inputs and file
writes. The server uses the
[MCP 2025-11-25 protocol](https://modelcontextprotocol.io/specification/2025-11-25)
over standard input and output.

## Build and connect

You need an MCP client that supports local stdio servers and the
`grimoire_css_mcp` executable. The executable includes the CSS engine; it does
not require a separate `grimoire_css` CLI, Node.js, an NPM package, or a hosted
service. Ordinary CSS builds can continue without MCP.

Choose one installation method:

- **Release download:** select the asset for your operating
  system and CPU from the [v2.0.0 release](https://github.com/persevie/grimoire-css/releases/tag/v2.0.0).
  On macOS/Linux, grant the downloaded file execute permission with
  `chmod +x /absolute/path/to/downloaded-binary`. Use that file's actual name in
  the client configuration, or rename it to `grimoire_css_mcp`.
- **Cargo:** requires Rust 1.100.1 or newer. Run
  `cargo install grimoire_css --locked --features mcp --bin grimoire_css_mcp`.
  The executable is placed in Cargo's installation `bin` directory, normally
  `~/.cargo/bin` (`%USERPROFILE%\.cargo\bin` on Windows).
- **A source checkout:** requires Rust 1.100.1 or newer. Build from the repository root:

```bash
cargo build --locked --release --features mcp --bin grimoire_css_mcp
```

The local build produces `target/release/grimoire_css_mcp` (`.exe` on Windows).
Alternatively, install this checkout into Cargo's `bin` directory with
`cargo install --path . --locked --features mcp --bin grimoire_css_mcp`.

Release asset names are:

| Platform | Asset |
|---|---|
| Linux x64 | `grimoire_css_mcp-linux-x64` |
| macOS Intel | `grimoire_css_mcp-darwin-x64` |
| macOS Apple Silicon | `grimoire_css_mcp-darwin-arm64` |
| Windows x64 | `grimoire_css_mcp-win32-x64.exe` |

Configure your client to launch the executable with an absolute project root.
Clients that accept an `mcpServers` JSON configuration can use the following;
other clients expose equivalent command and argument fields in their settings:

```json
{
  "mcpServers": {
    "grimoire-css": {
      "command": "/absolute/path/to/grimoire_css_mcp",
      "args": ["--root", "/absolute/path/to/project"]
    }
  }
}
```

On Windows, include `.exe` and escape backslashes in JSON, for example
`"command": "C:\\Tools\\grimoire_css_mcp.exe"`. The root must be the project
directory, not the executable's directory or the `grimoire/config` subdirectory.
Restart or reload the MCP connection after changing its configuration. The
client starts the process automatically; no separate terminal process, network
port, or Grimoire API key is needed.

The command uses newline-delimited JSON-RPC over stdio. It writes only MCP
messages to stdout. The tool schemas contain no root override, so the agent
cannot switch projects after launch.

Relative configuration paths are resolved against the selected project root,
independently of the launcher's working directory. This includes project input
globs, shared CSS output and source files, and critical CSS source and target
files. Absolute inputs must remain inside the allowed project root; outside-root paths
are rejected. The same path resolution is
used by the CLI and public Rust APIs; the server does not change process cwd.

If a scroll inherits from itself, directly or indirectly, initialization
and builds report the cycle and leave the configuration intact. Fix the
cycle and retry in the same session.

## First session

1. Read `grimoire://components` for the property catalog. If the project
   has no config, run `grimoire_init` and review the detected inputs and
   outputs. Use `grimoire_config_summary` to inspect project settings.
2. Preview a spell with `grimoire_explain` or check several with
   `grimoire_validate_spells`. For example, send
   `{"tokens":["display:flex","padding:16px"]}`.
3. After config changes, run `grimoire_validate_config`. When you want to verify
   and build the project, run `grimoire_check_project`; it writes build outputs.
4. For migration, preview with `grimoire_transmute_css`, then explicitly request
   `grimoire_import_css` to install the generated Scrolls. The source classes
   must be present in configured input files to produce CSS in the build.

An import request for a supported rule can use:

```json
{
  "content": ".button { color: red; }",
  "import_name": "buttons"
}
```

This creates `grimoire/config/grimoire.buttons.scrolls.json` after validation,
then checks and builds the project. Existing imports require explicit
`"replace": true`. Inspect `structuredContent.data.valid`, not only the absence
of a protocol error. Domain errors use `isError: true` with
`structuredContent.error`; a completed validation can return `valid: false`.

You can ask in natural language: “Use Grimoire CSS MCP to inspect my config,
validate the proposed Spells, and build the project.” The agent makes the tool
calls; you do not need to send JSON-RPC messages manually.

## Troubleshooting

- **Executable not found:** use an absolute `command` path. A desktop client's
  PATH may differ from your terminal's PATH. Include `.exe` on Windows.
- **Permission denied or incompatible executable:** check execute permission on
  macOS/Linux and choose the asset matching your OS and CPU.
- **The process appears idle in a terminal:** this is expected for stdio. It
  waits for MCP requests; let your client launch and communicate with it.
- **Missing configuration:** verify `--root` and initialize that project. The
  standard config lives at `<root>/grimoire/config/grimoire.config.json`.
- **Empty build output:** check configured `inputPaths` and that your HTML/source
  files contain the Spell or Scroll class. Installing a Scroll definition alone
  does not add its class to component markup.
- **Import rejected:** read the conversion or validation diagnostic and the
  migration limits below. Unsupported input is not partially imported.

## Mandatory agent verification

The initialize instructions and `grimoire://primer` require agents to:

1. validate every proposed spell with `grimoire_validate_spells`;
2. validate every created or modified config with `grimoire_validate_config`;
3. run `grimoire_check_project` after project changes;
4. avoid claiming completion unless the relevant report has `valid: true`.

`grimoire_check_project` performs schema and engine config validation, checks
all indexed project spells, requires a clean lint result, and invokes the real
filesystem build. It can therefore write the configured build outputs.

Interpret `valid` according to the tool that returned it.

- `grimoire_validate_spells.valid` means every supplied token was accepted and
  compiled by the real project-aware engine;
- `grimoire_validate_config.valid` means the main config and every discovered
  external Scroll/variable file match the official JSON Schema and load through
  the real config API;
- `grimoire_check_project.valid` means config and indexed spells are valid,
  lint has no errors or warnings, and the real build succeeded.
- `grimoire_transmute_css.valid` means the canonical CSS conversion completed
  and every generated spell was accepted by the current project-aware engine.
- `grimoire_import_css.valid` additionally means the external scroll file was
  installed and the complete project check passed. Failed verification restores
  the import file; generated build outputs follow normal build semantics.

These checks prove Grimoire CSS correctness, not visual fidelity to a user's
design intent.

## Migration limits

Start each selector with a class. The converter supports media queries,
including nested lists, `@supports`, `@container` and named `@layer` blocks.
Anonymous layers, `@keyframes` and `@import` stop conversion. Keep those rules
in a shared stylesheet. Use full CSS property names. The converter rejects
unsupported properties and the engine-specific `g-anim` property.
See [Convert CSS to scrolls](../transmutator-contract.md).

The leading class must also be usable as a plain Scroll name by the engine.
Rename classes such as `a__b` before migration; incompatible names
are rejected before writing. Literal underscores in selector suffixes and values
are preserved with CSS escapes. Identical declarations retain their last cascade position.
Function-like CSS data is also preserved: text containing `mfs(...)` or `mrs(...)`
and custom-property values containing `g-invert(...)` are not evaluated as
Grimoire calls during migration. Explicit Grimoire function calls still work normally.
Migrated `animation` and `animation-name` references also keep their original
names without importing Grimoire keyframes; keep the original keyframe stylesheet
connected. Standard property names such as `COLOR` are normalized to lowercase,
while supported custom-property names retain their case. Custom-property names
that the Spell parser cannot preserve, such as `--foo\=bar`, `--foo__bar`, or
`--цвет`, reject the conversion before writing; keep these in `shared.styles`.

Conversions that may depend on order between different Scrolls are rejected with
both selectors, source lines and conflicting declarations. This includes conflicts
across input files. The analysis is conservative about shorthands, logical/vendor
properties and selector/media overlap. Keep order-dependent CSS as an original
file connected through `shared.styles`; include that shared output stylesheet in
the application at the intended cascade position. Ordinary Scroll behavior is
unchanged. The check covers the submitted CSS, not its order relative to other
stylesheets or existing project Scrolls.

File imports reject source-relative URLs before writing, including URL strings in
`image-set()`. Use absolute or root-relative asset URLs; local fragment references
are supported. Inline input retains output-relative URL semantics. Unicode and
escaped whitespace inside CSS identifiers are preserved.

Migration preserves literal dollar signs and accepts empty CSS custom properties.
If a generated CSS component would instead invoke an existing or newly imported
Scroll, preview/import returns a conflict error before writing. Rename the
conflicting Scroll; the engine's existing Scroll precedence is preserved.
Replacement validates against the Scrolls that remain after replacing the file.

Quoted spell values are compiled directly without passing through an HTML
attribute. Cyclic Scroll inheritance returns an engine error. Browserslist I/O
errors return a failed build result and allow the import file to be restored.

## Version 2 migration and scope

See [migration and API compatibility](../../MIGRATION.md) before replacing v1.
The current ownership manifest replaces the old path-only lock; migrate its
known generated files explicitly. Conflicts, changed artifacts and failed
critical HTML feedback are errors rather than successful partial output.
The server reports engine version 2.0.0 during initialization. Use full CSS
property names. The `grimoire_shorten` tool has been removed. MCP analyzes
saved project files. Use the LSP server for unsaved editor changes.
