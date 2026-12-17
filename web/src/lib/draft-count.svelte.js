// The badge keeps just the number. Home and Chat already read the backlog,
// and Calendar, a mail thread and Drafts itself already read the list.
// A slow answer from a page we left must not replace a newer count.
import { writable } from 'svelte/store';
import { apiFetch as fetch } from './api.js';
import { queueCount } from './home-view.js';
import { draftCounts } from './outbox-view.js';

export const draftCount = writable(null);
let asked = 0;
let answered = 0;

async function counted(request, count, signal) {
  const turn = ++asked;
  let n = null;
  try {
    const res = await request;
    if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
    const body = await res.json();
    n = count(body);
    return body;
  } finally {
    if (!signal?.aborted && turn > answered) {
      answered = turn;
      draftCount.set(Number.isSafeInteger(n) && n >= 0 ? n : null);
    }
  }
}

export function readSummary(signal) {
  return counted(fetch('/api/summary', { signal }), (body) => queueCount(body, 'outbox drafts')?.n, signal);
}

export function readDrafts(signal) {
  return counted(fetch('/api/outbox', { signal }), (body) => {
    const counts = draftCounts(body?.pending);
    if (!counts) throw new Error('Could not read the draft list.');
    return counts.all;
  }, signal);
}

// A failed read already cleared the badge. Only the list has an error line.
export function refreshDraftCount() {
  return readDrafts().catch(() => {});
}
