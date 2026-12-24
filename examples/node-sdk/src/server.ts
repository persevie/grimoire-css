import { createServer } from 'node:http';
import type { IncomingMessage, ServerResponse } from 'node:http';
import { readFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { getEngineInfo } from '@persevie/grimoire-css-sdk/engine';
import { isProjectId, isSourceId, isThemeId, projectIds } from './fixtures.ts';
import { Project } from './project.ts';
import { failure, PreviewError, status } from './errors.ts';

const SOURCE_BYTES = 64 * 1024 * 1024; // The SDK's limit for one source.
const assets = new Map([
  ['/', ['index.html', 'text/html; charset=utf-8']],
  ['/preview.html', ['preview.html', 'text/html; charset=utf-8']],
  ['/app.js', ['app.js', 'text/javascript; charset=utf-8']],
  ['/state.js', ['state.js', 'text/javascript; charset=utf-8']],
  ['/style.css', ['style.css', 'text/css; charset=utf-8']],
]);
function json(res: ServerResponse, code: number, value: unknown) {
  if (res.destroyed) return;
  res.writeHead(code, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
  res.end(JSON.stringify(value));
}
function sourceText(req: IncomingMessage, signal: AbortSignal): Promise<string> {
  if (!req.headers['content-type']?.toLowerCase().startsWith('text/plain')) throw new PreviewError(415, 'INVALID_REQUEST', 'Send source as UTF-8 text/plain');
  if (req.headers['content-encoding'] && req.headers['content-encoding'] !== 'identity') throw new PreviewError(415, 'INVALID_REQUEST', 'Compressed source bodies are not supported');
  if (Number(req.headers['content-length']) > SOURCE_BYTES) throw new PreviewError(413, 'RESOURCE_LIMIT', 'Source exceeds the SDK limit of 64 MiB');
  return new Promise((resolveText, reject) => {
    const decoder = new TextDecoder('utf-8', { fatal: true }), parts: string[] = []; let bytes = 0, done = false;
    const cleanup = () => { req.off('data', data); req.off('end', end); req.off('error', error); req.off('aborted', disconnected); signal.removeEventListener('abort', abort); };
    const fail = (cause: unknown) => { if (!done) { done = true; cleanup(); req.resume(); reject(cause); } };
    const abort = () => { fail(new PreviewError(409, 'CANCELLED', 'Source transfer cancelled')); req.destroy(); };
    const disconnected = () => fail(new PreviewError(409, 'CANCELLED', 'Source transfer disconnected'));
    const error = (cause: Error) => fail(cause);
    const data = (chunk: Buffer) => {
      bytes += chunk.length;
      if (bytes > SOURCE_BYTES) { fail(new PreviewError(413, 'RESOURCE_LIMIT', 'Source exceeds the SDK limit of 64 MiB')); return; }
      try { parts.push(decoder.decode(chunk, { stream: true })); } catch { fail(new PreviewError(400, 'INVALID_UTF8', 'Source must contain valid UTF-8')); }
    };
    const end = () => {
      try { parts.push(decoder.decode()); } catch { fail(new PreviewError(400, 'INVALID_UTF8', 'Source must contain valid UTF-8')); return; }
      if (!done) { done = true; cleanup(); resolveText(parts.join('')); }
    };
    req.on('data', data); req.once('end', end); req.once('error', error); req.once('aborted', disconnected);
    signal.addEventListener('abort', abort, { once: true }); if (signal.aborted) abort();
  });
}

export async function startPreview(port = 0) {
  const info = await getEngineInfo();
  const projects = new Map(projectIds.map(id => [id, new Project(id)]));
  try { for (const project of projects.values()) await project.open(); }
  catch (cause) { await Promise.all([...projects.values()].map(project => project.close())); throw cause; }
  let origin = '', stopping = false;
  const server = createServer((req, res) => {
    void handle(req, res).catch(cause => { console.error(cause); json(res, 500, { ok: false, error: failure(cause) }); });
  });
  async function handle(req: IncomingMessage, res: ServerResponse) {
    let project: Project | undefined;
    try {
      if (stopping) throw new PreviewError(503, 'CLOSED', 'Preview is stopping', 'closed');
      const expectedHost = new URL(origin).host;
      if (req.headers.host !== expectedHost || (req.headers.origin && req.headers.origin !== origin)) throw new PreviewError(403, 'INVALID_ORIGIN', 'Use the local preview origin');
      const url = new URL(req.url || '/', origin), method = req.method || 'GET';
      if (method === 'GET' && url.pathname === '/api/info') { json(res, 200, { ok: true, info }); return; }
      if (method === 'GET' && url.pathname === '/api/projects') { json(res, 200, { ok: true, projects: [...projects.values()].map(project => project.snapshot()) }); return; }
      const path = url.pathname.split('/').slice(1).map(decodeURIComponent);
      if (path[0] === 'api' && path[1] === 'projects' && path[2] && isProjectId(path[2])) {
        project = projects.get(path[2]); if (!project) throw new PreviewError(404, 'NOT_FOUND', 'Unknown project');
        if (method === 'GET' && path.length === 3) { json(res, 200, { ok: true, project: project.snapshot() }); return; }
        let snapshot;
        if (path[3] === 'sources' && path[4] && isSourceId(path[4])) {
          if (method === 'PUT' && path.length === 5) snapshot = await project.update(path[4], signal => sourceText(req, signal));
          else if (method === 'DELETE' && path.length === 5) snapshot = await project.remove(path[4]);
          else if (method === 'POST' && path.length === 6 && path[5] === 'restore') snapshot = await project.restore(path[4]);
        } else if (path[3] === 'theme' && path[4] && isThemeId(path[4]) && method === 'POST' && path.length === 5) snapshot = await project.theme(path[4]);
        else if (method === 'POST' && path.length === 4) {
          if (path[3] === 'cancel') snapshot = project.cancel();
          if (path[3] === 'close') snapshot = await project.close();
          if (path[3] === 'open') snapshot = await project.open();
        }
        if (snapshot) { json(res, 200, { ok: true, project: snapshot }); return; }
        throw new PreviewError(404, 'NOT_FOUND', 'Unknown preview action');
      }
      if (method === 'GET' && assets.has(url.pathname)) {
        const asset = assets.get(url.pathname)!;
        const content = await readFile(new URL('../public/' + asset[0], import.meta.url));
        res.writeHead(200, { 'content-type': asset[1]!, 'cache-control': 'no-store' }); res.end(content); return;
      }
      throw new PreviewError(404, 'NOT_FOUND', 'Unknown preview route');
    } catch (cause) {
      req.resume();
      json(res, status(cause), { ok: false, error: failure(cause), ...(project ? { project: project.snapshot() } : {}) });
    }
  }
  try {
    await new Promise<void>((yes, no) => { server.once('error', no); server.listen(port, '127.0.0.1', () => { server.off('error', no); yes(); }); });
    const address = server.address(); if (!address || typeof address === 'string') throw new Error('Expected loopback TCP address');
    origin = `http://127.0.0.1:${address.port}`;
  } catch (cause) { await Promise.all([...projects.values()].map(project => project.close())); throw cause; }
  let closing: Promise<void> | undefined;
  return { origin, info, projects,
    close() {
      if (!closing) closing = (async () => {
        stopping = true;
        const closed = new Promise<void>((yes, no) => server.close(error => error ? no(error) : yes()));
        await Promise.all([...projects.values()].map(project => project.close()));
        server.closeAllConnections(); await closed;
      })();
      return closing;
    },
  };
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  const port = Number(process.env.PORT || '4173');
  if (!Number.isInteger(port) || port < 0 || port > 65535) throw new Error('PORT must be0..65535');
  const app = await startPreview(port); console.log(`Grimoire preview: ${app.origin}`);
  const stop = () => { void app.close().then(() => { process.exitCode = 0; }, cause => { console.error(cause); process.exitCode = 1; }); };
  process.once('SIGINT', stop); process.once('SIGTERM', stop);
}
