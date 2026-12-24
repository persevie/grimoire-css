import type { ProjectInput, Settings } from '@persevie/grimoire-css-sdk/engine';

export const projectIds = ['northstar', 'fieldnotes'] as const;
export type ProjectId = typeof projectIds[number];
export const sourceIds = ['layout', 'header', 'panel', 'button', 'detail'] as const;
export type SourceId = typeof sourceIds[number];
export const themeIds = ['daylight', 'midnight'] as const;
export type ThemeId = typeof themeIds[number];
export const titles: Record<ProjectId, string> = { northstar: 'Northstar', fieldnotes: 'Fieldnotes' };
export const initialThemes: Record<ProjectId, ThemeId> = { northstar: 'daylight', fieldnotes: 'midnight' };
export const initialSources: Record<SourceId, string> = {
  layout: '"display:grid grid-template-columns:repeat(auto-fit,minmax(220px,1fr)) gap:16px padding:28px font-family:system-ui color:$ink background-color:$canvas min-height:100vh"',
  header: '"display:flex justify-content:space-between align-items:center grid-column:1/-1 color:$ink"',
  panel: '"panel:$surface color:$ink border:1px_solid_$border box-shadow:0_4px_24px_#10182808"',
  button: '"background-color:$accent color:white border:0 border-radius:10px padding:10px_14px font-weight:600"',
  detail: '"grid-column:1/-1"',
};
export function settings(theme: ThemeId): Settings {
  const variables = theme === 'daylight'
    ? { canvas: '#f5f7fb', surface: '#ffffff', ink: '#1d2939', accent: '#5b5de6', border: '#e6eaf1' }
    : { canvas: '#101827', surface: '#192438', ink: '#e5edf9', accent: '#7c8cff', border: '#2b3950' };
  return { variables, scrolls: { panel: { spells: ['background-color:$', 'padding:20px', 'border-radius:16px'] } }, browserslist: null };
}
export interface SourceState { text: string; present: boolean }
export type Sources = Record<SourceId, SourceState>;
export function sources(): Sources {
  return Object.fromEntries(sourceIds.map(id => [id, { text: initialSources[id], present: true }])) as Sources;
}
export function copySources(value: Sources): Sources {
  return Object.fromEntries(sourceIds.map(id => [id, { ...value[id] }])) as Sources;
}
export function input(id: ProjectId, value: Sources, theme: ThemeId): ProjectInput {
  return { name: titles[id], sources: sourceIds.filter(key => value[key].present).map(key => ({ id: key, text: value[key].text })), settings: settings(theme) };
}
export function isProjectId(value: string): value is ProjectId { return projectIds.some(id => id === value); }
export function isSourceId(value: string): value is SourceId { return sourceIds.some(id => id === value); }
export function isThemeId(value: string): value is ThemeId { return themeIds.some(id => id === value); }
