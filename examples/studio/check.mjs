// Assertions use observable DOM/CSS, independent color math and file hashes.
import assert from "node:assert/strict";
import { readFile, writeFile, readdir, mkdir } from "node:fs/promises";
import { createHash } from "node:crypto";
import { resolve, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { execFileSync } from "node:child_process";
import { start } from "./server.mjs";
const root = fileURLToPath(new URL(".", import.meta.url));
const out = resolve(process.env.EVIDENCE || "/private/tmp/studio-run");
await mkdir(out, { recursive: true });
const { chromium } = await import(
  process.env.PLAYWRIGHT
    ? pathToFileURL(process.env.PLAYWRIGHT)
    : "playwright-core"
);
const receipts = [],
  responses = [],
  samples = { grimoire: [], tailwind: [] };
let browser, host;
const hash = (x) => createHash("sha256").update(x).digest("hex");
async function files(dir) {
  const result = {};
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    if (["node_modules", "target"].includes(entry.name)) continue;
    const path = join(dir, entry.name);
    if (entry.isDirectory()) Object.assign(result, await files(path));
    else result[path.slice(root.length)] = hash(await readFile(path));
  }
  return result;
}
function record(id, data = {}) {
  receipts.push({ id, ...data, status: "Pass" });
}
async function api(stack, state, expected = 200) {
  const started = performance.now();
  const response = await fetch(host.url + "/api/preview", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ stack, state, revision: 1 }),
  });
  const result = await response.json();
  const ms = performance.now() - started;
  responses.push({ stack, state, http: response.status, ms, result });
  assert.equal(response.status, expected, JSON.stringify(result));
  return { result, ms };
}
// Independently sample rendered colors via canvas, avoiding serialization differences.
async function observe(page) {
  return page.evaluate(() => {
    const color = (element, key) => {
      const c = document.createElement("canvas");
      c.width = c.height = 1;
      const x = c.getContext("2d", { willReadFrequently: true });
      x.fillStyle = getComputedStyle(element)[key];
      x.fillRect(0, 0, 1, 1);
      return [...x.getImageData(0, 0, 1, 1).data];
    };
    const geom = (e) => {
      const r = e.getBoundingClientRect();
      const s = getComputedStyle(e);
      return {
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
        font: s.fontSize,
        color: color(e, "color"),
        background: color(e, "backgroundColor"),
      };
    };
    const grid = document.querySelector("[data-grid]"),
      card = document.querySelector("[data-card]"),
      cta = document.querySelector("[data-check=cta]");
    return {
      critical: Object.fromEntries(
        [...document.querySelectorAll("[data-check]")].map((e) => [
          e.dataset.check,
          geom(e),
        ]),
      ),
      gap: getComputedStyle(grid).gap,
      radius: getComputedStyle(card).borderRadius,
      columns: getComputedStyle(grid).gridTemplateColumns.split(" ").length,
      cards: document.querySelectorAll("[data-card]").length,
      surface: color(document.querySelector("main"), "backgroundColor"),
      edge: color(card, "borderTopColor"),
      accent: color(cta, "backgroundColor"),
      ink: color(cta, "color"),
      overflow: document.documentElement.scrollWidth > innerWidth,
    };
  });
}
function near(a, b) {
  assert(Math.abs(a - b) <= 1, `${a} != ${b}`);
}
function sameCritical(a, b) {
  for (const key of ["header", "hero", "cta"]) {
    for (const property of ["x", "y", "width", "height"])
      near(a[key][property], b[key][property]);
    assert.equal(a[key].font, b[key].font);
    assert.deepEqual(a[key].color, b[key].color);
    assert.deepEqual(a[key].background, b[key].background);
  }
}
const luma = (rgb) =>
  rgb
    .slice(0, 3)
    .map((c) => c / 255)
    .reduce(
      (s, c, i) =>
        s +
        (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4) *
          [0.2126, 0.7152, 0.0722][i],
      0,
    );
const contrast = (a, b) =>
  (Math.max(luma(a), luma(b)) + 0.05) / (Math.min(luma(a), luma(b)) + 0.05);
