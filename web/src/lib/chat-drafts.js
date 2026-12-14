// Where a chat's own drafts go in its transcript, and what each one shows.
//
// The chat used to learn of a draft from one live event at the end of the
// run. Reload the page and the card was gone, along with the "sent" line
// that replaced it, and all the transcript still said was the model's
// sentence that a draft was waiting. The owner could not tell from a chat
// whether its mail had gone, and went to check the mailbox instead.
//
// The outbox knows, so the chat's read now carries `drafts`: this chat's own
// drafts with the state the store has for each. This module turns that list
// into entries. No DOM and no fetch, so `test/chat-drafts.mjs` runs it in
// plain node.

/** The states a draft has once it is no longer waiting. */
const SETTLED = new Set(['sent', 'rejected']);

/**
 * One entry for a draft as the store has it.
 *
 * A waiting draft is a card (`kind: 'draft'`), whose reviewable object the
 * page fetches from `/api/outbox/{id}`; `held` is the entry the page already
 * has for it, whose fetched object and open/closed state are kept so a
 * re-read does not blank a card someone is reading. A settled one is a line
 * (`kind: 'drafted'`) that says what happened and when. A state this page
 * does not know is shown as a line naming it, never dropped and never drawn
 * as a card with a Send button.
 */
export function draftEntry(d, held) {
  const said = { id: d.id, label: d.label ?? '', headline: d.headline ?? '' };
  if (d.status === 'pending') {
    return {
      kind: 'draft',
      ...said,
      draft: held?.draft ?? null,
      busy: held?.busy ?? false,
      // A failed release stays on its card. A failed read does not: with
      // no object there is nothing to show it on, and the read is tried
      // again.
      error: held?.draft ? (held.error ?? null) : null,
      later: held?.later ?? false,
      showSource: held?.showSource ?? false,
      showArgs: held?.showArgs ?? false,
    };
  }
  return {
    kind: 'drafted',
    ...said,
    state: SETTLED.has(d.status) ? d.status : 'unknown',
    status: d.status,
    when: d.resolved_at ?? null,
  };
}

/**
 * `entries` (the transcript's) with each of `drafts` placed directly under
 * the tool call that staged it, in the order they were staged. A draft
 * whose call the transcript no longer shows goes at the end, so it is never
 * lost. `held` is the page's current entries, searched for the cards it
 * already has.
 */
export function placeDrafts(entries, drafts, held = []) {
  // The server could not read the outbox. That is not "no drafts", so the
  // transcript says so where a card would have been.
  if (drafts === null) return [...entries, { kind: 'drafted', id: null, state: 'unread' }];
  if (!drafts?.length) return entries;
  const cards = new Map(held.filter((e) => e.kind === 'draft' && e.id).map((e) => [e.id, e]));
  const under = new Map();
  const loose = [];
  for (const d of drafts) {
    const entry = draftEntry(d, cards.get(d.id));
    const at = d.call_id ? entries.findIndex((e) => e.kind === 'tool' && e.id === d.call_id) : -1;
    if (at < 0) loose.push(entry);
    else under.set(at, [...(under.get(at) ?? []), entry]);
  }
  const out = [];
  entries.forEach((e, i) => {
    out.push(e);
    if (under.has(i)) out.push(...under.get(i));
  });
  return [...out, ...loose];
}

/**
 * Is `e` something only this page holds about a draft the store now
 * accounts for? Such an entry is not carried over a re-read: the placed one
 * replaces it, or a card would be drawn twice.
 */
export function supersededBy(drafts) {
  const known = new Set((drafts ?? []).map((d) => d.id));
  return (e) => (e.kind === 'draft' || e.kind === 'drafted') && known.has(e.id);
}

/** The waiting cards whose reviewable object the page has not fetched yet. */
export function unfilled(entries) {
  return entries.filter((e) => e.kind === 'draft' && e.id && !e.draft && !e.error && !e.filling);
}

/**
 * The line a settled draft shows. `when` is an RFC 3339 stamp or null;
 * `clock` renders it (the page's own, so the test can fix the zone).
 */
export function draftedLine(entry, clock = (iso) => iso) {
  const what = entry.headline || entry.label || 'a draft';
  const at = entry.when ? ` ${clock(entry.when)}` : '';
  switch (entry.state) {
    case 'unread':
      return "this chat's drafts could not be read from the outbox — look there before taking anything as sent";
    case 'sent':
      return `sent${at} — ${what}`;
    case 'rejected':
      return `not sent — rejected${at} — ${what}`;
    default:
      return `${what} — the outbox says "${entry.status}"; open the outbox to see it`;
  }
}

/**
 * A stamp as a person reads it: the time alone for today, the date with it
 * otherwise. `now` is a parameter so the test does not depend on the day.
 */
export function draftClock(iso, now = new Date()) {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return '';
  const time = at.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
  if (at.toDateString() === now.toDateString()) return `at ${time}`;
  const day = at.toLocaleDateString([], { month: 'short', day: 'numeric' });
  return `${day}, ${time}`;
}
