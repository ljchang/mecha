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
  // Released once with no known outcome. The store still calls it pending,
  // and it may be in somebody's inbox: a line that says so, never a card
  // offering to send it again. The outbox is where it is settled.
  if (d.delivery_uncertain && d.status !== 'rejected') {
    return { kind: 'drafted', ...said, state: 'uncertain', status: d.status, when: null };
  }
  if (d.status === 'pending') {
    // The object the page fetched is kept, unless it says the send was
    // unconfirmed and the store no longer does: the owner settled it, so
    // it is read again.
    const kept = held?.draft && !held.draft.delivery_uncertain ? held.draft : null;
    return {
      kind: 'draft',
      ...said,
      draft: kept,
      busy: held?.busy ?? false,
      // A failed release stays on its card. A failed read does not: with
      // no object there is nothing to show it on, and the read is tried
      // again.
      error: kept ? (held.error ?? null) : null,
      // What the store recorded of a release that failed. It outlives the
      // page, which `error` does not.
      failed: d.error ?? null,
      later: held?.later ?? false,
      // Who a reply goes to, as the card read it (`ReplyRecipients`), and
      // the card's "read it again". Kept with the object they were read
      // for: a rebuilt card with no list would offer no Send, and nothing
      // would read one, because the draft on screen has not changed.
      recipients: kept ? (held.recipients ?? null) : null,
      rereadRecipients: held?.rereadRecipients ?? 0,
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
  // What this page saw settle: a release it made itself. A read whose walk
  // of the store ran just before that release wrote still calls the draft
  // pending, and would redraw a Send button on mail that has gone. The
  // page's line stands until a read agrees with it.
  const settled = new Map(
    held.filter((e) => e.kind === 'drafted' && e.id && SETTLED.has(e.state)).map((e) => [e.id, e])
  );
  const under = new Map();
  const loose = [];
  for (const d of drafts) {
    const entry = d.status === 'pending' && settled.has(d.id) ? settled.get(d.id) : draftEntry(d, cards.get(d.id));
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

/**
 * The waiting cards whose reviewable object the page has not fetched yet.
 * `inFlight` holds the ids being fetched now. It is kept by id and not on
 * the entry, because a re-read replaces the entry while its fetch is still
 * on the wire.
 */
export function unfilled(entries, inFlight = new Set()) {
  return entries.filter((e) => e.kind === 'draft' && e.id && !e.draft && !e.error && !inFlight.has(e.id));
}

/**
 * May this card be sent from here? Not when the store, or the object the
 * page fetched, says its last release has no known outcome.
 */
export function unconfirmed(entry) {
  return entry.draft?.delivery_uncertain === true;
}

/**
 * The line a settled draft shows. `when` is an RFC 3339 stamp or null;
 * `clock` renders it (the page's own, so the test can fix the zone).
 */
export function draftedLine(entry, clock = (iso) => iso) {
  const what = entry.headline || entry.label || 'a draft';
  const stamp = entry.when ? clock(entry.when) : '';
  const at = stamp ? ` ${stamp}` : '';
  switch (entry.state) {
    case 'unread':
      return "this chat's drafts could not be read from the outbox — look there before taking anything as sent";
    case 'sent':
      return `sent${at} — ${what}`;
    case 'rejected':
      return `not sent — rejected${at} — ${what}`;
    case 'uncertain':
      return `mecha could not confirm this was sent — ${what}. Check your sent mail, then settle it in the outbox`;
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
