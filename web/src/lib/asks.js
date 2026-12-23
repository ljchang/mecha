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
export function askGroups(items) {
  const groups = new Map();
  for (const a of items) {
    const key = a.task ? 'task:' + a.task : askKey(a);
    if (!groups.has(key)) groups.set(key, { key, task: a.task, name: a.name, rows: [] });
    groups.get(key).rows.push(a);
  }
  return [...groups.values()];
}

export function needsLine(count, alerts, partial) {
  const parts = [];
  if (count) parts.push(`${count} thing${count === 1 ? '' : 's'} waiting on you`);
  if (alerts) parts.push(`${alerts} run${alerts === 1 ? '' : 's'} to check`);
  if (parts.length) return `${parts.join(' and ')}${partial ? ' in the records available' : ''}.`;
  return partial ? 'Could not check everything that might need you.' : 'Nothing waits for you.';
}
