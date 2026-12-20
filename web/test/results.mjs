import assert from 'node:assert/strict';
import { draftLine, earlierLine, homeLine, visibleCards } from '../src/lib/results.js';

// Earlier runs: said only when there are some, singular and plural.
assert.equal(earlierLine({ earlier: [] }), null);
assert.equal(earlierLine({}), null);
assert.match(earlierLine({ earlier: ['a'] }), /^1 earlier run unread\. Reading this result marks it read too\.$/);
assert.match(earlierLine({ earlier: ['a', 'b', 'c'] }), /^3 earlier runs unread\. Reading this result marks them read too\.$/);

// A draft line says what and where; a status the page does not know is said as itself.
assert.equal(draftLine({ summary: 'send report', status: 'pending' }), 'send report · waiting in Drafts');
assert.equal(draftLine({ tool: 'mail__mail_send', summary: ' ', status: 'sent' }), 'mail__mail_send · sent');
assert.equal(draftLine({ summary: 'x' }), 'x · unknown');

// The held card leaves the list; nothing else does.
// Keyed by run, not session: two follow-ups woken in one chat share a session.
const cards = [{ id: 'followup:a', session: 'chat' }, { id: 'followup:b', session: 'chat' }];
assert.deepEqual(visibleCards(cards, { id: 'followup:a' }), [{ id: 'followup:b', session: 'chat' }]);
assert.deepEqual(visibleCards(cards, null), cards);
assert.deepEqual(visibleCards(null, null), []);

// Home: reading, unreadable, nothing, some — and an unreadable count is never "none".
assert.equal(homeLine(undefined), 'reading…');
assert.equal(homeLine(null), 'could not be read');
assert.equal(homeLine({ error: 'disk' }), 'could not be read');
assert.equal(homeLine({ count: 0 }), null);
assert.equal(homeLine({ count: 1 }), '1 result from your jobs to read');
assert.equal(homeLine({ count: 4 }), '4 results from your jobs to read');

console.log('results: ok');
