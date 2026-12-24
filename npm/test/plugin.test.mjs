// The Vite plugin with real Vite servers and builds and the engine built from this checkout.
import assert from 'node:assert/strict';
import childProcess from 'node:child_process';
import fs from 'node:fs';
import { syncBuiltinESMExports } from 'node:module';
import path from 'node:path';
import { describe, test } from 'node:test';
import grimoire from '../vite-plugin-grimoire-css/index.js';
import { connectHmr } from './hmr-client.mjs';
import { ENGINE, isRunning, sleep, tempDir, waitFor, writeTree } from './helpers.mjs';

// Counts the engine processes that the plugin starts: the plugin always runs `<bin> build`.
const engine = { count: 0, active: 0, max: 0, children: [] };
const originalSpawn = childProcess.spawn;
childProcess.spawn = function spawn(command, args, ...rest) {
  const child = originalSpawn.call(this, command, args, ...rest);
  if (Array.isArray(args) && args.length === 1 && args[0] === 'build') {
    engine.count += 1;
    engine.active += 1;
    engine.max = Math.max(engine.max, engine.active);
    engine.children.push(child);
    child.once('close', () => (engine.active -= 1));
  }
  return child;
};
syncBuiltinESMExports();

function resetCount() {
  engine.count = 0;
  engine.max = engine.active;
}

const ESC = '\u001b';

const CONFIG = {
  projects: [{ projectName: 'main', inputPaths: ['src/**/*.js'], output: 'src/grimoire.css' }],
  shared: [{ output: 'public/css/shared.css', styles: ['grimoire/theme.css'] }],
};

// Spells are classes in markup; a JavaScript string holds the markup here.
const view = (spells) => `export const view = '<div class="${spells}"></div>';\n`;

function project(files = {}) {
  const root = tempDir('gcss-vite-');
  writeTree(root, {
    'grimoire/config/grimoire.config.json': JSON.stringify(CONFIG, null, 2),
    'grimoire/theme.css': ':root { --brand: rebeccapurple; }\n',
    'index.html':
      '<!doctype html><html><head><link rel="stylesheet" href="/css/shared.css"></head>' +
      '<body><div id="app"></div><script type="module" src="/src/main.js"></script></body></html>\n',
    'src/main.js': "import './grimoire.css';\nimport { view } from './view.js';\ndocument.body.innerHTML = view;\n",
    'src/view.js': view('display:flex'),
    'src/server.js': "import { view } from './view.js';\nexport const render = () => view;\n",
    // An engine input that no module imports, like a template.
    'src/template.js': "export const template = '<p class=\"color:red\">';\n",
    ...files,
  });
  return root;
}

function recordingLogger() {
  const lines = { info: [], warn: [], error: [] };
  return {
    lines,
    logger: {
      hasWarned: false,
      info: (message) => lines.info.push(message),
      warn: (message) => lines.warn.push(message),
      warnOnce: (message) => lines.warn.push(message),
      error: (message) => lines.error.push(message),
      clearScreen() {},
      hasErrorLogged: () => false,
    },
  };
}

function bundleCss(root) {
  const assets = path.join(root, 'dist', 'assets');
  return fs
    .readdirSync(assets)
    .filter((name) => name.endsWith('.css'))
    .map((name) => fs.readFileSync(path.join(assets, name), 'utf8'))
    .join('\n');
}

// A stand-in engine for rows that need a long run: `node build` runs the script `build` in the
// root. It sleeps while the file `slow` exists.
const SLOW_ENGINE = {
  build:
    "const fs = require('node:fs');\n" +
    "if (fs.existsSync('slow')) setTimeout(() => {}, Number(fs.readFileSync('slow', 'utf8')));\n",
};

