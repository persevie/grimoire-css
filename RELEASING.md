# Releasing Grimoire CSS 2.0.0

This runbook covers the engine, its npm packages, VS Code Toolkit 2.0.0 and
Node SDK 3.0.0.

The changelog entry [releases/changelog/v2.0.0.md](releases/changelog/v2.0.0.md)
holds the release date; GitHub uses [the release notes](releases/v2.0.0.md)
verbatim. If the date changes, edit the entry and regenerate the documents.

## Before the release

1. With Rust 1.100.1 and the committed Cargo and npm locks, run:

   ```bash
   cargo fmt --all -- --check
   cargo clippy --locked --all-targets --all-features -- -D warnings
   cargo test --locked --all-features
   python3 -m unittest discover -s scripts -p 'test_*.py'
   cargo build --release --bin grimoire_css
   (cd npm && npm ci && npm test)
   (cd extensions/vscode && npm ci && npm run lint && npm run compile && npm test && npm run package)
   ./scripts/check_crate_publishable.sh
   ```

   For a Node SDK release, also run the checks in [Node SDK](#node-sdk).

   Run [the embedded Rust example](examples/embedded-engine/README.md#embed-grimoire-v2-in-a-rust-host)
   in both feature modes and its `settings_recovery` test; it is a separate
   Cargo workspace.
2. Regenerate the README and the release documents:

   ```bash
   bash scripts/pre_publish.sh
   bash scripts/generate_docs.sh
   python3 scripts/generate_changelog.py --check-release v2.0.0
   ```

   A second run must leave the files unchanged.
3. Check that the release secrets exist, without printing them:
   `CARGO_REGISTRY_TOKEN` (crates.io) and `CODECOV_TOKEN` (coverage upload).
   Organization secrets also count. `GITHUB_TOKEN` comes from Actions. npm and
   the Marketplace need no secret but trusted publishing, see
   [npm trusted publishing](#npm-trusted-publishing) and [Toolkit](#toolkit).
4. Require green quality, coverage and build checks on the release commit,
   including `scripts/check_crate_publishable.sh`: it requires that crates.io
   does not have this version yet and builds the package with
   `cargo publish --dry-run`. It cannot check the registry token.
5. **A push to main publishes.** Merge only when the release is intended.

## Engine

`build_release.yml` builds the assets of each platform:

```bash
cargo build --locked --release --target TARGET --bin grimoire_css
cargo build --locked --release --target TARGET --features lsp --bin grimoire_css_lsp
cargo build --locked --release --target TARGET --features mcp --bin grimoire_css_mcp
```

After quality, coverage and all builds pass, the workflow publishes the crate,
creates the tag `v2.0.0` and a GitHub release with the CLI, LSP and MCP assets.
The engine release is GitHub Latest.

## npm packages

The job `release_npm` runs beside the Toolkit jobs after the engine release,
and on every later push to main while that release exists. It does not block
Toolkit. It downloads the four CLI assets of the GitHub release `v<version>` and
runs:

```bash
gh release download "v$VERSION" --pattern 'grimoire_css-*' --dir release-assets
node npm/scripts/assemble.cjs --release release-assets npm-packages
node npm/scripts/publish.cjs npm-packages/darwin-arm64 ... npm-packages/vite-plugin-grimoire-css
```

The assembly writes six packages from the private source manifests in `npm/`:
`@persevie/grimoire-css-darwin-arm64`, `-darwin-x64`, `-linux-x64` and
`-win32-x64` with one binary each, `@persevie/grimoire-css` with exact optional
dependencies on them, and `@persevie/vite-plugin-grimoire-css`. Every package
has the version from `Cargo.toml`; the assembly stops on another version in a
manifest, on a missing or empty binary, and on a host binary that reports
another version. Only the Linux binary runs on the job's runner.

The publication order is platform packages, `@persevie/grimoire-css`, then the plugin.
A version that npm already has is skipped: after a failure, the next push to
main retries the publication, and a fully published version is a no-op. Each
package is published with `--provenance`.

The job publishes with [npm trusted publishing](#npm-trusted-publishing). If npm
rejects it, only this job fails: the crate, the tag, the GitHub release and
Toolkit are already done or independent.

Local check of the assembly with the binary of this machine:

```bash
cargo build --release --bin grimoire_css
node npm/scripts/assemble.cjs --host target/release/grimoire_css /tmp/npm-packages
```

## Toolkit

After the engine release, `build_release.yml` runs the jobs
`determine_toolkit_release`, `build_toolkit` and `release_toolkit`. A failed or
cancelled engine release prevents them; a Toolkit-only update can use an engine
that is already released. Before a new Toolkit release,
`check_engine_release.py` requires the stable engine tag with all four LSP
assets, so Toolkit always has a server to download.

`release_toolkit` publishes the VSIX to the Marketplace, then creates the tag
`vscode-v2.0.0` and a GitHub release with the VSIX. That
release is **not** GitHub Latest, so the LSP download keeps finding the engine
assets. The Marketplace publication is required: Toolkit 1.x downloads the
latest LSP without a version check, so its users need Toolkit 2 from the
Marketplace. If it fails, there is no tag, and a rerun of the job or the next
push to main tries again; a version that the Marketplace has is skipped.

The job has `id-token: write` and publishes with `vsce publish --oidc`, without
a stored token. What the owner configures once on
<https://marketplace.visualstudio.com/manage>, publisher `persevie`, Trusted
Publishing: provider GitHub Actions, owner `persevie`, repository
`grimoire-css`, workflow file `build_release.yml`, no environment. The policy
names this file, so keep the publication in it.

## Node SDK

The SDK `@persevie/grimoire-css-sdk` and its five native packages are in
`sdk/node`. The SDK contains the engine of the same checkout.

After the engine release, and on every later push to main while that release
exists, `determine_sdk_release` reads the version from `sdk/node/package.json`.
Without the tag `node-sdk-v<version>`, it requires the release notes
`sdk/node/releases/v<version>.md` and stops when `src`, `Cargo.toml`,
`Cargo.lock`, `build.rs` or `rust-toolchain.toml` differ from the tag of the
engine version: the SDK contains only a released engine.

`sdk_quality` runs `sdk_quality.yml` on the five platforms of the SDK: macOS
arm64 and x64, Linux arm64 and x64, Windows x64. A pull request that changes the
engine sources, the SDK or its example runs the same workflow on Linux x64,
macOS arm64 and Windows x64.

`release_sdk` assembles the packages, publishes the native packages, then the SDK
package, creates the tag `node-sdk-v<version>` and a GitHub release that is
**not** GitHub Latest. The assembly requires native builds of all five platforms
with one identity, made from the engine sources of the checkout. A version that
npm already has is skipped. A failed publication leaves no tag: a rerun of the
failed job or the next push to main tries again. If only the GitHub release
fails, rerun the failed job; the next push finds the tag and does nothing.

If npm has some packages of a version and the SDK or engine sources must change,
release a new SDK version. The SDK package refuses native packages of another
build, so packages of two source states do not work together.

To prepare a version:

1. Set the version in `sdk/node/package.json`, its lock file and the five
   `sdk/node/npm/*/package.json`, and write `sdk/node/releases/v<version>.md`.
2. For a new engine version, set it in `sdk/node/Cargo.toml` and update
   `sdk/node/Cargo.lock`. An engine release needs this also without a new SDK
   version, because the SDK names the exact engine version.
3. With Node.js 24, run in `sdk/node`:

   ```bash
   npm ci && npm run lint && npm run test:delivery
   node scripts/build-engine.cjs --check
   node scripts/build-engine.cjs --controls && npm run test:engine
   npm run build && npm test
   npm run assemble && npm run test:package
   node __test__/engine/memory-churn.cjs
   (cd ../../examples/node-sdk && npm run setup && npm run check && npm test)
   ```

A release of the SDK alone uses the branch `rc/node-sdk-X.Y.Z`; the pull request
check compares it with `sdk/node/package.json`.

The job publishes with [npm trusted publishing](#npm-trusted-publishing).

## npm trusted publishing

`release_npm` and `release_sdk` have `id-token: write` and publish with the OIDC
token of the job, without a stored token. npm needs a trusted publisher on each
of the twelve packages:

- Engine: `@persevie/grimoire-css`, `@persevie/grimoire-css-darwin-arm64`,
  `-darwin-x64`, `-linux-x64`, `-win32-x64` and
  `@persevie/vite-plugin-grimoire-css`.
- SDK: `@persevie/grimoire-css-sdk`, `@persevie/grimoire-css-sdk-darwin-arm64`,
  `-darwin-x64`, `-linux-arm64-gnu`, `-linux-x64-gnu` and `-win32-x64-msvc`.

On npmjs.com, open the settings of the package, Trusted publishing, GitHub
Actions, and enter:

- organization `persevie`, repository `grimoire-css`;
- workflow file `build_release.yml`, no environment. npm checks this name, so
  keep both jobs in this file;
- allowed actions: enable `npm publish`. By default npm allows only
  `npm stage publish`, and the jobs publish directly.

npm does not check the values when you save them. A new configuration expires
if nothing is published through it within two days, so set it up shortly before
the release. To change or renew a configuration, delete it and create a new one.
An older configuration that names another repository must also be deleted.

npm needs npm CLI 11.5.1 or later and Node.js 22.14 or later; the jobs use
Node.js 24.22.2. The `repository` field of each package must name this
repository.

npm accepts a trusted publisher only for a package that exists. For a new
package, a maintainer first publishes a placeholder version `0.0.0` by hand with
`npm publish DIRECTORY --access public` and two-factor authentication, then sets
up its trusted publisher. The release workflow publishes the first real version.

## Local coverage

```bash
CARGO_TARGET_DIR=/absolute/path/coverage-target \
GRIMOIRE_COVERAGE_OUTPUT=/absolute/path/lcov.info \
bash scripts/coverage.sh
```

The script cleans that target, collects profiles of all processes, including
child processes, and writes LCOV with grcov 0.10.7. Uploading is a separate
Actions step; `--upload` is rejected locally.

## After the release

On each platform, check `cargo install`, `npm i -D @persevie/grimoire-css` with
`npx @persevie/grimoire-css --version`, the downloaded CLI, LSP and MCP assets, the
Toolkit server download, the Marketplace listing and the links of the migration
guide, all against the released versions. For the SDK, install
`@persevie/grimoire-css-sdk` and run `grimoire-css-sdk --version`.
