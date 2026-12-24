# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

This file is auto-generated from per-version entries in `releases/changelog/`.
Do not edit it manually — edit the corresponding entry and run `bash scripts/generate_docs.sh`.
Release dates are set in the per-version entries. Older entries without an explicit date use their Git tag date.

## [Unreleased]

(no unversioned changes recorded)

## [v2.0.0] - 2026-12-24

> Full release notes: [releases/v2.0.0.md](./releases/v2.0.0.md)

### Added

- Group declarations under one condition, for example `md__{:hover}color:navy;opacity:0.8`. Each property participates in conflict checks.
- Define reusable breakpoints and selectors in `areas` and `clauses`. Inspect them with `list areas` and `list clauses`. Project widths can override built-in breakpoints.
- Start a new project with `init --tokens` to create a spacing, type and radius scale in `grimoire/tokens.css` and enable token warnings.
- Reference CSS custom properties from shared and critical styles or `cssVariables` with `$name`. Use `$(name)` before a suffix. In-memory clients can load tokens with `CssTokens::from_styles`.
- Set `tokens` to `warn` or `error` to flag color and length literals. Use `also` and `except` to customize the checked properties. Token checks are off by default.
- Find repeated values and matching tokens with `suggest-scrolls`. The JSON result includes `repeated_values` and `use_variable` when matches exist.
- Check a configured build without writing files with `build --dry-run`. Build warnings and lint results share diagnostic codes, including `invalid_value` for errors such as `display:flx`.
- Use `guide frameworks` for template syntax, `guide tailwind` for class mappings and `guide quick` for a short introduction. Build diagnostics flag conflicting Svelte and template delimiters.
- Generate flat HTML projects with `draft`. Convert supported `@container`, `@supports` and named `@layer` blocks with `transmute`.
- Reuse in-memory state with `BuildSession` and `AnalysisSession`. The language server tracks document versions and UTF-16 ranges and discards stale or cancelled replies.
- Watch files through native events on standard macOS builds, with automatic polling fallback and an explicit `--watch --poll` option.
- Install the CLI from npm with `npm i -D @persevie/grimoire-css`; npm selects the native binary for the platform without an install script. The Vite plugin `@persevie/vite-plugin-grimoire-css` runs the CLI for Vite 7 and 8.

### Changed

