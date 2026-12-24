import {
  compile,
  createSession,
  isEngineError,
  Session,
  type BuildResult,
  type Settings,
} from '@persevie/grimoire-css-sdk/engine'

async function contracts(): Promise<void> {
  const settings: Settings = {
    browserslist: null,
    variables: { wide: '2px' },
    scrolls: { card: { spells: ['width:$'], spellsByArgs: { '1': ['width:$'] } } },
  }
  const session = await createSession({ name: 'preview', sources: [], settings })
  const named: Settings = { areas: { tablet: '(width>=900px)' }, clauses: { dark: '[data-theme=dark]_&' } }
  void named
  const tokens: Settings = { tokens: { level: 'error', also: ['gap'] }, tokenStyles: [':root{--space-2:8px}'] }
  void tokens
  // @ts-expect-error the token level is one of off, warn and error
  await compile({ name: 'preview', sources: [], settings: { tokens: 'strict' } })
  // @ts-expect-error token styles are CSS texts
  await compile({ name: 'preview', sources: [], settings: { tokenStyles: ':root{}' } })
  // @ts-expect-error area values are strings
  await compile({ name: 'preview', sources: [], settings: { areas: { tablet: 900 } } })
  const result: BuildResult = await session.updateSource({ id: 'Card.tsx', text: '"width:2px"', version: 1 })
  const css: string = result.css
  const generation: string = result.configGeneration
  void css
  void generation
  // @ts-expect-error public source updates require an explicit version
  await session.updateSource({ id: 'Card.tsx', text: '"width:2px"' })
  // @ts-expect-error source versions cannot be strings
  await session.removeSource({ id: 'Card.tsx', version: '2' })
  // @ts-expect-error no filesystem input in the in-memory contract
  await compile({ name: 'preview', sources: [], inputPaths: ['src/**'] })
  // @ts-expect-error no implicit browser boolean or default selector
  const badTargets: Settings = { browserslist: true }
  // @ts-expect-error session construction belongs to the admitted async factory
  new Session()
  // @ts-expect-error outputs are readonly host values
  result.css = 'modified'
  // @ts-expect-error snapshot IDs must not lose precision through JS numbers
  const snapshot: number = result.snapshotId
  void badTargets
  void snapshot
  await session.close()
}

function errorFields(value: unknown): string {
  if (!isEngineError(value)) return 'foreign'
  if (value.details.code === 'RESOURCE_LIMIT') return `${value.details.resource}:${value.details.limit}`
  // @ts-expect-error resource is available only after discriminating the error
  return value.details.resource
}
void contracts
void errorFields
