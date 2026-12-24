/** In-memory engine API, contract version 1. Requires Node.js 24. */
export interface ScrollDefinition {
  readonly spells: readonly string[]
  readonly spellsByArgs?: Readonly<Record<string, readonly string[]>>
}

/** The token mode of the engine config key `tokens`. */
export type TokenLevel = 'off' | 'warn' | 'error'

export interface TokenPolicy {
  readonly level: TokenLevel
  /** More properties whose lengths are checked; a name that ends with `*` is a prefix. */
  readonly also?: readonly string[]
  /** Properties that are not checked. */
  readonly except?: readonly string[]
}

export interface Settings {
  readonly variables?: Readonly<Record<string, string>>
  readonly scrolls?: Readonly<Record<string, ScrollDefinition>>
  readonly customAnimations?: Readonly<Record<string, string>>
  /** Omission/null: no targets. Empty query stays empty; defaults is explicit. */
  readonly browserslist?: string | null
  /** Area names: `{ tablet: '(width>=900px)' }` makes `tablet__gap:8px` a spell. */
  readonly areas?: Readonly<Record<string, string>>
  /** Clause names: `{ dark: '[data-theme=dark]_&' }` makes `{$dark}color:white` a spell. */
  readonly clauses?: Readonly<Record<string, string>>
  /** Token mode: `'warn'` or `{ level: 'error', also, except }`. Omission/null: off. */
  readonly tokens?: TokenLevel | TokenPolicy | null
  /** CSS texts: each `--name: value` declaration is the token `$name` (`var(--name)` in CSS). */
  readonly tokenStyles?: readonly string[]
}

export interface SourceInput {
  readonly id: string
  readonly text: string
}

export interface ProjectInput {
  readonly name: string
  readonly sources: readonly SourceInput[]
  readonly settings?: Settings
}

export interface SourceUpdate extends SourceInput {
  /** Validated at runtime: nonnegative safe integer, monotonically increasing. */
  readonly version: number
}

export interface SourceRemoval {
  readonly id: string
  readonly version: number
}

export interface OperationOptions {
  readonly signal?: AbortSignal
}

export type Diagnostic =
  | { readonly code: 'stale_documents'; readonly count: number }
  | { readonly code: 'engine_message'; readonly message: string }

export interface CompileResult {
  readonly name: string
  readonly css: string
  readonly diagnostics: readonly Diagnostic[]
}

export interface BuildResult extends CompileResult {
  /** Decimal u64 strings; no JS number precision loss. Session-local identifiers. */
  readonly snapshotId: string
  readonly configGeneration: string
  readonly changed: boolean
}

export interface SourceLocation {
  readonly sourceId: string
  readonly span?: {
    readonly encoding: 'utf8'
    readonly offset: number
    readonly length: number
  }
}

export type ErrorDetails =
  | { readonly code: 'INVALID_ARGUMENT'; readonly field: string; readonly message: string }
  | { readonly code: 'SERVER_BUSY'; readonly scope: 'process' | 'session'; readonly message: string }
  | { readonly code: 'SESSION_CLOSED'; readonly message: string }
  | { readonly code: 'CANCELLED'; readonly message: string }
  | {
      readonly code: 'RESOURCE_LIMIT'
      readonly resource: string
      readonly limit: number
      readonly source?: SourceLocation
      readonly message: string
    }
  | { readonly code: 'INVALID_SETTINGS'; readonly message: string }
  | { readonly code: 'INVALID_SESSION_OPERATION'; readonly message: string }
  | {
      readonly code: 'COMPILE_ERROR'
      readonly source?: SourceLocation
      readonly label?: string
      readonly help?: string
      readonly message: string
    }
  | { readonly code: 'OPTIMIZATION_ERROR'; readonly message: string }
  | { readonly code: 'INCOMPATIBLE_ENGINE'; readonly message: string }
  | { readonly code: 'INTERNAL_ERROR'; readonly message: string }

export type ErrorCode = ErrorDetails['code']
export type InputState = 'unchanged' | 'may-be-dirty' | 'closed'

export declare class EngineError extends Error {
  private constructor()
  readonly name: 'GrimoireEngineError'
  readonly details: ErrorDetails
  readonly inputState: InputState
}

export declare function isEngineError(value: unknown): value is EngineError

export interface EngineInfo {
  readonly sdkContract: 1
  readonly sdkVersion: string
  readonly engineVersion: string
  readonly engineSourceHash: string
  readonly bindingBuildId: string
  readonly target: string
}

export declare class Session {
  private constructor()
  /** Opaque, environment-local owner; cannot be constructed or transferred. */
  private readonly sessionBrand: void
  build(options?: OperationOptions): Promise<BuildResult>
  updateSource(change: SourceUpdate, options?: OperationOptions): Promise<BuildResult>
  removeSource(change: SourceRemoval, options?: OperationOptions): Promise<BuildResult>
  /** Full replacement. Omitted Settings fields are reset, not merged. */
  replaceSettings(settings: Settings, options?: OperationOptions): Promise<BuildResult>
  /** Idempotent barrier: prevents new work, cancels/waits active work, frees owner. */
  close(): Promise<void>
}

/** Includes a successful initial build; no handle escapes if initialization fails. */
export declare function createSession(input: ProjectInput, options?: OperationOptions): Promise<Session>
/** Same settings/order/output contracts; temporary session dropped before resolve. */
export declare function compile(input: ProjectInput, options?: OperationOptions): Promise<CompileResult>
export declare function getEngineInfo(): Promise<EngineInfo>
