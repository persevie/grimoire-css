import assert from "node:assert/strict";
import { mkdir, readFile, writeFile, readdir } from "node:fs/promises";
import { resolve, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { createHash } from "node:crypto";
import { serve } from "./serve.mjs";
const root = resolve(fileURLToPath(new URL(".output", import.meta.url))),
  out = resolve(process.env.EVIDENCE || "/private/tmp/browser-editor-check");
await mkdir(out, { recursive: true });
const { chromium } = await import(
  process.env.PLAYWRIGHT
    ? pathToFileURL(process.env.PLAYWRIGHT)
    : "playwright-core"
);
const host = await serve(root, 0),
  browser = await chromium.launch({
    executablePath:
      process.env.CHROME ||
      "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    headless: true,
  });
const receipts = [];
async function inventory(dir) {
  const files = [];
  for (const e of await readdir(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) files.push(...(await inventory(p)));
    else {
      const b = await readFile(p);
      files.push({
        path: p.slice(root.length + 1),
        bytes: b.length,
        sha256: createHash("sha256").update(b).digest("hex"),
      });
    }
  }
  return files;
}
const before = await inventory(root);
try {
  for (const stack of ["grimoire", "tailwind"]) {
    const context = await browser.newContext({
        viewport: { width: 1440, height: 1000 },
      }),
      page = await context.newPage();
    page.setDefaultTimeout(15000);
    const requests = [],
      errors = [];
    context.on("request", (r) =>
      requests.push({ url: r.url(), method: r.method() }),
    );
    page.on("pageerror", (e) => errors.push(e.message));
    await page.goto(host.url + "/?engine=" + stack);
    assert.equal(await page.locator("#published").count(), 0);
    await page.waitForFunction(() => {
      const s = document.querySelector("#status");
      return s.dataset.revision || s.dataset.error === "true";
    });
    assert.notEqual(
      await page.locator("#status").getAttribute("data-error"),
      "true",
      await page.locator("#status").textContent(),
    );
    const loaded = [...new Set(requests.map((r) => new URL(r.url).pathname))];
    await context.setOffline(true);
    const count = requests.length;
    let navigations = 0;
    page.on("framenavigated", (f) => {
      if (f.parentFrame()) navigations++;
    });
    for (const dark of [false, true]) {
      await page.locator("[name=dark]").setChecked(dark);
      await page.locator("[name=brand]").fill("hsl(210 50% 40%)");
      await page.locator("[name=layout]").selectOption("list");
      await page.locator("[name=rooms]").selectOption("2");
      await page.locator("[name=radius]").fill("17");
      await page.locator("[name=gap]").fill("23");
      await page.waitForFunction(() => {
        const d = document.querySelector("iframe").contentDocument;
        return (
          d.querySelectorAll("[data-card]").length === 2 &&
          getComputedStyle(d.querySelector("[data-grid]")).gap === "23px" &&
          getComputedStyle(d.querySelector("[data-card]")).borderRadius ===
            "17px" &&
          getComputedStyle(d.querySelector("[data-check=cta]"))
            .backgroundColor === "rgb(51, 102, 153)"
        );
      });
      const result = await page.locator("iframe").evaluate((f) => {
        const d = f.contentDocument;
        return {
          accent: getComputedStyle(d.querySelector("[data-check=cta]"))
            .backgroundColor,
          surface: getComputedStyle(d.querySelector("main")).backgroundColor,
          css: d.querySelector("#live-css").textContent,
          grid: getComputedStyle(d.querySelector("[data-grid]"))
            .gridTemplateColumns,
          overflow: d.documentElement.scrollWidth > f.clientWidth,
        };
      });
      assert(!result.overflow);
      assert.equal(result.grid.split(" ").length, 1);
      assert.equal(
        result.surface,
        dark ? "rgb(22, 40, 46)" : "rgb(243, 246, 249)",
      );
      const old = result.css;
      await page.locator("[name=brand]").fill("invalid-brand");
      await page.waitForFunction(
        () => document.querySelector("#status").dataset.error === "true",
      );
      assert.equal(
        await page
          .locator("iframe")
          .evaluate(
            (f) => f.contentDocument.querySelector("#live-css").textContent,
          ),
        old,
      );
      await page.locator("[name=brand]").fill("#245c46");
      await page.waitForFunction(
        () => document.querySelector("#status").dataset.error === "false",
      );
      receipts.push({ stack, dark, result, status: "Pass" });
    }
    await page.locator("[name=gap]").evaluate((e) => {
      for (const n of [8, 9, 10, 11, 29]) {
        e.value = n;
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
      path: join(out, `${stack}-desktop.png`),
      fullPage: true,
    });
    await page.locator("#mobile").click();
    await page.waitForFunction(
      () =>
        Math.abs(
          document.querySelector("iframe").getBoundingClientRect().width - 390,
        ) < 0.1,
    );
    assert(
      await page
        .locator("iframe")
        .evaluate((f) => f.contentDocument.documentElement.scrollWidth <= 390),
    );
    await page.screenshot({
      path: join(out, `${stack}-mobile.png`),
      fullPage: true,
    });
    assert.equal(navigations, 0);
    assert.equal(requests.length, count);
    assert.deepEqual(errors, []);
    receipts.push({
      stack,
      status: "Pass",
      offline: true,
      postLoadRequests: requests.length - count,
      iframeNavigations: navigations,
      loadedResources: loaded,
    });
    await context.close();
  }
  assert.deepEqual(await inventory(root), before);
  await writeFile(
    join(out, "summary.json"),
    JSON.stringify(
      {
        status: "Pass",
        chrome: browser.version(),
        receipts,
        assets: before,
        noFileWrites: true,
      },
      null,
      2,
    ),
  );
  console.log(
    "Both browser engines: offline edits/themes/error recovery/worker/latest input/mobile Pass",
  );
} catch (e) {
  await writeFile(join(out, "failure.txt"), e.stack);
  throw e;
} finally {
  await writeFile(
    join(out, "receipts.json"),
    JSON.stringify(receipts, null, 2),
  );
  await browser.close();
  await host.close();
}
