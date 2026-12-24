import { createSession, isEngineError } from '@persevie/grimoire-css-sdk/engine';
import type { BuildResult, Session } from '@persevie/grimoire-css-sdk/engine';
import { copySources, initialSources, initialThemes, input, settings, sourceIds, sources, titles } from './fixtures.ts';
import type { ProjectId, SourceId, Sources, ThemeId } from './fixtures.ts';
import { failure, PreviewError } from './errors.ts';

type Recovery = `source:${SourceId}` | 'settings';
type Mutation = { result: BuildResult; commit: () => void };
export type TextReader = (signal: AbortSignal) => Promise<string>;

export class Project {
  readonly id: ProjectId;
  #accepted: Sources = sources();
  #drafts: Record<SourceId, string> = { ...initialSources };
  #theme: ThemeId;
  #versions: Record<SourceId, number> = { layout: 0, header: 0, panel: 0, button: 0, detail: 0 };
  #session: Session | undefined;
  #state: 'open' | 'closed' | 'opening' | 'closing' = 'closed';
  #epoch = 0;
  #revision = 0;
  #css = '';
  #snapshotId = '0';
  #recovery: Recovery | null = null;
  #error: ReturnType<typeof failure> | null = null;
  #busy: string | null = null;
  #abort: AbortController | undefined;
  #active: Promise<void> | undefined;
  #closing: Promise<void> | undefined;
  #sdkMs = 0;

  constructor(id: ProjectId) { this.id = id; this.#theme = initialThemes[id]; }
  snapshot() {
    return { id: this.id, title: titles[this.id], state: this.#state, epoch: this.#epoch, revision: this.#revision,
      css: this.#css, snapshotId: this.#snapshotId, theme: this.#theme, recovery: this.#recovery,
      busy: this.#busy, error: this.#error, sdkMs: this.#sdkMs,
      sources: sourceIds.map(id => ({ id, ...this.#accepted[id], draft: this.#drafts[id], version: this.#versions[id] })) };
  }
  acceptedInput() { return input(this.id, this.#accepted, this.#theme); }
  #handle(): Session {
    if (!this.#session) throw new PreviewError(409, 'SESSION_CLOSED', 'Reopen this session first', 'closed');
    return this.#session;
  }
  async #sdk<T>(call: () => Promise<T>): Promise<T> {
    const start = performance.now(); try { return await call(); } finally { this.#sdkMs = performance.now() - start; }
  }
  #publish(result: BuildResult) {
    this.#css = result.css; this.#snapshotId = result.snapshotId; this.#error = null; this.#recovery = null; this.#revision++;
  }
  async #mutate(action: string, target: Recovery, operation: (signal: AbortSignal) => Promise<Mutation>) {
    if (this.#state !== 'open') throw new PreviewError(409, 'SESSION_CLOSED', 'Reopen this session first', 'closed');
    if (this.#busy) throw new PreviewError(409, 'SERVER_BUSY', 'This project already has an active operation');
    if (this.#recovery && this.#recovery !== target) throw new PreviewError(409, 'RECOVERY_REQUIRED', `Repair ${this.#recovery} or close and reopen`);
    const epoch = this.#epoch, abort = new AbortController(); this.#abort = abort; this.#busy = action;
    const task = Promise.resolve().then(async () => {
      try {
        const mutation = await operation(abort.signal);
        if (epoch === this.#epoch && this.#state === 'open') { mutation.commit(); this.#publish(mutation.result); }
      } catch (cause) {
        if (epoch === this.#epoch && this.#state === 'open') {
          this.#error = failure(cause); this.#revision++;
          if (isEngineError(cause) && cause.inputState === 'may-be-dirty') this.#recovery = target;
          if (isEngineError(cause) && cause.inputState === 'closed') this.#state = 'closed';
        }
        throw cause;
      }
    });
    this.#active = task;
    try { await task; } finally { if (this.#active === task) { this.#active = undefined; this.#abort = undefined; this.#busy = null; } }
    return this.snapshot();
  }
  update(id: SourceId, read: TextReader) {
    return this.#mutate('update', `source:${id}`, async signal => {
      const text = await read(signal); this.#drafts[id] = text;
      if (signal.aborted) throw new PreviewError(409, 'CANCELLED', 'Stopped before engine dispatch');
      const candidate = copySources(this.#accepted); candidate[id] = { text, present: true };
      const result = await this.#sdk(() => this.#handle().updateSource({ id, version: ++this.#versions[id], text }, { signal }));
      return { result, commit: () => { this.#accepted = candidate; } };
    });
  }
  restore(id: SourceId) { return this.update(id, async () => initialSources[id]); }
  remove(id: SourceId) {
    return this.#mutate('delete', `source:${id}`, async signal => {
      const candidate = copySources(this.#accepted); candidate[id].present = false;
      const result = await this.#sdk(() => this.#handle().removeSource({ id, version: ++this.#versions[id] }, { signal }));
      return { result, commit: () => { this.#accepted = candidate; } };
    });
  }
  theme(theme: ThemeId) {
    return this.#mutate('theme', 'settings', async signal => {
      const result = await this.#sdk(() => this.#handle().replaceSettings(settings(theme), { signal }));
      return { result, commit: () => { this.#theme = theme; } };
    });
  }
  cancel() { this.#abort?.abort(); return this.snapshot(); }
  async open() {
    if (this.#state !== 'closed' || this.#busy) throw new PreviewError(409, 'SERVER_BUSY', 'Close the current session before reopening');
    this.#closing = undefined; this.#state = 'opening'; this.#busy = 'open'; this.#error = null;
    const epoch = ++this.#epoch, abort = new AbortController(); this.#abort = abort;
    const task = Promise.resolve().then(async () => {
      let created: Session | undefined;
      try {
        const start = performance.now();
        created = await createSession(this.acceptedInput(), { signal: abort.signal });
        if (epoch !== this.#epoch) { await created.close(); return; }
        this.#session = created;
        const result = await created.build({ signal: abort.signal }); this.#sdkMs = performance.now() - start;
        if (epoch === this.#epoch) { this.#state = 'open'; this.#publish(result); }
      } catch (cause) {
        await created?.close(); this.#session = undefined;
        if (epoch === this.#epoch) { this.#state = 'closed'; this.#error = failure(cause); this.#revision++; }
        throw cause;
      }
    });
    this.#active = task;
    try { await task; } finally { if (this.#active === task) { this.#active = undefined; this.#abort = undefined; this.#busy = null; } }
    return this.snapshot();
  }
  close() {
    if (this.#closing) return this.#closing.then(() => this.snapshot());
    if (this.#state === 'closed' && !this.#session) return Promise.resolve(this.snapshot());
    this.#state = 'closing'; this.#epoch++; this.#abort?.abort();
    this.#closing = (async () => {
      try { await this.#active; } catch { /* close remains a barrier after an operation failure */ }
      const session = this.#session; this.#session = undefined;
      if (session) await this.#sdk(() => session.close());
      this.#state = 'closed'; this.#busy = null; this.#recovery = null; this.#error = null; this.#revision++;
    })();
    return this.#closing.then(() => this.snapshot());
  }
}
