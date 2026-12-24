# Vite fixture

A small app for a manual check of the plugin in a browser: one component, an
imported CSS output and a linked CSS output. From `npm/`, after
`cargo build --release --bin grimoire_css` in the repository root and `npm ci`:

```bash
node node_modules/vite8/bin/vite.js vite-plugin-grimoire-css/fixture
```

Use `node_modules/vite7/bin/vite.js` for Vite 7. Then edit the spells in
`src/Card.js`, write an invalid spell such as `width:calc(1px` to see the
error overlay, and fix it.