try {
  // Native repeat build: all delivered bytes remain equal; exactly one inline critical block.
  const beforeBuild = await files(join(root, ".output"));
  execFileSync(
    resolve(root, "../../target/release/grimoire_css"),
    ["build", "--optimize"],
    { cwd: join(root, ".output/grimoire"), stdio: "pipe" },
  );
  assert.deepEqual(await files(join(root, ".output")), beforeBuild);
  record("idempotent-build");
  for (const stack of ["grimoire", "tailwind"])
    for (let i = 0; i < 10; i++) {
      const html = await readFile(
        join(root, ".output", stack, `apps/site-${i}/index.html`),
        "utf8",
      );
      assert.equal(
        (html.match(/<style data-(grimoire|studio)-critical-css>/g) || [])
          .length,
        1,
      );
      const css = await readFile(
        join(root, ".output", stack, `apps/site-${i}/site.css`),
        "utf8",
      );
      assert(css.length > 0);
    }
  for (const stack of ["grimoire", "tailwind"]) {
    const hashes = await Promise.all(
      Array.from({ length: 10 }, (_, i) =>
        readFile(join(root, ".output", stack, `apps/site-${i}/site.css`)).then(
          hash,
        ),
      ),
    );
    assert.equal(new Set(hashes).size, 10);
  }
  record("twenty-deliverables");
  host = await start(0);
  browser = await chromium.launch({
    executablePath:
      process.env.CHROME ||
      "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    headless: true,
  });
  const context = await browser.newContext(),
    page = await context.newPage();
  for (const width of [390, 1280]) {
    await page.setViewportSize({ width, height: 900 });
    for (const stack of ["grimoire", "tailwind"])
      for (let project = 0; project < 10; project++) {
        const url = `${host.url}/.output/${stack}/apps/site-${project}/index.html`;
        await page.goto(url);
        const full = await observe(page);
        assert(!full.overflow);
        assert.equal(full.gap, `${20 + project}px`);
        assert.equal(full.radius, `${16 + (project % 5)}px`);
        assert(contrast(full.accent, full.ink) >= 4.5);
        assert.equal(full.columns, width >= 700 ? 3 : 1);
        await page.route("**/*.css", (route) => route.abort());
        await page.goto(url);
        const blocked = await observe(page);
        sameCritical(full.critical, blocked.critical);
        // Selected critical CSS is genuinely needed, not an empty/unused delivery feature.
        if (project === 0) {
          await page
            .locator("style")
            .evaluateAll((nodes) => nodes.forEach((n) => n.remove()));
          const removed = await observe(page);
          assert.throws(() => sameCritical(full.critical, removed.critical));
          record("critical-css-removed", { stack, width });
        }
        await page.unroute("**/*.css");
        record("critical-css", { stack, width, project });
      }
  }
  const beforeLive = await files(root);
  const base = {
    project: 0,
    brand: "#245c46",
    dark: false,
    layout: "grid",
    gap: 20,
    radius: 16,
    rooms: 3,
  };
  for (const stack of ["grimoire", "tailwind"]) {
    const snapshots = [];
    for (let project = 0; project < 10; project++)
      snapshots.push((await api(stack, { ...base, project })).result.css);
    const snapshotBefore = await host.snapshot(stack);
    const edited = (
      await api(stack, {
        ...base,
        gap: 23,
        radius: 17,
        layout: "list",
        rooms: 2,
        brand: "hsl(210 50% 40%)",
      })
    ).result;
    assert.notEqual(edited.css, snapshots[0]);
    assert(
      !edited.css.includes(stack === "grimoire" ? "gap:20px" : "gap: 20px"),
    );
    const snapshotAfter = await host.snapshot(stack);
    for (let project = 1; project < 10; project++)
      assert.equal(snapshotAfter[project], snapshotBefore[project]);
    record("output-isolation", { stack });
    await api(stack, { ...base, brand: "not-a-color" }, 400);
    record("invalid-color-rejected", { stack });
    // Real generated CSS goes through the browser, not a renderer-specific expected stylesheet.
    for (const dark of [false, true])
      for (const [brand, channels] of [
        ["#245c46", [36, 92, 70]],
        ["hsl(210 50% 40%)", [51, 102, 153]],
        ["#d8ad4a", [216, 173, 74]],
      ]) {
        const state = {
          ...base,
          gap: 23,
          radius: 17,
          brand,
          dark,
          layout: "list",
          rooms: 2,
        };
        const { result } = await api(stack, state);
        await page.setViewportSize({ width: 1280, height: 900 });
        await page.setContent(
          `<style>*{box-sizing:border-box}body{margin:0}</style><style>${result.css}</style>${result.html}`,
        );
        const observed = await observe(page);
        assert.equal(observed.gap, "23px");
        assert.equal(observed.radius, "17px");
        assert.equal(observed.columns, 1);
        assert.equal(observed.cards, 2);
        assert(!observed.overflow);
        observed.accent.slice(0, 3).forEach((c, i) => near(c, channels[i]));
        const paper = dark ? [16, 26, 23] : [255, 255, 255],
          weight = dark ? 0.18 : 0.06;
        observed.surface
          .slice(0, 3)
          .forEach((c, i) =>
            near(c, channels[i] * weight + paper[i] * (1 - weight)),
          );
        observed.edge
          .slice(0, 3)
          .forEach((c, i) => near(c, channels[i] * 0.32 + paper[i] * 0.68));
        assert(contrast(observed.accent, observed.ink) >= 4.5);
        if (brand === "hsl(210 50% 40%)")
          assert.equal(result.theme.complement.toLowerCase(), "#996633");
        record("live-colors", { stack, brand, dark, observed });
      }
    for (let i = 0; i < 23; i++) {
      const { ms } = await api(stack, {
        ...base,
        gap: 8 + i,
        radius: i,
        brand: i % 2 ? "#245c46" : "#a44a22",
      });
      if (i >= 3) samples[stack].push(ms);
    }
    const sorted = [...samples[stack]].sort((a, b) => a - b),
      p95 = sorted[Math.ceil(sorted.length * 0.95) - 1];
    assert(p95 <= 500, `${stack} p95 ${p95}`);
    record("edit-latency", {
      stack,
      median: (sorted[9] + sorted[10]) / 2,
      p95,
      samples: samples[stack],
    });
  }
  // Browser interactions, latest-wins input and same preview document identity.
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.goto(host.url + "/");
  await page.waitForFunction(
    () => document.querySelector("#status").dataset.revision,
  );
  let navigations = 0;
  page.on("framenavigated", (f) => {
    if (f.parentFrame()) navigations++;
  });
  for (const stack of ["grimoire", "tailwind"]) {
    await page.locator("#engine").selectOption(stack);
    await page.locator("[name=brand]").fill("#245c46");
    await page.locator("[name=layout]").selectOption("list");
    await page.locator("[name=radius]").fill("17");
    await page.locator("[name=gap]").fill("23");
    await page.waitForFunction(() => {
      const d = document.querySelector("iframe").contentDocument;
      return (
        d.querySelector("[data-grid]") &&
        getComputedStyle(d.querySelector("[data-grid]")).gap === "23px" &&
        getComputedStyle(d.querySelector("[data-card]")).borderRadius === "17px"
      );
    });
    const old = await page
      .locator("iframe")
      .evaluate(
        (f) => f.contentDocument.getElementById("live-css").textContent,
      );
    await page.locator("[name=brand]").fill("invalid-brand");
    await page.waitForFunction(
      () => document.querySelector("#status").dataset.error === "true",
    );
    assert.equal(
      await page
        .locator("iframe")
        .evaluate(
          (f) => f.contentDocument.getElementById("live-css").textContent,
        ),
      old,
    );
    await page.locator("[name=brand]").fill("hsl(210 50% 40%)");
    await page.locator("[name=gap]").evaluate((e) => {
      for (const x of [8, 9, 10, 11, 12, 29]) {
        e.value = x;
        e.dispatchEvent(new Event("input", { bubbles: true }));
      }
    });
    await page.waitForFunction(
      () =>
        getComputedStyle(
          document
            .querySelector("iframe")
            .contentDocument.querySelector("[data-grid]"),
        ).gap === "29px",
    );
    await page.screenshot({
      path: join(out, `editor-${stack}.png`),
      fullPage: true,
    });
    record("editor", { stack });
  }
  assert.equal(navigations, 0);
  record("no-navigation");
  assert.deepEqual(await files(root), beforeLive);
  record("no-file-writes");
  await page.locator("#mobile").click();
  await page.waitForFunction(
    () =>
      Math.abs(
        document.querySelector("iframe").getBoundingClientRect().width - 390,
      ) < 0.1,
  );
  await page.screenshot({
    path: join(out, "editor-mobile.png"),
    fullPage: true,
  });
  await writeFile(
    join(out, "summary.json"),
    JSON.stringify(
      {
        status: "Pass",
        node: process.version,
        chrome: browser.version(),
        receipts,
        samples,
      },
      null,
      2,
    ),
  );
  console.log(
    JSON.stringify(
      { status: "Pass", receipts: receipts.length, samples },
      null,
      2,
    ),
  );
} catch (error) {
  await writeFile(join(out, "failure.txt"), error.stack);
  throw error;
} finally {
  await writeFile(
    join(out, "responses.json"),
    JSON.stringify(responses, null, 2),
  );
  await writeFile(
    join(out, "receipts.json"),
    JSON.stringify(receipts, null, 2),
  );
  if (browser) await browser.close();
  if (host) await host.close();
}
