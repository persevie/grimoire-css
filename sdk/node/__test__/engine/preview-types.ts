import { compile, createSession, getEngineInfo, isEngineError, type Settings } from '@persevie/grimoire-css-sdk/engine'

export async function preview() {
  const scrolls = { card: { spells: ['width:$'] } }
  const theme = (wide: string): Settings => ({ variables: { wide }, scrolls })
  const input = {
    name: 'preview',
    sources: [{ id: 'Card.tsx', text: '<article class="card:$wide user-select:none" />' }],
    settings: theme('2px'), // No targets. Request browserslist: 'defaults' explicitly.
  }
  const info = await getEngineInfo()
  const cold = await compile(input)
  const session = await createSession(input)
  try {
    const initial = await session.build()
    if (initial.css !== cold.css) throw new Error('Unexpected initial CSS')
    const edited = await session.updateSource({
      id: 'Card.tsx',
      version: 1,
      text: '<article class="card:$wide height:1px" />',
    })
    const themed = await session.replaceSettings(theme('4px'))
    const deleted = await session.removeSource({ id: 'Card.tsx', version: 2 })
    const restored = await session.updateSource({ id: 'Card.tsx', version: 3, text: '<article class="card:$wide" />' })
    const abort = new AbortController()
    abort.abort()
    try {
      await session.updateSource({ id: 'Card.tsx', version: 4, text: '"width:999px"' }, { signal: abort.signal })
    } catch (error: unknown) {
      if (!isEngineError(error) || error.details.code !== 'CANCELLED') throw error
    }
    return { info, initial, edited, themed, deleted, restored }
  } finally {
    await session.close()
  }
}
