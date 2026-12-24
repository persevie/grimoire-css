import {
  mkdir,
  readFile,
  writeFile,
  copyFile,
  rename,
  readdir,
} from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { resolve, join } from "node:path";
import { build } from "esbuild";
import { defaultTargets } from "./pipeline.mjs";
const root = fileURLToPath(new URL(".", import.meta.url)),
  out = join(root, ".output");
await mkdir(out, { recursive: true });
const wasmOpt = process.env.WASM_OPT || "wasm-opt";
if (
  !/^wasm-opt version 133(?:\s|$)/.test(
    execFileSync(wasmOpt, ["--version"], { encoding: "utf8" }),
  )
)
  throw Error("Binaryen wasm-opt 133 required");
execFileSync(
  "cargo",
  [
    "build",
    "--release",
    "--locked",
    "--manifest-path",
    join(root, "engine/Cargo.toml"),
    "--target",
    "wasm32-unknown-unknown",
  ],
  {
    stdio: "inherit",
    env: {
      ...process.env,
      CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS:
        '--cfg getrandom_backend="wasm_js"',
    },
  },
);
const bindgen = process.env.WASM_BINDGEN || "wasm-bindgen";
if (
  !execFileSync(bindgen, ["--version"], { encoding: "utf8" }).includes(
    "0.2.130",
  )
)
  throw Error("wasm-bindgen 0.2.130 required");
execFileSync(bindgen, [
  join(
    root,
    "engine/target/wasm32-unknown-unknown/release/browser_editor_engine.wasm",
  ),
  "--target",
  "web",
  "--out-dir",
  out,
  "--out-name",
  "grimoire",
]);
const wasm = join(out, "grimoire_bg.wasm");
// Keep full engine features/data. O3 preserves warm speed better than Oz here.
execFileSync(wasmOpt, [
  wasm,
  "-O3",
  "--strip-debug",
  "--strip-producers",
  "-o",
  wasm + ".optimized",
]);
await rename(wasm + ".optimized", wasm);
for (const file of [
  "worker.mjs",
  "editor.mjs",
  "tailwind-theme.mjs",
  "pipeline.mjs",
])
  await copyFile(join(root, file), join(out, file));
for (const file of ["editor.css", "model.mjs"])
  await copyFile(join(root, "../studio", file), join(out, file));
let html = await readFile(join(root, "../studio/index.html"), "utf8");
html = html.replace(
  /<a\b(?=[^>]*\bid="published")[^>]*>[\s\S]*?<\/a\s*>/,
  "<span>Browser edition · no compilation server</span>",
);
html = html.replace(
  "</form>",
  `<label>Browser targets<input name="targets" value="${defaultTargets}" spellcheck="false"></label></form>`,
);
await writeFile(
  join(out, "index.html"),
  html.replace("<title>Morrow Studio", "<title>Morrow Studio · Browser"),
);
await copyFile(
  join(root, "node_modules/culori/bundled/culori.min.mjs"),
  join(out, "culori.mjs"),
);
// Preserve the package's public ESM compiler and its actual static import graph.
const copied = new Set();
await mkdir(join(out, "tailwind"), { recursive: true });
async function copyModule(name) {
  if (copied.has(name)) return;
  copied.add(name);
  const text = await readFile(
    join(root, "node_modules/tailwindcss/dist", name),
    "utf8",
  );
  await writeFile(join(out, "tailwind", name), text);
  for (const match of text.matchAll(/(?:from|import)\s*["']\.\/([^"']+)["']/g))
    await copyModule(match[1]);
}
await copyModule("lib.mjs");
// Bundle the official query engine with all country and feature data.
const browserslistEntry = fileURLToPath(import.meta.resolve("browserslist"));
const processing = await build({
  entryPoints: [join(root, "tailwind-processing.mjs")],
  outfile: join(out, "tailwind-processing.mjs"),
  bundle: true,
  minify: true,
  format: "esm",
  platform: "browser",
  external: ["fs"],
  metafile: true,
  plugins: [
    {
      name: "browser-query-data",
      setup(api) {
        api.onResolve({ filter: /^\.\/node$/ }, (args) => {
          if (args.importer === browserslistEntry)
            return { path: join(root, "browserslist-env.cjs") };
        });
        api.onResolve({ filter: /^bundled:caniuse-/ }, (args) => ({
          path: args.path,
          namespace: "query-data",
        }));
        api.onLoad({ filter: /.*/, namespace: "query-data" }, async (args) => {
          const kind = args.path.endsWith("regions") ? "regions" : "features";
          const dir = join(root, "node_modules/caniuse-lite/data", kind);
          const files = (await readdir(dir))
            .filter((f) => f.endsWith(".js"))
            .sort();
          return {
            contents:
              "module.exports={" +
              files
                .map(
                  (f) =>
                    `${JSON.stringify(f.slice(0, -3))}:require(${JSON.stringify(join(dir, f))})`,
                )
                .join(",") +
              "}",
            loader: "js",
            resolveDir: root,
          };
        });
      },
    },
  ],
});
const adapter = join(root, "browserslist-env.cjs");
if (!Object.keys(processing.metafile.inputs).some((file) => resolve(file) === adapter))
  throw Error("The browser bundle is missing country and feature data.");
await mkdir(join(root, ".build"), { recursive: true });
await writeFile(
  join(root, ".build/processing-meta.json"),
  JSON.stringify(processing.metafile, null, 2),
);
execFileSync(wasmOpt, [
  join(root, "node_modules/lightningcss-wasm/lightningcss_node.wasm"),
  "-O3",
  "--strip-debug",
  "--strip-producers",
  "-o",
  join(out, "lightningcss_node.wasm"),
]);
console.log(`Browser-only delivery: ${out}`);
