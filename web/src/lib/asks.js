import { apiFetch } from './api.js';

export async function readAsks() {
  const res = await apiFetch('/api/asks');
  if (!res.ok) throw new Error('Could not read the asks.');
  const body = await res.json();
  if (!Array.isArray(body?.items) || !Array.isArray(body.gaps)) throw new Error('Missing ask list.');
  return body;
}

export function questionsOf(list) {
  return list?.items.map(a => a.question).filter(Boolean) ?? null;
}

export function askGaps(list) {
  return list?.gaps.map(name => `Could not read ${name} in full.`) ?? ['Could not read the asks.'];
}

// Keep the server's order. Only a task id joins rows, never a shared title or chat.
export const askKey = a => a.source + ':' + a.id;
export const askCount = list => list && !list.gaps.length ? list.items.length : null;
export const tasksById = items => new Map((items ?? []).map(t => [t.id, t]));

export function stillAsked(list, ask) {
  return !list || list.gaps.length > 0 || list.items.some(a => askKey(a) === askKey(ask));
}

// Retain only open editors. A partial answer can update a row but cannot
// establish that a missing ask was resolved.
export function retainedAsks(previous, list, opened) {
  const keep = new Map();
  if (!list || list.gaps.length) {
    for (const a of previous) if (opened.has(askKey(a))) keep.set(askKey(a), a);
  }
  for (const a of list?.items ?? []) if (opened.has(askKey(a))) keep.set(askKey(a), a);
  return [...keep.values()];
}

export function askHeading(ask, tasks) {
  const q = ask.question;
  const task = tasks.get(ask.task);
  const kind = q?.kind === 'plan' ? 'Plan ready' : q ? 'Question' :
    ({ draft: 'Draft to release', job: 'Schedule proposal', browse: 'Browse proposal',
      'follow-up': 'Follow-up proposal' })[ask.source] ?? ask.kind;
  // The warning belongs before outside words, even when the row is folded.
  const question = q?.kind !== 'plan' && q?.tainted === false && q.question;
  const title = question || task?.name || ask.name || ask.schedule || ask.handle || kind;
  return {
    title,
    subtitle: [kind, ask.blocks === 'overdue' && 'Overdue', ask.schedule !== title && ask.schedule, task?.project].filter(Boolean).join(' · '),
  };
}
