import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { resolve, join } from "node:path";
import { pathToFileURL } from "node:url";
import { start } from "./server.mjs";
const out = resolve(process.env.EVIDENCE || "/private/tmp/studio-visual");
await mkdir(out, { recursive: true });
const { chromium } = await import(
  process.env.PLAYWRIGHT
    ? pathToFileURL(process.env.PLAYWRIGHT)
    : "playwright-core"
);
const host = await start(0),
  browser = await chromium.launch({
    executablePath:
      process.env.CHROME ||
      "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    headless: true,
  });
try {
  const page = await browser.newPage({
    viewport: { width: 1440, height: 1000 },
  });
  await page.goto(host.url);
  await page.waitForFunction(
    () => document.querySelector("#status").dataset.revision,
  );
  await page.screenshot({
    path: join(out, "studio-grimoire.png"),
    fullPage: true,
  });
  for (const stack of ["grimoire", "tailwind"]) {
    await page.locator("#engine").selectOption(stack);
    await page.locator("[name=gap]").fill("31");
    await page.waitForFunction(
      () =>
        getComputedStyle(
          document
            .querySelector("iframe")
            .contentDocument.querySelector("[data-grid]"),
        ).gap === "31px",
    );
    await page.locator("#project").selectOption("4");
    await page.waitForFunction(() =>
      document
        .querySelector("iframe")
        .contentDocument.querySelector("header")
        .textContent.includes("Paris"),
    );
    assert.equal(await page.locator("[name=brand]").inputValue(), "#8b385d");
    assert.equal(await page.locator("[name=gap]").inputValue(), "24");
    await page.locator("#project").selectOption("0");
    await page.waitForFunction(() =>
      document
        .querySelector("iframe")
        .contentDocument.querySelector("header")
        .textContent.includes("Warsaw"),
    );
    assert.equal(await page.locator("[name=gap]").inputValue(), "31");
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
      path: join(out, `mobile-${stack}.png`),
      fullPage: true,
    });
  }
  await page.setViewportSize({ width: 390, height: 844 });
  assert(
    await page.evaluate(() => document.documentElement.scrollWidth <= 390),
  );
  await page.screenshot({ path: join(out, "editor-390.png"), fullPage: true });
  await writeFile(
    join(out, "summary.json"),
    JSON.stringify(
      {
        status: "Pass",
        locationPersistence: ["grimoire", "tailwind"],
        previewWidth: 390,
        editorWidth: 390,
        noHorizontalOverflow: true,
      },
      null,
      2,
    ),
  );
  console.log("Saved settings and mobile layout passed");
} finally {
  await browser.close();
  await host.close();
}
