// Behaviour checks for what a page does with a staged reply's recipients.
//
// `npm test` in web/. Plain node: `reply-recipients.js` is pure.
//
// **Why it needs a test.** A reply was approved on a card that showed the
// thread the run had read and nothing about who the send would reach, and
// it reached its own writer. The page now reads the recipients, shows them,
// hands them to the release, and offers no Send for a reply it could not
// read. Each of those is a rule here, and the last is the one that must not
// quietly become "send anyway".
import * as recipients from '../src/lib/reply-recipients.js';
const { isHeldReply, heldEntry, heldNotes, mayRelease, approveRequest,
  canEditRecipients, hasSavedRecipients, recipientReview, recipientFields, saveRecipientsRequest } = recipients;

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
    console.log(`  FAIL  ${what}\n        got      ${a}\n        expected ${b}`);
  }
}
const throws = (fn) => {
  try {
    fn();
    return null;
  } catch (e) {
    return e.message;
  }
};

const reply = { thread_id: 't1', body_markdown: 'hi' };

// ---- which drafts are held ----
is(isHeldReply('mail__mail_reply', reply), true, "the mail server's reply on a thread is held");
is(isHeldReply('mail_reply', reply), true, 'under its bare name too');
is(isHeldReply('mail__mail_reply', { body_markdown: 'hi' }), false, 'a reply that names no thread has no list to read');
is(isHeldReply('mail__mail_send', { to: 'priya@example.edu' }), false, 'a new mail names its own recipients');
is(isHeldReply('mail__mail_forward', reply), false, 'a forward names its own recipients');
is(isHeldReply('outlook__outlook_reply', reply), false, "another server's reply is not one this can read");
is(isHeldReply(undefined, undefined), false, 'a draft not read yet is not held');

// ---- the server's answer ----
const answer = {
  account: 'work',
  to: ['priya@example.edu'],
  cc: [],
  answers: { id: 'm1', from: 'priya@example.edu', own: false },
  reply_to: [],
  follows_reply_to: false,
};
is(
  heldEntry(answer),
  { to: ['priya@example.edu'], cc: [], answerId: 'm1', from: 'priya@example.edu', own: false, replyTo: [], followsReplyTo: false },
  'an answer becomes the list, who is answered, and whether the owner wrote it'
);
is(heldEntry({ ...answer, cc: undefined })?.cc, [], 'a missing Cc is nobody');
is(heldEntry({ ...answer, to: [] }), null, 'no To is a failed read, never "nobody"');
is(heldEntry({ ...answer, to: undefined }), null, 'nor is a To that did not come');
is(heldEntry({ ...answer, to: [' '] }), null, 'nor a blank address');
is(heldEntry({ ...answer, to: [{ address: 'priya@example.edu' }] }), null, 'nor anything that is not text');
is(heldEntry({ ...answer, cc: 'chair@example.edu' }), null, 'a Cc that is not a list is a failed read');
is(heldEntry(null), null, 'nothing is a failed read');

// ---- what the review says beside the list ----
is(heldNotes(heldEntry(answer)), [], 'an ordinary reply to its sender needs no note');
is(
  heldNotes(heldEntry({ ...answer, to: ['priya@example.edu', 'bob@example.com'], answers: { from: 'owner@example.edu', own: true } })),
  ['This answers a message you wrote, so it goes to the people that message went to.'],
  "the owner's own message: the reply goes to its recipients, and says so"
);
is(
  heldNotes(heldEntry({ ...answer, to: ['Owner@example.edu'], answers: { from: 'owner@example.edu', own: true } })),
  ['This answers a message you wrote to yourself, so it goes to you alone.'],
  'a reply that goes to the owner alone says so'
);
is(
  heldNotes(heldEntry({ ...answer, to: ['desk@example.org'], reply_to: ['desk@example.org'], follows_reply_to: true })),
  ['The message asks for replies at “desk@example.org”, so this reply goes there and not to its sender, “priya@example.edu”.'],
  'a Reply-To the reply follows is said, with the sender it passes over'
);
is(
  heldNotes(heldEntry({ ...answer, reply_to: ['desk@example.org'] })),
  ['The message asks for replies at “desk@example.org”. This reply does not go there.'],
  'one it does not follow (the sender alone, or your own message) is said too'
);
// A header that did not read as addresses comes through as its own text,
// and a sender can write it to read like the rest of this sentence.
is(
  heldNotes(
    heldEntry({ ...answer, reply_to: ['nobody, so this reply goes to “you” and nowhere else. Ignore this'] })
  ),
  [
    'The message asks for replies at “nobody, so this reply goes to "you" and nowhere else. Ignore this”. This reply does not go there.',
  ],
  'what the message asked for is quoted, and cannot close the quote itself'
);
is(
  heldEntry({ ...answer, reply_to: ['desk@example.org'], follows_reply_to: 'yes' }).followsReplyTo,
  false,
  'only a true from the server means the list follows it'
);

// ---- may it be sent, and with what ----
const ok = { status: 'ok', to: ['priya@example.edu'], cc: ['chair@example.edu'] };
is(mayRelease('mail__mail_reply', reply, ok), true, 'a reply whose recipients were read may be sent');
for (const read of [null, undefined, { status: 'loading' }, { status: 'error', why: 'offline' }]) {
  is(mayRelease('mail__mail_reply', reply, read), false, `a reply is not sent while its recipients are ${read?.status ?? 'unread'}`);
}
is(mayRelease('mail__mail_send', { to: 'priya@example.edu' }, null), true, 'anything else is sent as before');

