import assert from 'node:assert/strict';
import test from 'node:test';
import { request as httpRequest } from 'node:http';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { setTimeout as delay } from 'node:timers/promises';
import { compile } from '@persevie/grimoire-css-sdk/engine';
import type { EngineInfo } from '@persevie/grimoire-css-sdk/engine';
import { startPreview } from '../src/server.ts';
import type { Project } from '../src/project.ts';
import { settings } from '../src/fixtures.ts';

type Snapshot = ReturnType<Project['snapshot']>;
type Reply = { ok: boolean; project?: Snapshot; error?: { code: string; inputState?: string; source?: { sourceId: string } } };
const native = createRequire(import.meta.url)('@persevie/grimoire-css-sdk');
const engineVersion = /^version = "([^"]+)"/m.exec(readFileSync(new URL('../../../Cargo.toml', import.meta.url), 'utf8'))?.[1];
assert.ok(engineVersion);
function empty() { const n = native.nativeStats(); for (const key of ['resources', 'tasks', 'cleanups', 'faults']) assert.equal(n[key], 0, key); }

test('HTTP preview isolates projects and recovers from invalid drafts', async t => {
  empty(); const app = await startPreview();
  async function call(method: string, path: string, body?: string | Buffer, headers: Record<string, string> = {}) {
    const options: RequestInit = { method, headers: { ...(body === undefined ? {} : { 'content-type': 'text/plain; charset=utf-8' }), ...headers } };
    if (body !== undefined) options.body = body;
    const response = await fetch(app.origin + path, options);
    return { status: response.status, reply: await response.json() as Reply };
  }
  const base = '/api/projects/northstar';
  async function state(path = base) { const r = await call('GET', path); assert.equal(r.status, 200); assert.ok(r.reply.project); return r.reply.project; }
  async function fresh(value: Snapshot) {
    const result = await compile({ name: value.title, sources: value.sources.filter(s => s.present).map(({ id, text }) => ({ id, text })), settings: settings(value.theme) });
    assert.equal(value.css, result.css);
  }
  async function waitBusy(wanted: boolean) { for (let i = 0; i < 1000; i++) { const s = await state(); if (Boolean(s.busy) === wanted) return s; await delay(1); } assert.fail('bounded busy wait exceeded'); }
  function partial() {
    const req = httpRequest(app.origin + base + '/sources/detail', { method: 'PUT', headers: { 'content-type': 'text/plain', 'content-length': '100000' } });
    const ended = new Promise<void>(resolve => { req.once('error', () => resolve()); req.once('response', res => { res.resume(); res.once('end', resolve); }); });
    req.write('width:3px'); return { req, ended };
  }
  try {
    await t.test('matching installed engine and two independent themes', async () => {
      const response = await fetch(app.origin + '/api/info'); const value = await response.json() as { info: EngineInfo };
      assert.equal(value.info.engineVersion, engineVersion); assert.match(value.info.bindingBuildId, /-normal-release$/);
      const a = await state(), b = await state('/api/projects/fieldnotes');
      assert.notEqual(a.css, b.css); assert.equal(a.sources[0]?.id, b.sources[0]?.id);
      assert.ok(a.css.includes('.display\\:grid{display:grid}')); assert.ok(b.css.includes('#192438'));
      await fresh(a); await fresh(b);
    });
    let otherCSS = (await state('/api/projects/fieldnotes')).css;
    await t.test('literal source edit, full theme, delete and recreate', async () => {
      let r = await call('PUT', base + '/sources/button', '"width:2px user-select:none"'); assert.equal(r.status, 200);
      assert.ok(r.reply.project?.css.includes('.width\\:2px{width:2px}')); assert.ok(r.reply.project?.css.includes('.user-select\\:none{user-select:none}'));
      const oldSources = (await state()).sources;
      r = await call('POST', base + '/theme/midnight'); assert.equal(r.status, 200); assert.ok(r.reply.project?.css.includes('#192438'));
      assert.deepEqual((await state()).sources, oldSources); await fresh(await state());
      r = await call('DELETE', base + '/sources/button'); assert.equal(r.status, 200); assert.ok(!r.reply.project?.css.includes('.width\\:2px'));
      const removedVersion = r.reply.project!.sources.find(s => s.id === 'button')!.version;
      r = await call('POST', base + '/sources/button/restore'); assert.equal(r.status, 200);
      assert.ok(r.reply.project!.sources.find(s => s.id === 'button')!.version > removedVersion); await fresh(await state());
      assert.equal((await state('/api/projects/fieldnotes')).css, otherCSS);
    });
    await t.test('core error keeps old CSS; explicit same-target correction recovers', async () => {
      const old = (await state()).css;
      const bad = await call('PUT', base + '/sources/panel', "<p class='color:red]'>");
      assert.equal(bad.status, 422); assert.equal(bad.reply.error?.code, 'COMPILE_ERROR'); assert.equal(bad.reply.error?.source?.sourceId, 'panel');
      assert.equal(bad.reply.project?.css, old); assert.equal(bad.reply.project?.recovery, 'source:panel');
      const blocked = await call('POST', base + '/theme/daylight'); assert.equal(blocked.status, 409); assert.equal(blocked.reply.error?.code, 'RECOVERY_REQUIRED');
      const repaired = await call('PUT', base + '/sources/panel', '"panel:$surface color:$ink"'); assert.equal(repaired.status, 200); assert.equal(repaired.reply.project?.recovery, null);
      await fresh(await state()); assert.equal((await state('/api/projects/fieldnotes')).css, otherCSS);
    });
    await t.test('wire validation failure is unchanged; unrelated success cannot accept its draft', async () => {
      const before = await state(); const bad = await call('PUT', base + '/sources/panel', Buffer.from([0xff]));
      assert.equal(bad.status, 400); assert.equal(bad.reply.error?.code, 'INVALID_UTF8'); assert.equal(bad.reply.project?.recovery, null);
      const good = await call('POST', base + '/theme/daylight'); assert.equal(good.status, 200);
      assert.deepEqual(good.reply.project?.sources, before.sources); await fresh(await state());
    });
    await t.test('real partial HTTP body reserves busy and can be cancelled', async () => {
      const before = (await state()).css, p = partial();
      try {
        await waitBusy(true);
        const busy = await call('POST', base + '/theme/midnight'); assert.equal(busy.status, 409); assert.equal(busy.reply.error?.code, 'SERVER_BUSY');
        const cancel = await call('POST', base + '/cancel'); assert.equal(cancel.status, 200); await p.ended;
        const after = await waitBusy(false); assert.equal(after.css, before); assert.equal(after.recovery, null); await fresh(after);
      } finally { p.req.destroy(); }
    });
    await t.test('close cancels body, forbids new work, and explicit reopen keeps accepted input', async () => {
      const before = await state(), p = partial();
      try {
        await waitBusy(true); const closed = await call('POST', base + '/close'); assert.equal(closed.status, 200); assert.equal(closed.reply.project?.state, 'closed');
        await p.ended; assert.equal(closed.reply.project?.css, before.css);
        const rejected = await call('PUT', base + '/sources/panel', '"width:9px"'); assert.equal(rejected.status, 409); assert.equal(rejected.reply.error?.code, 'SESSION_CLOSED');
        const reopened = await call('POST', base + '/open'); assert.equal(reopened.status, 200); assert.ok(reopened.reply.project!.epoch > before.epoch);
        assert.equal(reopened.reply.project?.css, before.css); await fresh(await state());
      } finally { p.req.destroy(); }
    });
    await t.test('concurrent projects do not mix same source IDs', async () => {
      const [a, b] = await Promise.all([call('PUT', base + '/sources/button', '"width:11px"'), call('PUT', '/api/projects/fieldnotes/sources/button', '"width:17px"')]);
      assert.equal(a.status, 200); assert.equal(b.status, 200); assert.ok(a.reply.project?.css.includes('width:11px')); assert.ok(!a.reply.project?.css.includes('width:17px'));
      assert.ok(b.reply.project?.css.includes('width:17px')); await fresh(await state()); await fresh(await state('/api/projects/fieldnotes'));
    });
    await t.test('ordinary loopback boundary refuses foreign origins and unknown IDs', async () => {
      assert.equal((await call('POST', base + '/close', undefined, { origin: 'https://example.invalid' })).status, 403);
      assert.equal((await call('PUT', base + '/sources/unknown', '"width:1px"')).status, 404);
      assert.equal((await call('GET', '/api/projects/unknown')).status, 404);
    });
  } finally { await Promise.all([app.close(), app.close()]); }
  empty();
});
