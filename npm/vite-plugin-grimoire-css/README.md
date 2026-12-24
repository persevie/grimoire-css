# @persevie/vite-plugin-grimoire-css

A Vite plugin that runs the [Grimoire CSS](https://github.com/persevie/grimoire-css)
command line tool, `grimoire_css build`, in your project. Vite 7 and 8.

```bash
npm i -D @persevie/grimoire-css @persevie/vite-plugin-grimoire-css
```

```js
// vite.config.js
import grimoire from '@persevie/vite-plugin-grimoire-css';

export default { plugins: [grimoire()] };
```

The project needs `grimoire/config/grimoire.config.json`; `npx @persevie/grimoire-css init`
writes one. Import the CSS output from a module (`import './grimoire.css'`) or
link it from `index.html`.

## What it does

- `vite build`: builds the CSS once before Vite loads modules. An engine error
  stops the build. `vite build --watch` builds the CSS again for each rebuild.
- `vite`: builds the CSS before the server answers. After each file event, and
  after a change under `grimoire/`, it builds again 50 ms after the last event.
  One build runs at a time. The engine decides which files are its inputs.
- CSS that a module imports updates through Vite, without a page reload. When an
  output that only a `<link>` loads changes, the page reloads.
- An engine error goes to the terminal and to the error overlay. The next good
  build removes the overlay. Warnings show when they change.

## Options

| Option | Default | Meaning |
| --- | --- | --- |
| `root` | the Vite root | The directory with `grimoire/`. Relative to the Vite root. |
| `bin` | the binary of the `@persevie/grimoire-css` package | The path of a `grimoire_css` binary, relative to `root`. Use it for a binary from `cargo install grimoire_css`. |

The plugin never searches `PATH`. Without `bin`, it needs the package
`@persevie/grimoire-css` of the same version.
