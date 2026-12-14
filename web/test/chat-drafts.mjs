// Behaviour checks for where a chat's own drafts go in its transcript.
//
// `npm test` in web/. Plain node: `chat-drafts.js` is pure.
//
// **Why it needs a test.** The chat's draft card came from one live event
// and lived only in the page. Reload, and neither the card nor the "sent"
// line that replaced it came back, so the owner could not tell from a chat
// whether its mail had gone. The chat's read now lists its drafts with the
// state the outbox has for each, and these are the rules for drawing them:
// under the call that staged each, a card only while it waits, and never a
// Send button on something already sent.
import {
  draftEntry,
  placeDrafts,
  supersededBy,
  unfilled,
  unconfirmed,
  draftedLine,
  draftClock,
} from '../src/lib/chat-drafts.js';

let passed = 0;
let failed = 0;
function is(actual, expected, what) {
  const a = JSON.stringify(actual);
  const b = JSON.stringify(expected);
  if (a === b) {
    passed++;
    console.log(`  ok    ${what}`);
  } else {
    failed++;
    console.log(`  FAIL  ${what}\n        got  ${a}\n        want ${b}`);
  }
}

const transcript = [
  { kind: 'user', text: 'send the receipt' },
  { kind: 'tool', id: 'call-1', name: 'mail__mail_reply' },
  { kind: 'assistant', text: 'staged, awaiting your release' },
  { kind: 'user', text: 'fix the name' },
  { kind: 'tool', id: 'call-2', name: 'mail__mail_reply' },
  { kind: 'assistant', text: 'staged again' },
];
const drafts = [
  { id: 'd1', call_id: 'call-1', status: 'sent', resolved_at: '2026-01-02T00:01:00Z', label: 'Reply', headline: 'Re: Plans' },
  { id: 'd2', call_id: 'call-2', status: 'pending', resolved_at: null, label: 'Reply', headline: 'Re: Plans' },
];
const shape = (entries) => entries.map((e) => (e.kind === 'draft' || e.kind === 'drafted' ? `${e.kind}:${e.id}:${e.state ?? 'waiting'}` : e.kind));

// ---- the owner's case: one version sent, its correction still waiting ----
{
  const placed = placeDrafts(transcript, drafts);
  is(
    shape(placed),
    ['user', 'tool', 'drafted:d1:sent', 'assistant', 'user', 'tool', 'draft:d2:waiting', 'assistant'],
    'each draft sits under the call that staged it: the first sent, the second still a card'
  );
  is(placed.filter((e) => e.kind === 'draft').length, 1, 'and only the waiting one can be sent from here');
  is(transcript.length, 6, 'the transcript it was given is not changed');
}

// ---- what a card keeps across a re-read ----
{
  const held = [{ kind: 'draft', id: 'd2', draft: { headline: 'Re: Plans' }, showSource: true, later: true, error: 'the send failed' }];
  const card = placeDrafts(transcript, drafts, held).find((e) => e.id === 'd2');
  is(
    [card.draft.headline, card.showSource, card.later, card.error],
    ['Re: Plans', true, true, 'the send failed'],
    'the fetched draft, what was opened, Later, and a failed send all stay on the card'
  );
  const unread = placeDrafts(transcript, drafts, [{ kind: 'draft', id: 'd2', draft: null, error: 'could not be read' }]).find(
    (e) => e.id === 'd2'
  );
  is([unread.draft, unread.error], [null, null], 'a card that could not be read is tried again, not left saying so');
  is(unfilled([unread, card]).map((e) => e.id), ['d2'], 'and it is the one the page fetches');
  is(unfilled([unread], new Set(['d2'])).length, 0, 'never twice at once, across a re-read that replaced the card');
}

// ---- a release nobody could confirm: the store says pending, the mail may have gone ----
{
  const unsure = { ...drafts[1], delivery_uncertain: true, error: 'the send timed out' };
  const held = [{ kind: 'draft', id: 'd2', draft: { headline: 'Re: Plans' } }];
  const placed = placeDrafts(transcript, [drafts[0], unsure], held);
  is(
    shape(placed).filter((s) => s.includes('d2')),
    ['drafted:d2:uncertain'],
    'it is a line, never a card with a Send button, whatever the page held'
  );
  is(
    draftedLine(placed.find((e) => e.id === 'd2')),
    'mecha could not confirm this was sent — Re: Plans. Check your sent mail, then settle it in the outbox',
    'and the line says what to do'
  );
  is(unconfirmed({ kind: 'draft', id: 'd2', draft: { delivery_uncertain: true } }), true, 'a card whose fetched object says so is not sendable either');
  is(unconfirmed({ kind: 'draft', id: 'd2', draft: { headline: 'x' } }), false, 'an ordinary waiting card is');
  is(unconfirmed({ kind: 'draft', id: 'd2', draft: null }), false, 'and one not read yet is not called unconfirmed');

  // Settled in the outbox as not sent: it waits again, and is read again.
  const settled = placeDrafts(transcript, drafts, [{ kind: 'draft', id: 'd2', draft: { delivery_uncertain: true } }]).find(
    (e) => e.id === 'd2'
  );
  is([settled.kind, settled.draft], ['draft', null], 'once the store stops saying so, the card comes back and is fetched fresh');

  const failed = placeDrafts(transcript, [{ ...drafts[1], error: 'the mailbox refused it' }]).find((e) => e.id === 'd2');
  is([failed.kind, failed.failed], ['draft', 'the mailbox refused it'], 'a release that failed outright is still a card, and says why');
}

