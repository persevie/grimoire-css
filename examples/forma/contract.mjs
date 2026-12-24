// Shared observable Forma contract. No compiler or class syntax in the oracle.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { resolve, extname, sep, join } from 'node:path';
import { existsSync, readFileSync } from 'node:fs';
export const pages = ['index.html', 'pricing.html', 'signup.html'];

export async function serve(root) {
  const server = createServer((req, res) => {
    const relative = decodeURIComponent(new URL(req.url, 'http://localhost').pathname).replace(/^\/+/, '') || 'index.html';
    const path = resolve(root, relative);
    if (!path.startsWith(root + sep) || !existsSync(path)) {
      res.writeHead(404).end();
      return;
    }
    const types = { '.html': 'text/html', '.css': 'text/css', '.js': 'text/javascript' };
    res.setHeader('Content-Type', types[extname(path)] || 'application/octet-stream');
    res.end(readFileSync(path));
  });
  await new Promise((done, fail) => { server.once('error', fail); server.listen(0, '127.0.0.1', done); });
  return { url: `http://127.0.0.1:${server.address().port}`, close: () => new Promise(done => server.close(done)) };
}
const near = (actual, expected, id) => assert(Math.abs(actual - expected) <= 0.1, `${id}: ${actual} ≠ ${expected}`);
const fluid = (width, min, max, start, end) => min + (max - min) * Math.max(0, Math.min(1, (width - start) / (end - start)));
const rgb = hex => hex.match(/[a-f\d]{2}/gi).map(x => parseInt(x, 16));
const mix = (a, b, weight) => a.map((v, i) => v * weight + b[i] * (1 - weight));
function contrast(a, b) {
  const luminance = values => values.map(value => {
    const channel = value / 255;
    return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
  }).reduce((sum, value, i) => sum + value * [0.2126, 0.7152, 0.0722][i], 0);
  const [dark, light] = [luminance(a), luminance(b)].sort((x, y) => x - y);
  return (light + 0.05) / (dark + 0.05);
}
function color(actual, expected, id) {
  const channels = actual.match(/[\d.]+/g)?.map(Number);
  assert(channels?.length >= 3, `${id}: color ${actual}`);
  expected.forEach((value, i) => assert(Math.abs(channels[i] - value) <= 1, `${id}: ${actual} ≠ ${expected}`));
}
async function style(locator, property) {
  return locator.evaluate((element, key) => {
    const value = getComputedStyle(element).getPropertyValue(key);
    if (!key.endsWith('color')) return value;
    // CSS may serialize as rgb(), color(srgb ...), or a relative color. Normalize
    // the observed color only; expected values still come from the contract.
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = 1;
    const ctx = canvas.getContext('2d', { willReadFrequently: true });
    ctx.fillStyle = value;
    ctx.fillRect(0, 0, 1, 1);
    const [r, g, b, a] = ctx.getImageData(0, 0, 1, 1).data;
    return `rgba(${r}, ${g}, ${b}, ${a / 255})`;
  }, property);
}
export async function theme(page, value) {
  const current = await page.locator('html').getAttribute('data-theme');
  if (current !== value) await page.getByTestId('theme-toggle').click();
  assert.equal(await page.locator('html').getAttribute('data-theme'), value, 'theme: theme state');
  assert.equal(await page.getByTestId('theme-toggle').getAttribute('aria-pressed'), String(value === 'dark'), 'theme: theme button');
}
export async function core(page, width, variant, themeName) {
  const changed = variant === 'changed';
  const start = changed ? 400 : 360;
  const end = changed ? 1200 : 1280;
  const brand = rgb(changed ? '713f64' : '245c46');
  const fontSize = fluid(width, 42, 76, start, end);
  near(parseFloat(await style(page.getByTestId('page-title'), 'font-size')), fontSize, 'fluid title');
  near(parseFloat(await style(page.getByTestId('page-title'), 'line-height')), fontSize * 1.05, 'fluid title: line height');
  near(parseFloat(await style(page.getByTestId('page-shell'), 'padding-left')), fluid(width, 20, 64, start, end), 'fluid padding');
  near(parseFloat(await style(page.getByTestId('page-shell'), 'padding-right')), fluid(width, 20, 64, start, end), 'fluid padding');
  const shell = await page.getByTestId('page-shell').boundingBox();
  near(shell.width, Math.min(width, 1440), 'layout: shell width');
  near(shell.x, (width - shell.width) / 2, 'layout: centered shell');
  const overflow = await page.evaluate(() => ({ width: innerWidth, scroll: document.documentElement.scrollWidth,
    outside: [...document.querySelectorAll('h1,h2,h3,p,nav,button,input,select,article')].filter(e => {
      const r = e.getBoundingClientRect();
      return r.width > 0 && (r.left < -1 || r.right > innerWidth + 1);
    }).map(e => e.tagName + ': ' + e.textContent.slice(0, 50)) }));
  assert(overflow.scroll <= overflow.width + 1 && overflow.outside.length === 0, `overflow: ${JSON.stringify(overflow)}`);
  const palettes = themeName === 'dark'
    ? { paper: '111c17', ink: 'eef3eb', surface: '1b2b22', muted: 'b3c2b8' }
    : { paper: 'f6f4ed', ink: '172e25', surface: 'ffffff', muted: '536158' };
  color(await style(page.locator('body'), 'background-color'), rgb(palettes.paper), 'theme tokens: paper');
  color(await style(page.locator('body'), 'color'), rgb(palettes.ink), 'theme tokens: ink');
  color(await style(page.getByTestId('site-footer').locator('div').first(), 'color'), rgb(palettes.muted), 'theme tokens: muted');
  color(await style(page.getByTestId('shared-card').first(), 'background-color'), rgb(palettes.surface), 'theme tokens: surface');
  for (const card of await page.getByTestId('shared-card').all()) {
    near(parseFloat(await style(card, 'border-top-left-radius')), 20, 'shared card: shared card radius');
    near(parseFloat(await style(card, 'padding-top')), 24, 'shared card: shared card padding');
  }
  for (const foreground of [palettes.ink, palettes.muted]) {
    for (const background of [palettes.paper, palettes.surface]) {
      assert(contrast(rgb(foreground), rgb(background)) >= 4.5, 'theme tokens: text contrast');
    }
  }
  assert(contrast(rgb('ffffff'), brand) >= 4.5, 'theme tokens: primary contrast');
  color(await style(page.getByTestId('brand-surface'), 'background-color'),
    mix(brand, rgb(themeName === 'dark' ? '101a17' : 'ffffff'), themeName === 'dark' ? 0.18 : 0.08), 'brand colors: derived surface');
  for (const button of await page.getByTestId('primary-action').all()) {
    near(parseFloat(await style(button, 'border-top-left-radius')), changed ? 20 : 12, 'primary action: radius');
    assert((await button.boundingBox()).height >= 48, 'primary action: minimum height');
    color(await style(button, 'background-color'), brand, 'brand colors: primary');
  }
}
export async function checkVariant(browser, root, variant, output, results) {
  const server = await serve(root);
  const context = await browser.newContext({ reducedMotion: 'reduce' });
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('response', response => { if (response.status() >= 400) errors.push(`${response.status()} ${response.url()}`); });
  await page.route('**/*', route => route.request().url().startsWith(server.url) ? route.continue() : route.abort());
  try {
    for (const file of pages) {
      for (const width of [320, 360, 768, 820, 1280, 1440, 1600]) {
        await page.setViewportSize({ width, height: 1000 });
        assert.equal((await page.goto(`${server.url}/${file}`)).status(), 200, 'pages');
        for (const mode of ['light', 'dark']) {
          await theme(page, mode);
          await core(page, width, variant, mode);
          if ([360, 768, 1280].includes(width)) {
            await page.screenshot({ path: join(output, `${variant}-${file}-${width}-${mode}.png`), fullPage: true });
          }
          results.push({ variant, file, width, theme: mode, contracts: 'overflow, fluid sizing, layout, theme and colors', status: 'Pass' });
        }
      }
      await page.setViewportSize({ width: 1280, height: 1000 });
      await page.goto(`${server.url}/${file}`);
      for (const mode of ['light', 'dark']) {
        await theme(page, mode);
        for (const button of await page.getByTestId('primary-action').all()) {
          const normal = await style(button, 'background-color');
          await button.hover();
          assert.notEqual(await style(button, 'background-color'), normal, 'primary action: hover changes background');
          // Fixed expectations from the specified HSL lightness decrease of 8 points.
          color(await style(button, 'background-color'), variant === 'changed' ? [87, 48, 77] : [25, 63, 48], 'brand colors: hover darken');
          await page.mouse.move(0, 0);
        }
        await page.reload();
        const focused = new Set();
        const count = await page.getByTestId('primary-action').count();
        for (let n = 0; n < 35 && focused.size < count; n++) {
          await page.keyboard.press('Tab');
          const index = await page.evaluate(() => [...document.querySelectorAll('[data-testid="primary-action"]')].indexOf(document.activeElement));
          if (index < 0) continue;
          const focus = page.locator(':focus');
          assert(parseFloat(await style(focus, 'outline-width')) >= 2, 'primary action: visible focus outline');
          assert.notEqual(await style(focus, 'outline-color'), 'rgba(0, 0, 0, 0)', 'primary action: non-transparent focus');
          focused.add(index);
        }
        assert.equal(focused.size, count, 'primary action: every primary reachable with Tab');
      }
      assert.equal(await page.locator('nav [aria-current="page"]').getAttribute('href'), file, 'pages: current page');
      await theme(page, 'dark');
      await page.reload();
      assert.equal(await page.locator('html').getAttribute('data-theme'), 'dark', 'theme: persisted theme');
      assert.equal(await style(page.locator('main'), 'animation-name'), 'none', 'motion: reduced motion');
      for (const button of await page.getByTestId('primary-action').all()) {
        assert.equal(await style(button, 'transition-property'), 'none', 'motion: reduced transitions');
      }
      await page.emulateMedia({ reducedMotion: 'no-preference' });
      assert.equal(await style(page.locator('main'), 'animation-name'), 'fade-in', 'motion: appearance animation');
      assert.equal(await style(page.locator('main'), 'animation-duration'), '0.5s', 'motion: duration');
      await page.emulateMedia({ reducedMotion: 'reduce' });
    }
    for (const [file, id, boundary, columns] of [['index.html','hero-grid',1000,2], ['pricing.html','pricing-grid',768,3]]) {
      for (const width of [boundary - 1, boundary]) {
        await page.setViewportSize({ width, height: 1000 });
        await page.goto(`${server.url}/${file}`);
        assert.equal((await style(page.getByTestId(id), 'grid-template-columns')).split(' ').length, width < boundary ? 1 : columns, 'layout: grid boundary');
      }
    }
    await page.goto(`${server.url}/pricing.html`);
    for (const [period, expected] of [['annual', ['0','15','27']], ['monthly', ['0','18','32']]]) {
      await page.locator(`[data-period="${period}"]`).click();
      assert.deepEqual(await page.locator('[data-price]').allTextContents(), expected, 'pricing: prices');
      assert.equal(await page.locator(`[data-period="${period}"]`).getAttribute('aria-pressed'), 'true', 'pricing: selected period');
    }
    await page.locator('a[href="signup.html?plan=studio"]').click();
    assert.equal(await page.locator('#plan').inputValue(), 'studio', 'pricing: chosen plan');
    assert.equal(await page.locator('html').getAttribute('data-theme'), 'dark', 'theme: theme across pages');
    const submissions = [];
    page.on('request', request => submissions.push(request.url()));
    const submit = page.getByTestId('primary-action');
    await submit.click();
    assert.equal(await page.getByTestId('form-status').textContent(), '', 'form: empty form rejected');
    await page.locator('#name').fill('Alex');
    await page.locator('#email').fill('not-an-email');
    await page.locator('#workspace').fill('<img src=x onerror=alert(1)>');
    await page.locator('[name="understood"]').check();
    await submit.click();
    assert.equal(await page.getByTestId('form-status').textContent(), '', 'form: invalid email rejected');
    await page.locator('#email').fill('alex@example.com');
    await submit.click();
    assert.match(await page.getByTestId('form-status').textContent(), /nothing was sent or saved/, 'form: local success');
    assert.equal(await page.getByTestId('form-status').locator('img').count(), 0, 'form: text remains text');
    assert.deepEqual(submissions, [], 'form: no submission requests');
    assert.deepEqual(errors, [], 'pages: no page/resource errors');
    results.push({ variant, contracts: 'navigation, layout, primary action, theme, form, pricing and motion interactions', status: 'Pass' });
  } finally {
    await context.close();
    await server.close();
  }
}
