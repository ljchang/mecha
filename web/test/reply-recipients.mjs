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
import { isHeldReply, heldEntry, heldNotes, mayRelease, approveRequest } from '../src/lib/reply-recipients.js';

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
  { to: ['priya@example.edu'], cc: [], from: 'priya@example.edu', own: false, replyTo: [], followsReplyTo: false },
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

console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