for (const major of ['vite7', 'vite8']) {
  describe(major, async () => {
    const vite = await import(major);

    async function devServer(t, root, options = {}, extra = {}) {
      const { lines, logger } = recordingLogger();
      const server = await vite.createServer({
        root,
        configFile: false,
        clearScreen: false,
        customLogger: logger,
        server: { port: 0, host: '127.0.0.1' },
        plugins: [grimoire({ bin: ENGINE, ...options })],
        ...extra,
      });
      t.after(() => server.close());
      return { server, lines };
    }

    async function listening(t, root, options) {
      const dev = await devServer(t, root, options);
      const { server } = dev;
      await server.listen();
      const client = await connectHmr(server);
      t.after(() => client.close());
      // Vite watches the tree after the start; the first edits must reach it.
      await waitFor(
        () => ['grimoire', 'src'].every((name) => server.watcher.getWatched()[path.join(root, name)]?.length),
        'the watched tree',
      );
      await sleep(300);
      return { ...dev, client };
    }

    test('vite build runs the engine once before modules load, with two environments', async () => {
      const root = project();
      resetCount();
      const builder = await vite.createBuilder({
        root,
        configFile: false,
        logLevel: 'silent',
        plugins: [grimoire({ bin: ENGINE })],
        builder: {},
        environments: {
          client: {},
          ssr: { build: { outDir: 'dist/server', ssr: true, rollupOptions: { input: path.join(root, 'src/server.js') } } },
        },
      });
      await builder.buildApp();
      assert.equal(engine.count, 1);
      // main.js imports an output that exists only after the engine ran.
      assert.match(bundleCss(root), /display:\s*flex/);
      assert.ok(fs.existsSync(path.join(root, 'dist', 'server', 'server.mjs')));
    });

    test('an engine error stops vite build with the engine text', async () => {
      const root = project({ 'src/view.js': view('width:calc(1px') });
      const builder = await vite.createBuilder({
        root,
        configFile: false,
        logLevel: 'silent',
        plugins: [grimoire({ bin: ENGINE })],
      });
      await assert.rejects(builder.buildApp(), (error) => {
        assert.match(error.message, /Invalid spell value 'calc\(1px'/);
        assert.match(error.message, /grimoire_css build: error/);
        // With colors on, as in CI, Vite itself paints the whole message red.
        const text = error.message.replace(`${ESC}[31m`, '').replace(`${ESC}[39m`, '');
        assert.ok(!text.includes(ESC));
        return true;
      });
    });

    test('vite build --watch runs the engine for each rebuild', async (t) => {
      const root = project();
      resetCount();
      const watcher = await vite.build({
        root,
        configFile: false,
        logLevel: 'silent',
        plugins: [grimoire({ bin: ENGINE })],
        build: { watch: {} },
      });
      t.after(() => watcher.close());
      let ends = 0;
      watcher.on('event', (event) => {
        if (event.code === 'END') ends += 1;
        if (event.code === 'BUNDLE_END') event.result?.close?.();
      });
      // Vite empties dist/ at the start of each rebuild.
      const bundle = () => {
        try {
          return bundleCss(root);
        } catch {
          return '';
        }
      };
      await waitFor(() => ends >= 1 && /display:\s*flex/.test(bundle()), 'the first build');
      const before = engine.count;
      fs.writeFileSync(path.join(root, 'src', 'view.js'), view('display:grid'));
      await waitFor(() => /display:\s*grid/.test(bundle()), 'the rebuilt CSS in the bundle');
      // The run that was active before the edit can already see it; the edit starts one more.
      await waitFor(() => engine.count > before, 'the engine run of the rebuild');
    });

    test('the dev server builds the CSS before it answers', async (t) => {
      const root = project();
      resetCount();
      await devServer(t, root);
      assert.equal(engine.count, 1);
      assert.match(fs.readFileSync(path.join(root, 'src', 'grimoire.css'), 'utf8'), /display:\s*flex/);
      assert.match(fs.readFileSync(path.join(root, 'public', 'css', 'shared.css'), 'utf8'), /rebeccapurple/);
    });

    test('file events: one run 50 ms after the last event of a burst, also under grimoire/', async (t) => {
      const root = project(SLOW_ENGINE);
      const { server } = await devServer(t, root, { bin: process.execPath });
      resetCount();
      // Events straight from the watcher: the file system's delivery times do not matter here.
      for (const file of ['src/a.js', 'src/b.js', 'src/a.js', 'index.html', 'src/c.js']) {
        await sleep(10);
        server.watcher.emit('change', path.join(root, file));
      }
      // Each event moves the start; 30 ms after the last one nothing runs yet.
      await sleep(30);
      assert.equal(engine.count, 0);
      await waitFor(() => engine.count === 1, 'one run');
      await sleep(300);
      assert.equal(engine.count, 1);
      for (const [event, file] of [
        ['add', 'grimoire/new.css'],
        ['unlink', 'grimoire/new.css'],
      ]) {
        resetCount();
        server.watcher.emit(event, path.join(root, file));
        await waitFor(() => engine.count === 1, `a run after ${event}`);
      }
      // The temporary files of the engine start nothing.
      resetCount();
      for (const file of ['src/.grimoire-stage-12-0', 'src/.grimoire-stage-12-0/grimoire.css']) {
        server.watcher.emit('add', path.join(root, file));
        server.watcher.emit('unlink', path.join(root, file));
      }
      await sleep(300);
      assert.equal(engine.count, 0);
      // The plugin adds grimoire/ to the watched paths.
      assert.ok(Object.keys(server.watcher.getWatched()).includes(path.join(root, 'grimoire')));
    });

    test('the own output ends the chain of runs', async (t) => {
      const root = project();
      await listening(t, root);
      const output = path.join(root, 'src', 'grimoire.css');
      for (const [file, text, needle] of [
        ['src/template.js', "export const t = '<p class=\"margin:4px\">';\n", '4px'],
        ['grimoire/theme.css', ':root { --brand: teal; }\n', 'teal'],
      ]) {
        resetCount();
        fs.writeFileSync(path.join(root, file), text);
        const changed = file.startsWith('grimoire/') ? path.join(root, 'public', 'css', 'shared.css') : output;
        await waitFor(() => fs.readFileSync(changed, 'utf8').includes(needle), `the change of ${file} in the output`);
        // Each output write is an event and starts one more run; a run that writes nothing ends it.
        // The file system may deliver one save as two events, so the count is not exact.
        let previous = -1;
        await waitFor(
          async () => {
            const done = engine.count === previous && engine.active === 0;
            previous = engine.count;
            await sleep(400);
            return done;
          },
          'the end of the chain',
        );
        assert.ok(engine.count >= 2 && engine.count <= 4, `${engine.count} runs`);
        assert.equal(engine.max, 1);
      }
    });

    test('events during a run cause exactly one more run, never two processes at once', async (t) => {
      const root = project(SLOW_ENGINE);
      await devServer(t, root, { bin: process.execPath });
      resetCount();
      fs.writeFileSync(path.join(root, 'slow'), '400');
      await waitFor(() => engine.count === 1, 'the slow run');
      for (const name of ['a', 'b', 'c']) {
        await sleep(30);
        fs.writeFileSync(path.join(root, 'src', `${name}.js`), 'export {};\n');
      }
      await sleep(1500);
      assert.equal(engine.count, 2);
      assert.equal(engine.max, 1);
    });

    test('CSS that a module imports updates through Vite without a reload', async (t) => {
      const root = project();
      const { server, client } = await listening(t, root);
      await server.environments.client.transformRequest('/src/main.js');
      await server.environments.client.transformRequest('/src/grimoire.css');
      fs.writeFileSync(path.join(root, 'src', 'template.js'), "export const t = '<p class=\"padding:3px\">';\n");
      await waitFor(
        () => client.of('update').some((message) => message.updates.some((u) => u.path === '/src/grimoire.css')),
        'the CSS update',
      );
      await sleep(400);
      assert.deepEqual(client.of('full-reload'), []);
    });

    test('CSS that a module imports updates also when the file watcher loses the event', async (t) => {
      const root = project();
      const { server, client } = await listening(t, root);
      await server.environments.client.transformRequest('/src/main.js');
      await server.environments.client.transformRequest('/src/grimoire.css');
      // The watcher can lose the event of a file that the engine creates or replaces.
      // Here every event of the output is lost; only an event that the plugin emits passes.
      const output = path.join(root, 'src', 'grimoire.css');
      const { emit } = server.watcher;
      server.watcher.emit = function (...args) {
        if (args.includes(output) && !new Error().stack.includes('vite-plugin-grimoire-css')) return true;
        return emit.apply(this, args);
      };
      fs.writeFileSync(path.join(root, 'src', 'template.js'), "export const t = '<p class=\"padding:3px\">';\n");
      await waitFor(
        () => client.of('update').some((message) => message.updates.some((u) => u.path === '/src/grimoire.css')),
        'the CSS update',
      );
      const { code } = await server.environments.client.transformRequest('/src/grimoire.css');
      assert.match(code, /padding:\s*3px/);
      await sleep(400);
      assert.deepEqual(client.of('full-reload'), []);
    });

    test('an output that only a <link> loads reloads the page once', async (t) => {
      const root = project();
      const { client } = await listening(t, root);
      fs.writeFileSync(path.join(root, 'grimoire', 'theme.css'), ':root { --brand: teal; }\n');
      await waitFor(() => client.of('full-reload').length, 'the reload');
      await sleep(400);
      assert.equal(client.of('full-reload').length, 1);
    });

    test('an input under grimoire/ that changes during a run does not reload the page', async (t) => {
      const root = project(SLOW_ENGINE);
      const { client } = await listening(t, root, { bin: process.execPath });
      await sleep(500);
      resetCount();
      fs.writeFileSync(path.join(root, 'slow'), '600');
      await waitFor(() => engine.count === 1, 'the slow run');
      fs.writeFileSync(path.join(root, 'grimoire', 'theme.css'), ':root { --brand: teal; }\n');
      await waitFor(() => engine.count === 2 && engine.active === 0, 'the run after the edit');
      await sleep(200);
      assert.deepEqual(client.of('full-reload'), []);
    });

    test('an error goes to the log and the overlay, also for a later client; a good build clears it', async (t) => {
      const root = project({ 'src/view.js': view('width:calc(1px') });
      const { server, lines } = await devServer(t, root);
      assert.equal(lines.error.length, 1);
      assert.match(lines.error[0], /Invalid spell value 'calc\(1px'/);
      assert.ok(!lines.error[0].includes(ESC));
      await server.listen();
      const later = await connectHmr(server);
      t.after(() => later.close());
      const error = await waitFor(() => later.of('error')[0], 'the error for a client that connects later');
      assert.match(error.err.message, /Invalid spell value 'calc\(1px'/);
      assert.match(error.err.message, /help: /);
      assert.ok(!error.err.message.includes(ESC));

      await sleep(300);
      fs.writeFileSync(path.join(root, 'src', 'view.js'), view('width:calc(1px_+_2px)'));
      await waitFor(
        () => later.of('update').some((message) => message.updates.length === 0),
        'the update that clears the overlay',
      );
      assert.ok(lines.info.some((line) => line.includes('The build passes again.')));
      // A client that connects after the fix gets no error.
      const fresh = await connectHmr(server);
      t.after(() => fresh.close());
      await sleep(200);
      assert.deepEqual(fresh.of('error'), []);
    });

    test('warnings show once and again only when they change', async (t) => {
      const root = project({ 'src/view.js': view('colr:red{') });
      const { lines } = await listening(t, root);
      const warnings = () => lines.warn.filter((line) => line.includes('[grimoire-css]'));
      assert.equal(warnings().length, 1);
      assert.match(warnings()[0], /warning: src\/view\.js:1:\d+: 'colr:red\{'/);
      const output = path.join(root, 'src', 'grimoire.css');
      fs.writeFileSync(path.join(root, 'src', 'template.js'), "export const t = '<p class=\"margin:7px\">';\n");
      await waitFor(() => fs.readFileSync(output, 'utf8').includes('7px'), 'the build after an unrelated edit');
      await sleep(300);
      assert.equal(warnings().length, 1);
      fs.writeFileSync(path.join(root, 'src', 'view.js'), view('colr:blue{'));
      await waitFor(() => warnings().length === 2, 'the changed warning');
      assert.match(warnings()[1], /colr:blue\{/);
    });

    test('close removes the listeners and stops a running process', async (t) => {
      const root = project(SLOW_ENGINE);
      const { server } = await devServer(t, root, { bin: process.execPath });
      resetCount();
      engine.children.length = 0;
      fs.writeFileSync(path.join(root, 'slow'), '20000');
      await waitFor(() => engine.count === 1, 'the slow run');
      const { pid } = engine.children[0];
      assert.ok(isRunning(pid));
      const started = Date.now();
      await server.close();
      assert.ok(Date.now() - started < 5000);
      assert.ok(!isRunning(pid));
      // No listener and no timer is left: a later event starts nothing.
      for (const event of ['add', 'change', 'unlink']) server.watcher.emit(event, path.join(root, 'src', 'view.js'));
      await sleep(200);
      assert.equal(engine.count, 1);
    });

    test('without bin and without the package the error names both fixes', async () => {
      const root = project();
      await assert.rejects(
        vite.createServer({ root, configFile: false, logLevel: 'silent', plugins: [grimoire()] }),
        (error) => {
          assert.match(error.message, /npm i -D @persevie\/grimoire-css/);
          assert.match(error.message, /option `bin`/);
          return true;
        },
      );
    });

    test('a project with the layout of a real app works with bin', async (t) => {
      // Several components in nested directories, a grimoire/ directory with the config and
      // extra CSS files, a shared output, and CSS imported from main.tsx.
      const jsx = (h) => `/** @jsxRuntime classic */\n/** @jsx h */\nimport { h } from "${h}";\n`;
      const root = tempDir('gcss-app-');
      writeTree(root, {
        'grimoire/config/grimoire.config.json': JSON.stringify({
          projects: [{ projectName: 'main', inputPaths: ['src/**/*.tsx'], output: 'src/styles/index.css' }],
          shared: [
            {
              output: 'src/styles/shared.css',
              styles: ['grimoire/reset.css', 'grimoire/theme.css', 'grimoire/fonts.css'],
            },
          ],
          variables: { accent: '#3355ff' },
        }),
        'grimoire/reset.css': '*, *::before, *::after { box-sizing: border-box; }\n',
        'grimoire/theme.css': ':root { --surface: #101418; }\n',
        'grimoire/fonts.css': ':root { --mono: ui-monospace, monospace; }\n',
        'grimoire/COLORS.md': '# Colors\n',
        'index.html': '<!doctype html><html><body><div id="app"></div><script type="module" src="/src/main.tsx"></script></body></html>\n',
        'src/h.ts':
          'export function h(tag: string, props: Record<string, string> | null, ...children: unknown[]) {\n' +
          '  return { tag, props, children };\n}\n',
        'src/main.tsx':
          "import './styles/shared.css';\nimport './styles/index.css';\nimport { App } from './App';\n" +
          'document.body.dataset.app = JSON.stringify(App());\n',
        'src/App.tsx': `${jsx('./h')}import { Panel } from "./panels/Panel";\nexport const App = () => <main class="display:grid gap:12px">{Panel()}</main>;\n`,
        'src/panels/Panel.tsx': `${jsx('../h')}import { Badge } from "../widgets/Badge";\nexport const Panel = () => <section class="padding:16px color:$accent">{Badge()}</section>;\n`,
        'src/widgets/Badge.tsx': `${jsx('../h')}export const Badge = () => <span class="font-family:var(--mono) {:hover}opacity:0.8">ok</span>;\n`,
      });
      const builder = await vite.createBuilder({
        root,
        configFile: false,
        logLevel: 'silent',
        plugins: [grimoire({ bin: ENGINE })],
      });
      await builder.buildApp();
      const css = bundleCss(root);
      for (const part of [/display:\s*grid/, /#35f|#3355ff/, /box-sizing:\s*border-box/, /:hover/]) assert.match(css, part);

      const { lines } = await listening(t, root);
      assert.deepEqual(lines.error, []);
      fs.writeFileSync(
        path.join(root, 'src', 'widgets', 'Badge.tsx'),
        `${jsx('../h')}export const Badge = () => <span class="font-family:var(--mono) margin-left:4px">ok</span>;\n`,
      );
      await waitFor(
        () => fs.readFileSync(path.join(root, 'src', 'styles', 'index.css'), 'utf8').includes('4px'),
        'the edited component in the output',
      );
    });
  });
}
