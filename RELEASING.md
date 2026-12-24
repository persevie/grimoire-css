# Releasing Grimoire CSS 2.0.0

This runbook covers the engine, its npm packages and VS Code Toolkit 2.0.0.
The JavaScript SDK 3.0.0 is released separately from its own repository.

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
   `CARGO_REGISTRY_TOKEN` (crates.io), `CODECOV_TOKEN` (coverage upload) and
   `NPM_TOKEN` (npm, until trusted publishing is set up, see
   [npm packages](#npm-packages)). Organization secrets also count.
   `GITHUB_TOKEN` comes from Actions. The Marketplace needs no secret but a
   trusted publishing policy, see [Toolkit](#toolkit).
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
node npm/scripts/publish.cjs npm-packages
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

Authentication: the job has `id-token: write`. With the secret `NPM_TOKEN`,
npm uses the token. Without it, npm uses trusted publishing. Without both,
`npm publish` fails, and only this job fails: the crate, the tag, the GitHub
release and Toolkit are already done or independent.

What the owner configures on npmjs.com:

1. The `@persevie` scope exists and the publishing account may publish in it.
   All six packages are in this scope, so no other account can own their names.
2. For the first release, an automation or granular access token with publish
   rights for the six packages, stored as the repository secret `NPM_TOKEN`.
   npm configures trusted publishing on the settings page of an existing
   package, so the first versions need the token.
3. After the first release, on each of the six packages: Settings, Trusted
   Publisher, GitHub Actions, owner `persevie`, repository `grimoire-css`,
   workflow file `build_release.yml`, no environment. npm requires npm CLI
   11.5.1 or later and Node.js 22.14 or later; the job uses Node.js 24.22.2.
   A new trusted publisher must publish within two days, or npm removes it.
   Then delete the `NPM_TOKEN` secret and, if wanted, disallow tokens in the
   package settings.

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
guide, all against the released versions.
