// The list is newest first. The reader works forward through the thread,
// and through the drafts under each message in the order they were staged.
import { toolSuffix, readOf, forwardedMessage } from './outbox-view.js';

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

/** Where a card with no message to sit under goes: after the thread. */
export const AFTER_THREAD = 'end';

// The store can change between the list and the detail, including an edit
// to which thread the draft answers. Only the whole, still waiting draft
// gets a card. Its own arguments say where it goes.
//
// A card sits under the message the draft acts on, by the rule the send
// follows, so its place never says something the card does not:
// - a draft that names a message goes under it;
// - a reply that names none answers the newest message when it is sent;
// - a forward that names none sends the message its files come from
//   (`forwardedMessage`, the card's own rule), never the newest.
// When that message is not in the thread as the page has it, or cannot be
// told, the card goes after the thread and under no message.
export function placeDrafts(details, thread, messages) {
  const newest = messages.findLastIndex((m) => !m.footer);
  const under = (id) => (id ? messages.findIndex((m) => !m.footer && m.id === id) : -1);
  const places = new Map();
  for (const detail of details) {
    if (!belongsToThread(detail, thread, detail.args)) continue;
    const { message_id } = detail.args;
    let at;
    if (message_id) at = under(message_id);
    else if (toolSuffix(detail.tool) === 'mail_forward') at = under(forwardedMessage(readOf(detail), detail.args)?.replyId);
    else at = newest;
    const key = at < 0 ? AFTER_THREAD : at;
    if (!places.has(key)) places.set(key, []);
    places.get(key).push(detail);
  }
  return places;
}