- Spells use `property:value`, full CSS property names and braced selector clauses. Run inspection commands at the top level.
- Configure project and shared destinations with `output`. Group `cssVariables` by selector. See the [migration guide](https://github.com/persevie/grimoire-css/blob/main/MIGRATION.md) for configuration and Rust API changes.
- Builds, Analyzer, LSP and MCP share a parser and index. Each in-memory source has a separate identity. Source and context order are deterministic.
- Builds read and scan files on up to seven threads by default. `GRIMOIRE_CSS_JOBS` sets a lower count; `1` builds on one thread. In 1.x parallel builds were opt-in.
- Undefined variable or clause names, misplaced scroll arguments and missing length units stop the build. Optimization no longer silently adds pixels to `padding:12`.
- Ownership manifests replace path-only cleanup. Builds stage outputs and replace each file atomically. Sessions remove unchanged owned CSS after deletion or rename in either lock mode. One-shot builds with `lock: false` leave old outputs in place.
- The language server no longer contacts GitHub to check for new releases. VS Code Toolkit looks up releases itself.
- The engine and VS Code Toolkit use 2.0.0. Toolkit requires engine 2.x, parser API 2 and VS Code 1.91 or later. Building from source requires Rust 1.100.1 or later.
- JavaScript SDK 3.0.0 and its native packages require Node.js 24. Its package is `@persevie/grimoire-css-sdk`; it replaces `@persevie/grimoire-css-js`, the previous wrapper.

### Removed

- Property aliases, the `shorten` command, the `grimoire_shorten` MCP tool, the `fi` prefix and the configuration `version` field.
- The `grim` alias of the CLI. Run `grimoire_css`.
- The Vite, webpack and Rollup plugins of the JavaScript SDK. Use the Vite plugin of the CLI, or run `grimoire_css build --watch` next to webpack, Rollup or another bundler.

### Fixed

- Builds detect output collisions, stale input or configuration snapshots and changes to scanned tokens caused by critical CSS inlining.
- MCP responses avoid copying the JSON payload during serialization.
- `suggest-scrolls` lists equally frequent candidates of the same size in the same order on every run.

## [v1.9.0] - 2026-09-17

> Full release notes: [releases/v1.9.0.md](./releases/v1.9.0.md)

### Added

- Optional MCP stdio server with 19 project tools and four documentation/schema resources.
- Spell/config validation, project verification, and CSS migration/import for MCP clients.
- Canonical typed Transmutator APIs and a `transmute` command in the main CLI.
- MCP binaries in GitHub releases for Linux x64, macOS x64/arm64 and Windows x64.

### Changed

- CI covers default, minimal, MCP and combined features; publication requires successful quality and coverage checks.
- Release notes are checked before publication, and release operations use the Cargo lockfile.

### Fixed

- Literal CSS dollars, empty custom properties, component/Scroll conflict checks, and validation against the remaining definitions when replacing an import.
- Literal underscores and the cascade position of repeated declarations during CSS migration; names the engine cannot invoke as Scrolls are rejected before import.
- CSS identifier whitespace is preserved; file migration rejects source-relative URLs before writing.
- CSS string data and escaped line continuations survive migration in values and attribute selectors.
- Exact-token compilation for quoted spell values, quote-aware prefix parsing, and errors for unterminated strings.
- Potential cross-Scroll cascade dependencies are rejected before migration/import publication, with diagnostics and a `shared.styles` fallback.
- Selector relationships, media conditions and comment token boundaries during CSS migration.
- Silent partial conversion of unsupported CSS rules, now rejected explicitly.
- Stack overflow on cyclic Scroll inheritance and missing import rollback on browserslist I/O failure.
- External config discovery in roots containing glob characters and filesystem side effects in read-only analysis.
- All-feature Clippy failure in the LSP test layout.

## [v1.8.1] - 2026-02-10

> Full release notes: [releases/v1.8.1.md](./releases/v1.8.1.md)

### Added

- CLI utilities: `--help` / `-h` / `help` and `--version` / `-V`.
- Help output improvements: mention both `grimoire_css` and `grim`, and print help when no mode is provided.

### Changed

- VS Code extension build: bundle the extension with `esbuild` for packaging.

### Fixed

- Parser: operator-like tokens inside `class={...}` template literals (e.g. `===`, `foo==bar`) are no longer misinterpreted as spells.
- VS Code extension: do not block activation on LSP startup; add timeouts for LSP start and network downloads to avoid hangs.

## [v1.8.0] - 2026-02-03

> Full release notes: [releases/v1.8.0.md](./releases/v1.8.0.md)

### Added

- Scroll composition upgrades: argument-driven spell selection via `spellByArgs` and parameterized scroll invocations inside `scrolls[].spells` (e.g. `box=12px`).
- Rust Analyzer powering structured operations like index/explorer data, refs, stats, explain, lint, and DRY candidates.
- Feature-gated stdio LSP server (`grimoire_css_lsp`) exposing analyzer capabilities via `workspace/executeCommand`.
- First-party VS Code extension with views, navigation, highlights, and tooling actions.
- Scriptable CLI surface (`fi`) with machine-friendly JSON output (aligned with LSP commands).
- Additional CLI binary name: `grim` (alongside `grimoire_css`).

### Changed

- Hardened parsing/token extraction and tightened spell validation for more consistent diagnostics.
- Improved config/schema alignment for tooling and IDE workflows.
- Added optimizer controls to support readable (non-minified) CSS output for tooling.
- Updated MSRV to Rust 1.93.0.

## [v1.7.1] - 2026-01-19

> Full release notes: [releases/v1.7.1.md](./releases/v1.7.1.md)

### Fixed

- Templated spell detection: only match `g!…;` at token boundaries (prevents false positives in Rust macros like `debug!`).

## [v1.7.0] - 2025-12-27

> Full release notes: [releases/v1.7.0.md](./releases/v1.7.0.md)

### Added

- **Scroll templates in `g!…;`**: Use config-defined `scrolls` inside templated syntax with variable arguments.
- **Rustc-like diagnostics**: File/snippet output with labeled spans and optional help text.
- **Opt-in parallel builds**: Enable multi-core filesystem builds via `GRIMOIRE_CSS_JOBS`.
- **Repro sandbox**: Added `repro/` scenarios for quickly validating features and diagnostics.
- **Contributor instructions**: Added `.github/copilot-instructions.md` describing the repo’s architecture conventions.

### Changed

- Deterministic scroll expansion under templated selectors, including correct propagation of prefixes (`md__`, `{...}`, `hover:`).
- Reduced redundant work and lowered clone/allocation pressure in hot paths (output unchanged).

### Fixed

- Malformed function-like spell values now produce clearer, earlier errors.
- Color function argument validation now returns a proper error instead of being silently ignored.

## [v1.6.0] - 2025-07-21

> Full release notes: [releases/v1.6.0.md](./releases/v1.6.0.md)

### Added

- Extracted the color module into `grimoire_css_color_toolkit` for independent usage.
- Comprehensive support for curly-bracket class syntax (`class={}`, `className={}`) with nested bracket handling.

### Changed

- Migrated unit handling from `u32` to `f64` for better precision in responsive calculations.
- Upgraded to Rust Edition 2024 and set MSRV to Rust 1.88.

## [v1.5.0] - 2025-05-20

> Full release notes: [releases/v1.5.0.md](./releases/v1.5.0.md)

### Added

- **shorten Command**: Compress and simplify all spells in filesystem projects with a single CLI invocation and detailed summary output.
- **External Scrolls & Variables**: Load and merge `grimoire.*.scrolls.json` and `grimoire.*.variables.json` for modular, shareable style collections.
- **Template Spell Grouping**: Define multi-spell templates using the `&` delimiter for streamlined CSS-in-JS workflows.
- **Color Toolkit**: Public Grimoire CSS Color module for parsing and manipulating colors per CSS Color Module Level 4.
- **Mascot Introduction**: Meet Grimm, the official wizard mascot of Grimoire CSS.
- **Transmutator CLI & Web UI**: `gcsst` utility rebranded as Transmutator, with 2× performance improvements, new web UI, and native config output.
- **Community Platform**: Launched grimoirecss.com, Playground, and Circle community portal.
- **Tailwind CSS Integration**: Full external scrolls for Tailwind CSS static utilities and comprehensive benchmarks.

### Changed

- Media queries are now emitted at the end of generated CSS for better cascade control.
- Refined short component definitions with improved naming and property mappings.
- Enhanced parser reliability, especially for quote handling.
- Continued performance and memory optimizations.

### Fixed

- Quote-aware parsing fixes for correct handling of single vs. double quotes.
- Parser logic improvements for template and spell parsing.

## [v1.4.0] - 2025-02-21

> Full release notes: [releases/v1.4.0.md](./releases/v1.4.0.md)

### Added

- Enhanced argument handling with `Vec<String>` for better NodeJS integration.
- New spinner variations for improved progress visualization.
- Unified documentation: new combined RELEASES.md for complete release history.

### Changed

- Streamlined CLI flow with improved `start_as_cli` workflow.
- Enhanced command processing and execution flow.
- Improved overall CLI interaction experience.
- Updated argument type signatures for better integration.
- Optimized argument handling in core functions.

## [v1.3.0] - 2025-02-21

> Full release notes: [releases/v1.3.0.md](./releases/v1.3.0.md)

### Added

- **In-Memory Processing**: CSS processing without filesystem dependencies
- **ConfigInMemory**: New configuration system for in-memory operations
- **Enhanced Logging**: More comprehensive build progress feedback

### Changed

- Performance optimizations with thread-local message handling
- Configuration management with better browserslist support
- CLI user experience with clearer feedback
- Code architecture with `CssBuilderBase` introduction

## [v1.2.0] - 2024-12-23

> Full release notes: [releases/v1.2.0.md](./releases/v1.2.0.md)

### Added

- **`mfs` Function**: Introduced adaptive fluid sizing ([#14](https://github.com/persevie/grimoire-css/issues/14)).
- **Built-in Color Functions**: Enabled dynamic color manipulation and CSS-compliant parsing ([#15](https://github.com/persevie/grimoire-css/issues/15)).
- **Project Locking**: Automatic cleanup of old builds with `grimoire.lock.json` ([#16](https://github.com/persevie/grimoire-css/issues/16)).
- **Extended Logging and Metrics**: Unified CLI and library logging features ([#43](https://github.com/persevie/grimoire-css/issues/43)).

### Changed

- Modularized internal handling of `mfs` for scalability.
- Streamlined build process for project-specific configurations.

## [v1.1.0] - 2024-11-23

> Full release notes: [releases/v1.1.0.md](./releases/v1.1.0.md)

### Added

- Grimoire CSS JS: JavaScript wrapper for seamless integration.
- Plugins for Vite, Webpack, Rollup.
- 632 new animations.

### Changed

- Component initialization performance (2x boost).
- Enhanced error messaging.

### Fixed

- Improved regex patterns to support all types of quotes.

## [v1.0.0] - 2024-10-21

> Full release notes: [releases/v1.0.0.md](./releases/v1.0.0.md)

**Initial Release**

Grimoire CSS debuts as a powerful CSS engine designed for flexibility and performance.