// ---- a read that is older than the page's own send ----
{
  const mine = { kind: 'drafted', id: 'd2', state: 'sent', status: 'sent', when: '2026-01-02T00:05:00Z', headline: 'Re: Plans' };
  const stale = placeDrafts(transcript, drafts, [mine]);
  is(
    shape(stale).filter((s) => s.includes('d2')),
    ['drafted:d2:sent'],
    'a list read just before the send wrote does not put Send back on mail that has gone'
  );
  const agreed = placeDrafts(transcript, [drafts[0], { ...drafts[1], status: 'sent', resolved_at: '2026-01-02T00:05:01Z' }], [mine]);
  is(agreed.find((e) => e.id === 'd2').when, '2026-01-02T00:05:01Z', "and once the store agrees, the line is the store's");
}

// ---- states and placements that are not the usual ----
{
  const odd = [
    { id: 'd3', call_id: 'call-gone', status: 'rejected', resolved_at: null, label: 'New mail', headline: '' },
    { id: 'd4', call_id: null, status: 'pending', label: 'Reply', headline: 'Re: Notes' },
    { id: 'd5', call_id: 'call-1', status: 'held', label: 'Reply', headline: 'Re: Plans' },
  ];
  const placed = placeDrafts(transcript, odd);
  is(
    shape(placed),
    ['user', 'tool', 'drafted:d5:unknown', 'assistant', 'user', 'tool', 'assistant', 'drafted:d3:rejected', 'draft:d4:waiting'],
    'a draft whose call the transcript no longer shows goes at the end, never nowhere'
  );
  is(
    placed.some((e) => e.kind === 'draft' && e.id === 'd5'),
    false,
    'a state this page does not know is a line, never a card with a Send button'
  );
  const twice = placeDrafts(transcript, [drafts[0], { ...drafts[1], call_id: 'call-1' }]);
  is(shape(twice).slice(1, 4), ['tool', 'drafted:d1:sent', 'draft:d2:waiting'], 'two under one call keep the order they were staged in');

  is(placeDrafts(transcript, []), transcript, 'a chat with no drafts is its transcript');
  is(placeDrafts(transcript, undefined), transcript, 'and so is one from a server that sends no list');
  const unreadable = placeDrafts(transcript, null);
  is(shape(unreadable).at(-1), 'drafted:null:unread', 'an outbox that could not be read is said, not shown as no drafts');
}

// ---- what the page's own cards give way to ----
{
  const placed = supersededBy(drafts);
  is(placed({ kind: 'draft', id: 'd2' }), true, "the page's card for a listed draft is not carried as well");
  is(placed({ kind: 'drafted', id: 'd1', state: 'sent' }), true, 'nor its own line for one it just sent');
  is(placed({ kind: 'draft', id: 'd9' }), false, 'a card the list does not have yet is carried');
  is(placed({ kind: 'notice', text: 'late' }), false, 'a notice is not a draft');
  is(supersededBy(null)({ kind: 'draft', id: 'd2' }), false, 'and with no list, every card is carried');
}

// ---- the line a settled draft shows ----
{
  const clock = (iso) => `at ${iso.slice(11, 16)}`;
  is(draftedLine(draftEntry(drafts[0]), clock), 'sent at 00:01 — Re: Plans', 'sent, when, and what');
  is(
    draftedLine(draftEntry({ id: 'd3', status: 'rejected', resolved_at: null, label: 'New mail', headline: '' })),
    'not sent — rejected — New mail',
    'a refused draft says it was not sent, by its kind when it has no subject'
  );
  is(
    draftedLine(draftEntry({ id: 'd5', status: 'held', label: 'Reply', headline: 'Re: Plans' })),
    'Re: Plans — the outbox says "held"; open the outbox to see it',
    'an unknown state names itself and claims nothing'
  );
  is(
    draftedLine({ kind: 'drafted', id: null, state: 'unread' }).includes('could not be read'),
    true,
    'an unreadable outbox is said in words'
  );
  const now = new Date(2026, 0, 2, 12, 0);
  is(draftClock(new Date(2026, 0, 2, 9, 5).toISOString(), now).startsWith('at '), true, 'today is a time');
  is(draftClock(new Date(2026, 0, 1, 9, 5).toISOString(), now).startsWith('at '), false, 'another day carries its date');
  is(draftClock('not a stamp', now), '', 'a stamp that is none adds nothing');
  is(
    draftedLine({ kind: 'drafted', state: 'sent', when: 'not a stamp', headline: 'Re: Plans' }, (iso) => draftClock(iso, now)),
    'sent — Re: Plans',
    'not even a second space'
  );
}

console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
