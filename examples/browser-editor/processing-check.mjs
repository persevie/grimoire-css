import assert from "node:assert/strict";
import {
  readFile,
  writeFile,
  mkdir,
  mkdtemp,
  cp,
  copyFile,
  rm,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { resolve, join } from "node:path";
import { pathToFileURL, fileURLToPath } from "node:url";
import browserslist from "browserslist";
import { serve } from "./serve.mjs";
const root = fileURLToPath(new URL(".", import.meta.url));
const out = resolve(
  process.env.EVIDENCE || "/private/tmp/browser-editor-processing-check",
);
await mkdir(out, { recursive: true });
const fixtures = JSON.parse(
  await readFile(join(root, "processing-fixtures.json")),
);
const { chromium } = await import(
  process.env.PLAYWRIGHT
    ? pathToFileURL(process.env.PLAYWRIGHT)
    : "playwright-core"
);
const original = await mkdtemp(join(tmpdir(), "browser-editor-original-"));
await cp(join(root, ".output"), original, { recursive: true });
await copyFile(
  join(root, "node_modules/lightningcss-wasm/lightningcss_node.wasm"),
  join(original, "lightningcss_node.wasm"),
);
const host = await serve(join(root, ".output"), 0),
  rawHost = await serve(original, 0);
const browser = await chromium.launch({
  executablePath:
    process.env.CHROME ||
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  headless: true,
});
const result = {
  status: "Running",
  chrome: browser.version(),
  fixtures,
  processing: [],
  offline: [],
};
try {
  for (const [name, server] of [
    ["optimized", host],
    ["original", rawHost],
  ]) {
    const page = await browser.newPage();
    await page.goto(server.url + "/editor.css");
    const outputs = await page.evaluate(async (f) => {
      const p = await import("/tailwind-processing.mjs");
      const t = await import("/tailwind/lib.mjs");
      const g = await import("/grimoire.js");
      await Promise.all([p.initialize(), g.default()]);
      const raw = (await t.compile("@tailwind utilities;")).build(
        f.tailwind.split(" "),
      );
      const html = `<div class="${f.grimoire}"><a>Link</a></div>`;
      const queries = Object.fromEntries(
        f.queries.map((q) => [q, p.resolveTargets(q)]),
      );
      const errors = {};
      for (const q of f.invalid) {
        errors[q] = {};
        for (const [engine, run] of [
          ["grimoire", () => g.compile(html, q)],
          ["tailwind", () => p.optimize(raw, q)],
        ]) {
          try {
            run();
            errors[q][engine] = null;
          } catch (e) {
            errors[q][engine] = String(e);
          }
        }
      }
      const compiled = f.targets.map((query) => ({
        query,
        grimoire: g.compile(html, query),
        tailwind: p.optimize(raw, query),
      }));
      const gQueries = f.queries.map((query) => ({
        query,
        css: g.compile(html, query),
      }));
      const nested = p.optimize(f.nestedCss, "safari 12");
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = 1;
      const ctx = canvas.getContext("2d", { willReadFrequently: true });
      function pixel(color) {
        ctx.clearRect(0, 0, 1, 1);
        ctx.fillStyle = color;
        ctx.fillRect(0, 0, 1, 1);
        return [...ctx.getImageData(0, 0, 1, 1).data];
      }
      const oraclePixel = pixel("oklch(60% .2 30)");
      const rendered = [];
      for (const row of compiled)
        for (const engine of ["grimoire", "tailwind"]) {
          const style = document.createElement("style");
          style.textContent = row[engine];
          const div = document.createElement("div");
          div.className = f[engine];
          div.innerHTML = "<a>Link</a>";
          document.head.append(style);
          document.body.append(div);
          const computed = getComputedStyle(div),
            child = getComputedStyle(div.firstChild);
          rendered.push({
            query: row.query,
            engine,
            margin: computed.margin,
            appearance: computed.appearance,
            userSelect: child.userSelect,
            pixel: pixel(computed.backgroundColor),
          });
          style.remove();
          div.remove();
        }
      return {
        raw,
        queries,
        errors,
        compiled,
        gQueries,
        nested,
        rendered,
        oraclePixel,
      };
    }, fixtures);
    result.processing.push({ name, outputs });
    for (const q of fixtures.queries)
      assert.deepEqual(outputs.queries[q].browsers, browserslist(q), q);
    assert.deepEqual(outputs.queries["and_chr 120, and_ff 121"].targets, {
      chrome: 156 << 16,
      firefox: 158 << 16,
    });
    for (const q of fixtures.invalid)
      for (const stack of ["grimoire", "tailwind"])
        assert(outputs.errors[q][stack], `${stack} must reject ${q}`);
    for (const row of outputs.compiled)
      for (const stack of ["grimoire", "tailwind"]) {
        const css = row[stack];
        assert.match(css, /margin:0[;}]/);
        if (row.query === "safari 12") {
          assert.match(css, /-webkit-appearance:none/);
          assert.match(css, /-webkit-user-select:none/);
          assert.doesNotMatch(css, /background-color:oklch\(/);
          assert.doesNotMatch(css, /\{[^{}]*&\s*>/);
        }
      }
    assert.match(outputs.nested, /\.card>a\{/);
    assert.doesNotMatch(outputs.nested, /&/);
    assert.match(outputs.nested, /-webkit-appearance:none/);
    for (const r of outputs.rendered) {
      assert.equal(r.margin, "0px");
      assert.equal(r.appearance, "none");
      assert.equal(r.userSelect, "none");
      assert(
        r.pixel.every((v, i) => Math.abs(v - outputs.oraclePixel[i]) <= 1),
        "color lowering must preserve rendered color",
      );
    }
    // The raw Tailwind output must fail at least one required transformation.
    assert(
      !/margin:0[;}]/.test(outputs.raw) ||
        /background-color:oklch\(/.test(outputs.raw) ||
        /\{[^{}]*&\s*>/.test(outputs.raw),
    );
    await page.close();
  }
  assert.deepEqual(
    result.processing[0].outputs,
    result.processing[1].outputs,
    "WASM optimization preserves outputs",
  );
  for (const stack of ["grimoire", "tailwind"]) {
    const context = await browser.newContext();
    const page = await context.newPage();
    const requests = [];
    context.on("request", (r) => requests.push(r.url()));
    await page.goto(host.url + "/?engine=" + stack);
    await page.waitForFunction(
      () => document.querySelector("#status").dataset.revision,
    );
    await context.setOffline(true);
    const count = requests.length;
    for (const query of [
      "safari 12",
      "> 1% in DE",
      "supports flexbox",
      "firefox 115, chrome 120",
    ]) {
      const revision = await page
        .locator("#status")
        .getAttribute("data-revision");
      await page.locator("[name=targets]").fill(query);
      await page.waitForFunction((previous) => {
        const s = document.querySelector("#status");
        return s.dataset.revision !== previous && s.dataset.error === "false";
      }, revision);
      const computed = await page.locator("iframe").evaluate((f) => {
        const d = f.contentDocument;
        return {
          gap: getComputedStyle(d.querySelector("[data-grid]")).gap,
          color: getComputedStyle(d.querySelector("[data-check=cta]"))
            .backgroundColor,
        };
      });
      assert.equal(computed.gap, "20px");
      assert.equal(computed.color, "rgb(36, 92, 70)");
      result.offline.push({ stack, query, computed });
    }
    const css = await page.locator("#css-preview").textContent();
    await page.locator("[name=targets]").fill("unknown-browser 900");
    await page.waitForFunction(
      () => document.querySelector("#status").dataset.error === "true",
    );
    assert.equal(await page.locator("#css-preview").textContent(), css);
    assert.equal(requests.length, count);
    await context.close();
  }
  result.status = "Pass";
  console.log(
    "Processing, query oracle, WASM equivalence, bypass negative control and offline targets: Pass",
  );
} catch (e) {
  result.status = "Fail";
  result.error = e.stack;
  throw e;
} finally {
  await writeFile(
    join(out, "processing.json"),
    JSON.stringify(result, null, 2),
  );
  await browser.close();
  await host.close();
  await rawHost.close();
  await rm(original, { recursive: true });
}
