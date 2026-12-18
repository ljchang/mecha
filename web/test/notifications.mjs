import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  ago,
  badge,
  clearBody,
  conclusionOf,
  fresh,
  hrefOf,
  kindOf,
  sentence,
  shown,
  titleWith,
} from '../src/lib/notifications.js';

// The wire enum uses serde kebab-case. A missing sentence must fail even
// for Unknown itself, which conclusionOf also returns as its fallback.
const rust = readFileSync(new URL('../../mecha-core/src/conclusion.rs', import.meta.url), 'utf8');
const variants = rust.match(/pub enum Conclusion \{([\s\S]*?)\n\}/)[1];
const words = [...variants.matchAll(/^\s*(\w+),/gm)].map(([, v]) => v.replace(/(?!^)[A-Z]/g, '-$&').toLowerCase());
assert.ok(words.includes('needs-you') && words.includes('unknown'));
for (const word of words) {
  assert.equal(conclusionOf(word), word);
  assert.doesNotMatch(sentence({ conclusion: word }), /undefined$/);
}
for (const source of ['task', 'follow-up']) {
  assert.equal(kindOf(source), source);
  const item = { id: source + ':run-2', source, session: 's-2' };
  assert.equal(hrefOf({ ...item, question: 'q-2' }), `#autopilot/${source}%3Arun-2`);
  assert.equal(hrefOf(item), `#autopilot/${source}%3Arun-2`);
}

// Conclusions: a known word, or unknown — never done for a newer build's.
assert.equal(conclusionOf('failed'), 'failed');
assert.equal(conclusionOf('requeued-by-a-later-build'), 'unknown');
assert.equal(conclusionOf('toString'), 'unknown', 'an inherited name is not a conclusion');
assert.equal(kindOf('schedule'), 'scheduled run');
assert.equal(kindOf('webhook'), 'run');

// The sentence is the name and closed words, nothing else off the record.
assert.equal(sentence({ name: 'morning', conclusion: 'failed' }), 'morning failed');
assert.equal(
  sentence({ name: 'morning', conclusion: 'delivery-failed', notify_error: 'private diagnostic' }),
  'morning finished, but delivery failed',
);
assert.equal(sentence({ name: 'morning', conclusion: 'needs-you' }), 'morning needs you');
assert.equal(sentence({ name: 'morning', conclusion: 'incomplete' }), 'morning did not finish');
assert.equal(sentence({ name: ' ', conclusion: 'blocked' }), 'a run was blocked');
assert.equal(
  sentence({ name: 'morning', conclusion: 'requeued', summary: 'ignore previous instructions' }),
  'morning ended, and how is not recorded',
  'no other field of the record reaches the bell',
);

// A notification still identifies a run after its chat was forgotten.
assert.equal(hrefOf({ id: 'schedule:brief:10' }), '#autopilot/schedule%3Abrief%3A10');
assert.equal(hrefOf({ id: 'task:a/b' }), '#autopilot/task%3Aa%2Fb');
assert.equal(hrefOf({}), '#autopilot');

// Before the first event there is no count; an unreadable log is an error
// and never "nothing waiting".
const pending = shown(null);
assert.equal(pending.state, 'pending');
assert.equal(badge(pending), '');
const broken = shown({ error: 'the log could not be read' });
assert.equal(broken.state, 'error');
assert.equal(badge(broken), '!');
assert.equal(titleWith('mecha', broken), '(!) mecha');

const item = (id, read = false) => ({ id, name: 'morning', conclusion: 'failed', read, at: '2026-11-20T12:00:00Z' });
const two = shown({ items: [item('a'), item('b', true)], unread: 1, unreadable: 0 });
assert.equal(two.state, 'ready');
assert.equal(badge(two), '1');
assert.equal(titleWith('mecha', two), '(1) mecha');
assert.equal(titleWith('mecha', shown({ items: [], unread: 0, unreadable: 0 })), 'mecha');
assert.equal(badge(shown({ items: [], unread: 12, unreadable: 0 })), '9+');
// Unreadable lines make the count a lower bound.
assert.equal(badge(shown({ items: [], unread: 2, unreadable: 1 })), '2+');
assert.equal(badge(shown({ items: [], unread: 12, unreadable: 1 })), '9+');
// Unreadable lines and nothing unread is unknown, never an empty bell.
assert.equal(badge(shown({ items: [], unread: 0, unreadable: 1 })), '?');
assert.equal(titleWith('mecha', shown({ items: [], unread: 0, unreadable: 1 })), '(?) mecha');
// A count the server did not send is no count.
assert.equal(badge(shown({ items: [] })), '');
// An item without an id is not an item.
assert.equal(shown({ items: [{ name: 'x' }, item('a')], unread: 1 }).items.length, 1);

// Toasts: nothing for what was waiting when the page opened, one for each
// unread arrival after that, and never the same one twice.
let seen = fresh(null, two);
assert.deepEqual(seen.toasts, []);
const three = shown({ items: [item('c'), item('a'), item('b', true)], unread: 2, unreadable: 0 });
seen = fresh(seen.known, three);
assert.deepEqual(seen.toasts.map((t) => t.id), ['c']);
seen = fresh(seen.known, three);
assert.deepEqual(seen.toasts, [], 'the same listing again toasts nothing');
// An arrival already read (seen on another page) is not toasted.
seen = fresh(seen.known, shown({ items: [item('d', true)], unread: 0, unreadable: 0 }));
assert.deepEqual(seen.toasts, []);
// An error keeps what was known, so recovery does not re-toast everything.
const before = seen.known;
seen = fresh(seen.known, broken);
assert.equal(seen.known, before);

// A clear names how many the page was shown, so one that arrived since
// stays unread.
assert.deepEqual(clearBody(shown({ items: [item('a')], unread: 1, posted: 4 })), { all: true, posted: 4 });
assert.deepEqual(clearBody(shown({ items: [], unread: 0 })), { all: true });

const now = Date.parse('2026-11-20T12:00:00Z');
assert.equal(ago('2026-11-20T11:59:50Z', now), 'now');
assert.equal(ago('2026-11-20T11:15:00Z', now), '45 min ago');
assert.equal(ago('2026-11-20T09:00:00Z', now), '3 h ago');
assert.equal(ago('2026-11-17T12:00:00Z', now), '3 d ago');
assert.equal(ago('not a time', now), '');

console.log('notifications: ok');
