import { isEngineError } from '@persevie/grimoire-css-sdk/engine';
import type { InputState } from '@persevie/grimoire-css-sdk/engine';

export class PreviewError extends Error {
  readonly status: number;
  readonly code: string;
  readonly inputState: InputState;
  constructor(status: number, code: string, message: string, inputState: InputState = 'unchanged') {
    super(message); this.status = status; this.code = code; this.inputState = inputState;
  }
}
export function failure(cause: unknown) {
  if (isEngineError(cause)) return { origin: 'engine' as const, ...cause.details, inputState: cause.inputState };
  if (cause instanceof PreviewError) return { origin: 'host' as const, code: cause.code, message: cause.message, inputState: cause.inputState };
  return { origin: 'host' as const, code: 'INTERNAL_ERROR', message: 'Unexpected preview failure', inputState: 'unchanged' as const };
}
export function status(cause: unknown): number {
  if (cause instanceof PreviewError) return cause.status;
  if (isEngineError(cause)) return cause.details.code === 'SERVER_BUSY' || cause.details.code === 'SESSION_CLOSED' ? 409 : 422;
  return 500;
}
