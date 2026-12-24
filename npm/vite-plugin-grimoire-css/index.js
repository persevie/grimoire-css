// Vite plugin that runs the Grimoire CSS command line tool: `grimoire_css build` in the project root.
import { spawn } from 'node:child_process';
import { statSync } from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { stripVTControlCharacters } from 'node:util';

const PLUGIN = 'grimoire-css';
const CLI_PACKAGE = '@persevie/grimoire-css';
// Wait for a quiet moment: an editor or a formatter often writes several files at once.
const QUIET_MS = 50;
// The watcher of Vite reports a replaced file within this time, or it lost the event.
const REPORT_MS = 200;
// The engine prepares its outputs in a temporary directory next to them, also when nothing changes.
const STAGE = /[\\/]\.grimoire-stage-\d+-\d+(?:[\\/]|$)/;
const WARNING = /^- (warning: |Project ')/;

/** @param {{ root?: string, bin?: string }} [options] */
export default function grimoire(options = {}) {
  for (const key of ['root', 'bin']) {
    if (options[key] !== undefined && typeof options[key] !== 'string') {
      throw new TypeError(`[${PLUGIN}] The option '${key}' must be a string.`);
    }
  }
  let config;
  let engine;
  // `vite build`: the first environment runs the engine, the others use its output.
  let appBuild = false;
  let ranInAppBuild = false;
  let watchChanged = false;
  let stopDev;

  return {
    name: PLUGIN,
    // One plugin object for all environments, so that a build runs the engine once.
    sharedDuringBuild: true,

    configResolved(resolved) {
      if (engine) return;
      config = resolved;
      const root = path.resolve(resolved.root, options.root ?? '.');
      engine = createEngine(options.bin ? path.resolve(root, options.bin) : packageBinary(root), root);
    },

    buildApp: {
      order: 'pre',
      handler() {
        appBuild = true;
        ranInAppBuild = false;
      },
    },

    watchChange() {
      watchChanged = true;
    },

    async buildStart() {
      if (config.command !== 'build') return;
      if (appBuild && ranInAppBuild && !watchChanged) return;
      ranInAppBuild = true;
      watchChanged = false;
      const result = await engine.run();
      if (!result.ok) this.error(result.text);
      engine.warn(result, config.logger);
    },

    async configureServer(server) {
      stopDev = await startDev(server, engine, config.logger);
    },

    async closeBundle() {
      // A dev server closes each environment; the first call stops the dev work.
      const stop = stopDev;
      stopDev = undefined;
      if (stop) await stop();
    },
  };
}

function packageBinary(root) {
  const require = createRequire(path.join(root, 'package.json'));
  let cli;
  try {
    cli = require(CLI_PACKAGE);
  } catch (error) {
    if (error.code === 'MODULE_NOT_FOUND' && error.message.includes(`'${CLI_PACKAGE}'`)) {
      throw new Error(
        `[${PLUGIN}] Cannot find the package ${CLI_PACKAGE} from ${root}. ` +
          `Install it with \`npm i -D ${CLI_PACKAGE}\`, or set the option \`bin\` to the path of a grimoire_css binary.`,
      );
    }
    throw error;
  }
  try {
    return cli.binaryPath();
  } catch (error) {
    throw new Error(`[${PLUGIN}] ${error.message} Then set the option \`bin\` to the path of that binary.`);
  }
}

// Runs `bin build` in `root`, one process at a time.
function createEngine(bin, root) {
  let child;
  let previousWarnings = '';
  let queue = Promise.resolve();

  function runOnce() {
    return new Promise((resolve) => {
      let output = '';
      let errors = '';
      child = spawn(bin, ['build'], { cwd: root, stdio: ['ignore', 'pipe', 'pipe'], windowsHide: true });
      child.stdout.setEncoding('utf8').on('data', (text) => (output += text));
      child.stderr.setEncoding('utf8').on('data', (text) => (errors += text));
      child.on('error', (error) => {
        child = undefined;
        resolve({ ok: false, output: '', text: `Cannot start ${bin}: ${error.message}` });
      });
      child.on('close', (code, signal) => {
        child = undefined;
        const text = stripVTControlCharacters([output, errors].join('\n')).trim();
        const status = signal ? `${bin} stopped by ${signal}.` : `${bin} exited with ${code}.`;
        resolve({ ok: code === 0, output, text: code === 0 ? text : text || status });
      });
    });
  }

  return {
    root,
    run() {
      const result = queue.then(runOnce);
      queue = result;
      return result;
    },
    // Stops a running process and waits until it exits.
    async stop() {
      const running = child;
      if (running) {
        const exited = new Promise((resolve) => running.once('close', resolve));
        running.kill();
        await exited;
      }
      await queue;
    },
    // Logs the warning lines of the engine when they differ from the previous build.
    warn(result, logger) {
      const lines = result.output
        .split(/\r?\n/)
        .filter((line) => WARNING.test(line))
        .map((line) => stripVTControlCharacters(line.slice(2)));
      const key = lines.join('\n');
      if (key === previousWarnings) return;
      previousWarnings = key;
      for (const line of lines) logger.warn(`[${PLUGIN}] ${line}`, { timestamp: true });
    },
  };
}

async function startDev(server, engine, logger) {
  const client = server.environments.client.moduleGraph;
  let timer;
  let running = false;
  let again = false;
  let closed = false;
  let error;
  let reportTimer;
  // The state of each .css file at its last watcher event, and the imported outputs to compare with it.
  const reported = new Map();
  const unconfirmed = new Set();

  const sendError = (socket) => {
    const payload = { type: 'error', err: { message: error, stack: '', plugin: PLUGIN } };
    if (socket) socket.send(JSON.stringify(payload));
    else server.ws.send(payload);
  };
  const onConnection = (socket) => {
    if (error !== undefined) sendError(socket);
  };

  const fileState = (file) => {
    const stat = statSync(file, { throwIfNoEntry: false });
    return stat?.isFile() ? `${stat.mtimeMs}:${stat.size}` : undefined;
  };
  const isImported = (file) => client.getModulesByFile(file.replaceAll('\\', '/'))?.size > 0;

  // The state of each .css file that the client imports or that Vite watches: the watcher can miss
  // an output that appears while it reads the directories. The files under grimoire/ are inputs:
  // an edit of one during a run is not an output.
  const inputs = path.join(engine.root, 'grimoire');
  const cssFiles = () => {
    const files = [...client.fileToModulesMap.keys()].map((file) => path.normalize(file));
    for (const [directory, names] of Object.entries(server.watcher.getWatched())) {
      for (const name of names) files.push(path.join(directory, name));
    }
    const states = new Map();
    for (const file of files) {
      if (!file.endsWith('.css') || file.startsWith(inputs + path.sep) || states.has(file)) continue;
      const state = fileState(file);
      if (state) states.set(file, state);
    }
    return states;
  };

  // Vite updates an imported output on a watcher event. The watcher can lose the event of a
  // file that the engine replaces, so the plugin repeats an event that did not come.
  const confirmReports = () => {
    reportTimer = undefined;
    const files = [...unconfirmed];
    unconfirmed.clear();
    for (const file of files) {
      const state = fileState(file);
      if (state && reported.get(file) !== state) server.watcher.emit('change', file);
    }
  };

  async function build() {
    const before = cssFiles();
    const result = await engine.run();
    if (closed) return;
    if (!result.ok) {
      error = result.text;
      logger.error(`[${PLUGIN}] ${error}`, { timestamp: true });
      sendError();
      return;
    }
    engine.warn(result, logger);
    if (error !== undefined) {
      error = undefined;
      logger.info(`[${PLUGIN}] The build passes again.`, { timestamp: true });
      // The Vite client removes the overlay on an update.
      server.ws.send({ type: 'update', updates: [] });
    }
    let reload = false;
    for (const [file, state] of cssFiles()) {
      if (!before.has(file) || before.get(file) === state) continue;
      if (isImported(file)) unconfirmed.add(file);
      else reload = true;
    }
    // A <link> loads the output; Vite does not update it.
    if (reload) server.ws.send({ type: 'full-reload', path: '*' });
    if (unconfirmed.size) reportTimer ??= setTimeout(confirmReports, REPORT_MS);
  }

  async function start() {
    running = true;
    do {
      again = false;
      await build();
    } while (again && !closed);
    running = false;
  }

  const onEvent = (file) => {
    if (STAGE.test(file)) return;
    if (file.endsWith('.css')) reported.set(file, fileState(file));
    clearTimeout(timer);
    timer = setTimeout(() => {
      timer = undefined;
      if (running) again = true;
      else start();
    }, QUIET_MS);
  };

  server.watcher.add(inputs);
  for (const event of ['add', 'change', 'unlink']) server.watcher.on(event, onEvent);
  server.ws.on('connection', onConnection);
  await start();

  return async () => {
    closed = true;
    clearTimeout(timer);
    clearTimeout(reportTimer);
    for (const event of ['add', 'change', 'unlink']) server.watcher.off(event, onEvent);
    server.ws.off('connection', onConnection);
    await engine.stop();
  };
}
