import { acceptsSnapshot } from './state.js';

const $ = id => document.getElementById(id);
let selected = 'northstar', source = 'panel';
const snapshots = new Map(), drafts = new Map(), pending = new Map(), localErrors = new Map();
const key = (project, id) => project + '/' + id;
const current = () => snapshots.get(selected);
const active = project => (pending.get(project)?.size || 0) > 0;

function applySnapshot(value) {
  if (acceptsSnapshot(value, snapshots.get(selected) || null, selected)) {
    snapshots.set(selected, value); render();
  }
}
async function request(path, options = {}) {
  const response = await fetch(path, { ...options, headers: options.body === undefined ? {} : { 'content-type': 'text/plain; charset=utf-8' } });
  const value = await response.json(); return { ...value, status: response.status };
}
async function refresh(project = selected) {
  try {
    const value = await request('/api/projects/' + project);
    if (value.project) applySnapshot(value.project);
    if (!value.ok) localErrors.set(project, value.error);
  } catch { localErrors.set(project, { code: 'NETWORK_ERROR', message: 'Could not reach the local engine. Check that the preview server is running.' }); }
  if (project === selected) render();
}
function sourceState() { return current()?.sources.find(item => item.id === source); }
function editorText() { return drafts.get(key(selected, source)) ?? sourceState()?.draft ?? ''; }
function updateDraftLabel() {
  const item = sourceState(); if (!item) return;
  const draft = editorText() !== item.text || !item.present;
  $('draft-state').textContent = item.present ? (draft ? 'Draft · not applied' : 'Accepted') : 'Source deleted';
  $('draft-state').style.color = draft ? '#b3864d' : '#5b9d86';
}
function preview() {
  const state = current(), doc = $('preview').contentDocument;
  if (!state || !doc?.getElementById('engine-css')) return;
  doc.getElementById('engine-css').textContent = state.css;
  for (const element of doc.querySelectorAll('[data-source]')) {
    const item = state.sources.find(item => item.id === element.dataset.source);
    // The source text is one string of classes.
    element.className = item?.present ? item.text.replaceAll('"', '') : '';
  }
  for (const element of doc.querySelectorAll('[data-project-title]')) element.textContent = state.title;
}
function render() {
  const state = current(); if (!state) return;
  const busy = active(selected) || Boolean(state.busy), open = state.state === 'open';
  const sameTarget = !state.recovery || state.recovery === 'source:' + source;
  for (const element of document.querySelectorAll('[data-project]')) element.classList.toggle('selected', element.dataset.project === selected);
  $('preview-title').textContent = state.title;
  $('snapshot').textContent = 'Snapshot ' + state.snapshotId;
  $('session-state').textContent = state.state === 'open' ? (busy ? 'Working…' : 'Session open') : state.state;
  $('session-state').classList.toggle('closed', !open);
  const text = editorText(); if ($('code').value !== text) $('code').value = text;
  $('theme').value = state.theme;
  $('apply').disabled = busy || !open || !sameTarget;
  $('restore').disabled = busy || !open || !sameTarget;
  $('delete').disabled = busy || !open || !sameTarget || (!sourceState()?.present && !state.recovery);
  $('try-error').disabled = busy || !open || !sameTarget;
  $('theme').disabled = busy || !open || (state.recovery && state.recovery !== 'settings');
  $('cancel').disabled = !busy;
  $('lifecycle').textContent = state.state === 'closed' ? 'Reopen session' : 'Close session';
  $('lifecycle').disabled = state.state === 'closing' || (state.state === 'closed' && busy);
  $('css').textContent = state.css;
  $('css-bytes').textContent = new TextEncoder().encode(state.css).length.toLocaleString() + ' B';
  $('timing').textContent = state.sdkMs.toFixed(2) + ' ms · SDK';
  const error = localErrors.get(selected) || state.error;
  $('error').hidden = !error;
  if (error) {
    $('error-code').textContent = error.code;
    $('error-message').textContent = error.message;
    const location = error.source;
    $('error-location').textContent = location ? location.sourceId + (location.span ? ` · UTF-8 bytes ${location.span.offset} + ${location.span.length}` : '') : '';
  }
  $('preview-status').textContent = state.state === 'closed' ? 'Session closed · last accepted preview' : error ? 'Last accepted preview · correct the source to continue' : busy ? 'Building · last accepted preview' : 'Accepted CSS · two isolated project sessions';
  updateDraftLabel(); preview();
}
async function action(path, options = {}, bypassBusy = false, onSuccess) {
  const project = selected;
  if (active(project) && !bypassBusy) return;
  const token = Symbol(path), set = pending.get(project) || new Set(); set.add(token); pending.set(project, set);
  localErrors.delete(project); render();
  try {
    const value = await request('/api/projects/' + project + path, options);
    if (value.ok) { onSuccess?.(); localErrors.delete(project); }
    else localErrors.set(project, value.error);
    if (value.project) applySnapshot(value.project);
  } catch { localErrors.set(project, { code: 'REQUEST_STOPPED', message: 'The request was stopped or disconnected. The preview keeps the accepted result.' }); }
  finally { set.delete(token); await refresh(project); }
}
$('code').addEventListener('input', () => { drafts.set(key(selected, source), $('code').value); updateDraftLabel(); });
$('source').addEventListener('change', () => { source = $('source').value; render(); });
$('apply').addEventListener('click', () => {
  const project = selected, id = source, text = editorText();
  if (!text.isWellFormed()) { localErrors.set(project, { code: 'INVALID_ARGUMENT', message: 'Source must contain well-formed Unicode.' }); render(); return; }
  void action('/sources/' + id, { method: 'PUT', body: text }, false, () => { if (drafts.get(key(project, id)) === text) drafts.delete(key(project, id)); });
});
$('restore').addEventListener('click', () => { const project = selected, id = source; void action('/sources/' + id + '/restore', { method: 'POST' }, false, () => drafts.delete(key(project, id))); });
$('delete').addEventListener('click', () => { void action('/sources/' + source, { method: 'DELETE' }); });
$('theme').addEventListener('change', () => { void action('/theme/' + $('theme').value, { method: 'POST' }); });
$('try-error').addEventListener('click', () => { drafts.set(key(selected, source), "<p class='color:red]'>"); render(); $('apply').click(); });
$('cancel').addEventListener('click', () => { void action('/cancel', { method: 'POST' }, true); });
$('lifecycle').addEventListener('click', () => { void action(current()?.state === 'closed' ? '/open' : '/close', { method: 'POST' }, true); });
for (const button of document.querySelectorAll('[data-project]')) button.addEventListener('click', () => { selected = button.dataset.project; render(); void refresh(); });
$('preview').addEventListener('load', preview);
try {
  const value = await request('/api/info');
  if (!value.ok) throw Error('Engine metadata unavailable');
  $('engine-label').textContent = 'Engine ' + value.info.engineVersion + ' · Node SDK';
  $('identity').textContent = JSON.stringify(value.info, null, 2);
  await refresh();
} catch { $('engine-label').textContent = 'Engine unavailable'; $('preview-status').textContent = 'Start the local preview server to connect.'; }
