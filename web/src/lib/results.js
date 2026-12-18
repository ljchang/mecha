// Review → Results: what an unattended run came back with
// (ASSISTANT-FOLLOW-THROUGH-DESIGN.md §Jobs from the web, step 1).
//
// Pure helpers for Results.svelte, tested in test/results.mjs.

/** The owner's three verdicts, as [wire word, button label]. The server
 *  accepts exactly these (`Verdict::from_owner`). */
export const VERDICTS = [
  ['useful', 'useful'],
  ['not_useful', 'not useful'],
  ['dismissed', 'dismiss'],
];

/** How long a verdict waits in the page, undoable, before it is written. */
export const HOLD_MS = 5000;

/** The words a held verdict is announced with. */
export function heldWords(verdict) {
  return { useful: 'marked useful', not_useful: 'marked not useful', dismissed: 'dismissed' }[verdict] ?? verdict;
}

/** The line under a card for a trigger's earlier unjudged runs, or null. */
export function earlierLine(card) {
  const n = card?.earlier?.length ?? 0;
  if (!n) return null;
  return `${n} earlier run${n === 1 ? '' : 's'} not looked at — your verdict here sets ${n === 1 ? 'it' : 'them'} aside`;
}

/** One staged draft as a line: what it does and where it stands. */
export function draftLine(d) {
  const what = (d?.summary ?? '').trim() || d?.tool || 'a draft';
  const status = d?.status === 'pending' ? 'waiting in Drafts' : d?.status || 'unknown';
  return `${what} — ${status}`;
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
