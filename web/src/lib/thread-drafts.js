// The list is newest first. The reader works forward through the thread,
// and through the drafts under each message in the order they were staged.
import { toolSuffix } from './outbox-view.js';

function belongsToThread(row, thread, { thread_id, account } = row) {
  return row.status === 'pending' && row.kind !== 'publish'
    && ['mail_reply', 'mail_forward'].includes(toolSuffix(row.tool))
    && !!thread.thread_id && thread_id === thread.thread_id
    && (account == null || account === thread.account);
}

export function threadDrafts(list, thread) {
  if (!Array.isArray(list?.pending)) return { error: 'Could not read the draft list.' };
  const rows = list.pending.filter((row) => belongsToThread(row, thread));
  return { rows: rows.sort((a, b) => Date.parse(a.created_at) - Date.parse(b.created_at)) };
}

// The store can change between the list and the detail, including an edit
// to which thread the draft answers. Only the whole, still waiting draft
// gets a card. Its own arguments say where it goes.
export function placeDrafts(details, thread, messages) {
  const newest = messages.findLastIndex((m) => !m.footer);
  const places = new Map();
  for (const detail of details) {
    if (!belongsToThread(detail, thread, detail.args)) continue;
    const { message_id } = detail.args;
    const pinned = message_id ? messages.findIndex((m) => m.id === message_id) : -1;
    // -1 leaves the card after the raw read if the message format changed.
    const at = pinned < 0 ? newest : pinned;
    if (!places.has(at)) places.set(at, []);
    places.get(at).push(detail);
  }
  return places;
}
