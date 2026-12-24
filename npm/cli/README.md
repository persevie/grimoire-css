# @persevie/grimoire-css

The command line tool of [Grimoire CSS](https://github.com/persevie/grimoire-css)
for npm projects. The package contains no JavaScript engine: it starts the native
`grimoire_css` binary.

```bash
npm i -D @persevie/grimoire-css
npx @persevie/grimoire-css init
npx @persevie/grimoire-css build
npx @persevie/grimoire-css build --watch
```

npm installs the binary for your platform from an optional dependency, without
an install script: `@persevie/grimoire-css-darwin-arm64`, `-darwin-x64`,
`-linux-x64` (glibc) or `-win32-x64`. For other platforms, build the engine with
`cargo install grimoire_css`.

If npm skips optional dependencies (`--omit=optional`), the command stops with
an error that names the missing package. Install again with optional
dependencies.

From Node.js code:

```js
const { binaryPath } = require('@persevie/grimoire-css');
// The absolute path of the native binary.
binaryPath();
```

For Vite, use [`@persevie/vite-plugin-grimoire-css`](https://www.npmjs.com/package/@persevie/vite-plugin-grimoire-css).
For another bundler, run `grimoire_css build --watch` next to it and import the CSS output.
