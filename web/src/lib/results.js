// Review → Results: what an unattended run came back with
// (AUTOPILOT-DESIGN.md §9, D2).
//
// Pure helpers for Results.svelte, tested in test/results.mjs.

/** How long a read mark can be undone before it is written. */
export const HOLD_MS = 5000;

/** The line under a card for a trigger's earlier unread runs, or null. */
export function earlierLine(card) {
  const n = card?.earlier?.length ?? 0;
  if (!n) return null;
  return `${n} earlier run${n === 1 ? '' : 's'} unread. Reading this result marks ${n === 1 ? 'it' : 'them'} read too.`;
}

/** One staged draft as a line: what it does and where it stands. */
export function draftLine(d) {
  const what = (d?.summary ?? '').trim() || d?.tool || 'a draft';
  const status = d?.status === 'pending' ? 'waiting in Drafts' : d?.status || 'unknown';
  return `${what} · ${status}`;
}

/** Cards still to show: everything but the one held, if any. A card is
 *  its run (`id`), never its session — follow-ups woken in one chat share
 *  a session. */
export function visibleCards(cards, held) {
  if (!Array.isArray(cards)) return [];
  return held ? cards.filter((c) => c.id !== held.id) : cards;
}

/** Home's line for a count reply, or null while it says nothing useful. */
export function homeLine(reply) {
  if (reply === undefined) return 'reading…';
  if (reply === null || reply.error) return 'could not be read';
  const n = reply.count ?? 0;
  if (!n) return null;
  return `${n} result${n === 1 ? '' : 's'} from your jobs to read`;
}

// The review lives in Drafts. A list without a pending id cannot point
// at a particular card.
export function pendingDraft(drafts) {
  return drafts?.find((d) => d.status === 'pending' && d.id)?.id;
}