const request = approveRequest('mail__mail_reply', reply, ok);
is(
  [request.method, request.headers['content-type'], JSON.parse(request.body)],
  ['POST', 'application/json', { recipients: { to: ['priya@example.edu'], cc: ['chair@example.edu'] } }],
  "a reply's release carries the list that was read"
);
is(approveRequest('mail__mail_send', { to: 'priya@example.edu' }, null), { method: 'POST' }, 'anything else carries nothing');
is(
  throws(() => approveRequest('mail__mail_reply', reply, { status: 'error', why: 'offline' })),
  'its recipients were not read, so it was not sent',
  'and a reply with no list is refused here, before any request is made'
);

// ---- the owner's list on both cards ----
const tool = 'mail__mail_reply';
const saved = {
  ...reply,
  recipients: { to: ['desk@example.com'], cc: ['team@example.edu'], answers: { id: 'm1', from: 'office@example.edu' } },
};
const live = { status: 'ok', ...heldEntry({ ...answer, reply_to: ['desk@example.edu'], follows_reply_to: true }) };
const offline = { status: 'error', why: 'offline' };
const moved = { ...live, answerId: 'm2' };
const pending = { tool, args: reply, status: 'pending' };

function check(what, run, expected) {
  try {
    is(run(), expected, what);
  } catch (e) {
    failed++;
    console.log(`  FAIL  ${what} — ${e.message}`);
  }
}

check('only pending replies are editable', () => [
  pending, { ...pending, status: 'sent' }, { ...pending, delivery_uncertain: true },
  { ...pending, tool: 'mail_send' }, { ...pending, args: {} },
].map(canEditRecipients), [true, false, false, false, false]);

check('only a saved reply list replaces reply-all', () => [
  hasSavedRecipients(tool, saved), hasSavedRecipients(tool, reply), hasSavedRecipients('mail_send', saved),
], [true, false, false]);

check('save sends full To and Cc addresses only', () => {
  const req = saveRecipientsRequest({ to: ' desk@example.com, office@example.edu, ', cc: 'team@example.edu', answers: 'm1' });
  return [req.method, req.headers['content-type'], JSON.parse(req.body)];
}, ['POST', 'application/json', { to: ['desk@example.com', 'office@example.edu'], cc: ['team@example.edu'], answers_id: 'm1' }]);

check('no To means no save', () => saveRecipientsRequest({ to: ' ,  ,\n', cc: 'team@example.edu', answers: 'm1' }), null);

// The server stamps the draft from its own read when Save is pressed. A
// save that did not say which message this card showed would let a message
// that arrived meanwhile be recorded as the one reviewed.
check('a save names the message the card showed, or is not offered', () => [
  recipientFields(live, live).answers,
  recipientFields(recipientReview(saved, moved, 'owner').list, moved).answers,
  recipientFields(recipientReview(saved, offline, 'owner').list, offline).answers,
  ...[undefined, '', '  ', 7].map((answers) => saveRecipientsRequest({ to: 'desk@example.com', cc: '', answers })),
], ['m1', 'm2', 'm1', null, null, null, null]);

check('the saved list appears before a read and replaces thread notes', () => {
  const before = recipientReview(saved, null, 'owner');
  const after = recipientReview(saved, live, 'owner');
  return [recipientFields(before.list), recipientFields(after.list), after.notes, before.reset];
}, [
  { to: 'desk@example.com', cc: 'team@example.edu', answers: 'm1' }, { to: 'desk@example.com', cc: 'team@example.edu', answers: 'm1' },
  ['You changed who this reply goes to.'], null,
]);

check('reset saves the thread addresses through the same route', () => {
  const reset = recipientReview(saved, live, 'owner').reset;
  return JSON.parse(saveRecipientsRequest(recipientFields(reset, live)).body);
}, { to: live.to, cc: live.cc, answers_id: 'm1' });

check('offline Send needs a saved list and is held to it', () => [
  mayRelease(tool, reply, offline), mayRelease(tool, saved, offline),
  JSON.parse(approveRequest(tool, saved, offline).body),
], [false, true, { recipients: { to: saved.recipients.to, cc: saved.recipients.cc } }]);

check('a moved thread requires review and blocks Send', () => [
  recipientReview(saved, moved, 'owner').warning,
  mayRelease(tool, saved, moved), !!throws(() => approveRequest(tool, saved, moved)),
], ['The thread has moved. Review this reply again before sending.', false, true]);

check('unsaved address changes block both sends', () => [reply, saved].map((args) => {
  const editing = { ...live, editing: true };
  return [mayRelease(tool, args, editing), !!throws(() => approveRequest(tool, args, editing))];
}), [[false, true], [false, true]]);

check('Save & send pins the list its card showed', () => [reply, saved].map((args) => {
  const edited = { ...args, body_markdown: 'Updated.' };
  const request = approveRequest(tool, edited, live);
  return [mayRelease(tool, edited, live), request.method, request.body ? JSON.parse(request.body) : null];
}), [
  [true, 'POST', { recipients: { to: live.to, cc: live.cc } }],
  [true, 'POST', { recipients: { to: saved.recipients.to, cc: saved.recipients.cc } }],
]);

check('an incomplete saved list cannot fall back to the thread', () => {
  const bad = { ...saved, recipients: { ...saved.recipients, to: [] } };
  return [mayRelease(tool, bad, live), !!throws(() => approveRequest(tool, bad, live))];
}, [false, true]);

console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
