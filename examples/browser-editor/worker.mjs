import { render, validate } from "./model.mjs";
import { defaultTargets } from "./pipeline.mjs";
let grimoire, tailwind, themer, processing;
let grimoireCompiler, grimoireTargets;
const projects = new Map();
const input =
  "@theme { --spacing: .25rem; --font-sans: system-ui, sans-serif; --text-xs: .75rem; --text-2xl: 1.5rem; --font-weight-normal: 400; --font-weight-medium: 500; --font-weight-bold: 700; --radius-lg: .5rem; } @tailwind utilities;";
const candidates = (html) => [
  ...new Set(
    [...html.matchAll(/class="([^"]*)"/g)]
      .flatMap((m) => m[1].split(/\s+/))
      .filter(Boolean),
  ),
];
self.onmessage = async ({ data: request }) => {
  try {
    const state = validate(request.state);
    const targets = request.targets ?? defaultTargets;
    let theme;
    if (request.stack === "grimoire") {
      if (!grimoire) {
        grimoire = await import("./grimoire.js");
        await grimoire.default();
      }
      theme = JSON.parse(grimoire.theme(state.brand));
    } else if (request.stack === "tailwind") {
      tailwind ??= await import("./tailwind/lib.mjs");
      themer ??= await import("./tailwind-theme.mjs");
      processing ??= await import("./tailwind-processing.mjs");
      await processing.initialize();
      theme = themer.tailwindTheme(state.brand, state.dark);
    } else throw Error("Unknown engine");
    const { html } = render(request.stack, state, theme);
    const started = performance.now();
    let css;
    if (request.stack === "grimoire") {
      if (!grimoireCompiler || grimoireTargets !== targets) {
        grimoireCompiler?.free();
        grimoireCompiler = undefined;
        grimoireCompiler = new grimoire.Compiler(targets);
        grimoireTargets = targets;
      }
      css = grimoireCompiler.compile(html);
    } else {
      const next = new Set(candidates(html));
      let p = projects.get(state.project);
      if (!p || [...p.candidates].some((c) => !next.has(c)))
        p = { compiler: await tailwind.compile(input) };
      p.candidates = next;
      css = processing.optimize(p.compiler.build([...next]), targets);
      projects.set(state.project, p);
    }
    self.postMessage({
      revision: request.revision,
      ok: true,
      result: {
        html,
        css,
        state,
        theme,
        engineMs: performance.now() - started,
      },
    });
  } catch (error) {
    self.postMessage({
      revision: request.revision,
      ok: false,
      error: error.message || String(error),
    });
  }
};
