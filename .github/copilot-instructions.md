# Copilot instructions (grimoire-css)

## Project shape (architecture guide)

Note: This document captures the current architecture conventions for this repo.
- Rust workspace is a single crate with **bin + lib**: `src/main.rs` calls `grimoire_css_lib::run_cli` (keep `main.rs` thin).
- Command routing lives in `src/commands/handler.rs` (`init`, `build`, inspection commands such as `explain` and `lint`, `transmute`, `draft`). Add new CLI modes by wiring them here.
- Core pipeline logic lives in `src/core/` (config → parse → build → optimize → output). Keep it side-effect-light where practical.
- The Node SDK is a separate Cargo and npm package in `sdk/node`; it builds with this engine by path. See `sdk/node/README.md`.
- External integrations live in `src/infrastructure/` (e.g. LightningCSS optimizer + miette diagnostics). Don’t mix vendor glue into `src/core/`.

## Runtime modes & config conventions
- FS mode uses a single repo config file at `grimoire/config/grimoire.config.json` (created by `init`; used by `build`). See `src/core/filesystem.rs` and `src/commands/init.rs`.
- `build --optimize` minifies for the targets in `.browserslistrc` at the repo root; without that file it uses built-in targets and does not create one (see `src/infrastructure/lightning_css_optimizer.rs`).
- Builds prepare project files and outputs on up to 7 threads (no more than the machine has); `GRIMOIRE_CSS_JOBS` sets a lower count, `1` builds on one thread. Results are joined in project and path order, so output does not depend on the count — see `src/core/css_builder/css_builder_fs.rs`.
- Locking: setting `lock: true` in config keeps an ownership manifest in `grimoire/grimoire.lock.json` and removes stale generated files the project owns (see `src/core/file_tracker.rs`).
- Config supports external scroll/variable files: `grimoire.*.scrolls.json` and `grimoire.*.variables.json` are loaded and merged during `ConfigFs::load` (see `src/core/config/config_fs.rs`).

## Error/reporting pattern
- Prefer returning `GrimoireCssError` from core logic; attach source context when you have file content/spans using `GrimoireCssError::with_source(...)` and `SourceFile` (pattern in `src/core/parser/parser_fs.rs`).
- CLI pretty-printing goes through `GrimoireCssDiagnostic` + `miette` (see `src/infrastructure/diagnostics.rs` and `src/lib.rs`).

## Developer workflows (match CI)
- Format: `cargo fmt -- --check`
- Lint: `cargo clippy -- -D warnings`
- Tests: `cargo test --locked --all-features`; script tests: `python3 -m unittest discover -s scripts`
- Coverage (CI uses this): `./scripts/coverage.sh` (requires `grcov` + `llvm-tools-preview`).

## Local running tips
- CLI (debug): `cargo run -- build` / `cargo run -- init` / `cargo run -- explain 'color:red'`
- Release binary: `cargo build --release` → `target/release/grimoire_css`

## Versioning convention
- PR branches `rc/x.y.z` must match `version = "x.y.z"` in `Cargo.toml`, and `rc/node-sdk-x.y.z` the version in `sdk/node/package.json` (enforced by `.github/workflows/version_check.yml`).
