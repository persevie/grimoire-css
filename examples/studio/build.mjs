import { mkdir, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import { Grimoire, Tailwind, tailwindTheme } from "./adapters.mjs";
import {
  initialState,
  locations,
  document,
  reset,
  candidates,
  render,
} from "./model.mjs";
const root = fileURLToPath(new URL(".", import.meta.url));
const g = new Grimoire(),
  t = new Tailwind();

try {
  for (const stack of ["grimoire", "tailwind"]) {
    const dir = join(root, ".output", stack);
    await mkdir(join(dir, "packages/design"), { recursive: true });
    await writeFile(join(dir, "packages/design/reset.css"), reset);
    const config = {
      projects: [],
      shared: [
        {
          output: "packages/design/base.css",
          styles: ["packages/design/reset.css"],
        },
      ],
      critical: [],
    };
    for (let project = 0; project < 10; project++) {
      const app = `apps/site-${project}`;
      await mkdir(join(dir, app), { recursive: true });
      const state = initialState(project);
      const theme =
        stack === "grimoire"
          ? await g.theme(state.brand)
          : tailwindTheme(state.brand, state.dark);
      const result = render(stack, state, theme);
      const head = `<link rel="stylesheet" href="../../packages/design/base.css"><link rel="stylesheet" href="site.css">`;
      let html = document(`Morrow / ${locations[project]}`, result.html, head);
      if (stack === "grimoire") {
        config.projects.push({
          projectName: `site-${project}`,
          inputPaths: [`${app}/index.html`],
          output: `${app}/site.css`,
          excludeImplicitInputs: true,
        });
        // Critical styles accept spells, not a DOM extraction algorithm.
        config.critical.push({
          fileToInlinePaths: [`${app}/index.html`],
          styles: ["packages/design/reset.css", ...candidates(result.critical)],
        });
      } else {
        const critical = await new Tailwind().compile(project, result.critical);
        html = html.replace(
          "</head>",
          `<style data-studio-critical-css>${reset}${critical.css}</style></head>`,
        );
        const remaining = await t.compile(
          project,
          result.html,
          new Set(candidates(result.critical)),
        );
        await writeFile(join(dir, `${app}/site.css`), remaining.css);
      }
      await writeFile(join(dir, `${app}/index.html`), html);
    }
    if (stack === "grimoire") {
      await mkdir(join(dir, "grimoire/config"), { recursive: true });
      await writeFile(
        join(dir, "grimoire/config/grimoire.config.json"),
        JSON.stringify(config, null, 2) + "\n",
      );
      execFileSync(
        join(root, "../../target/release/grimoire_css"),
        ["build", "--optimize"],
        { cwd: dir, stdio: "inherit" },
      );
    } else await writeFile(join(dir, "packages/design/base.css"), reset);
  }
  console.log("Built ten sites per stack with shared and critical CSS.");
} finally {
  g.close();
}
