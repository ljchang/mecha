// A result belongs to one run. Two follow-ups can share the same chat.
export function resultIndex(cards) {
  return new Map((cards ?? []).map(c => [c.id, c]));
}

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
