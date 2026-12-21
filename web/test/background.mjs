import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  AGENT,
  CLOSED_STATUSES,
  QUIET_STOPS,
  assistantRows,
  jobLine,
  jobState,
  openChatHref,
  partialRead,
  runBadge,
  runState,
  sectionOf,
  sortKey,
  taintBadge,
  when,
} from '../src/lib/background.js';

const now = Date.parse('2026-11-20T12:00:00Z');
const hoursAgo = (h) => new Date(now - h * 3_600_000).toISOString();

// States: a known one, or unknown — never done for what the server did not say.
for (const s of ['running', 'waiting', 'done', 'failed', 'unknown']) assert.equal(runState(s), s);
assert.equal(runState('re-queued-by-a-later-build'), 'unknown');
assert.equal(runState(undefined), 'unknown');
assert.equal(runState('toString'), 'unknown', 'an inherited name is not a state');
assert.equal(jobState('ok'), 'ok');
assert.equal(jobState('activating'), 'unknown');

assert.equal(runBadge({ state: 'done', conclusion: 'incomplete' }).word, 'incomplete');
assert.equal(runBadge({ state: 'done', conclusion: 'blocked' }).word, 'blocked');
assert.equal(runBadge({ state: 'done', conclusion: 'later-build' }).word, 'state unknown');
assert.equal(runBadge({ state: 'done', conclusion: 'needs-you', question: 'q-1' }).word, 'done');

// Sections: rows, error, unavailable — and a missing one is an error, never empty.
assert.deepEqual(sectionOf({ triggers: { rows: [] } }, 'triggers'), { rows: [], unreadable: 0, truncated: false });
assert.deepEqual(sectionOf({ triggers: { error: 'disk' } }, 'triggers'), { error: 'disk' });
assert.deepEqual(sectionOf({ jobs: { unavailable: 'no systemctl' } }, 'jobs'), { unavailable: 'no systemctl' });
assert.ok(sectionOf({}, 'jobs').error, 'no answer is not no jobs');
assert.ok(sectionOf(null, 'triggers').error);
assert.equal(sectionOf({ triggers: { rows: [], unreadable: 2, truncated: true } }, 'triggers').unreadable, 2);

// Taint: outside, unknown when unrecorded, nothing when recorded clean.
assert.equal(taintBadge({ taint: { private: true, untrusted: true } }), 'outside');
assert.equal(taintBadge({ taint: { private: true, untrusted: false } }), null);
assert.equal(taintBadge({ taint: null }), 'unknown', 'not recorded is not clean');
assert.equal(taintBadge({}), 'unknown');

// One copy of the board's words: task-view.js imports them from here rather
// than keeping its own (the home-view precedent for `isActionable`).
assert.equal(AGENT, 'mecha');
assert.deepEqual(CLOSED_STATUSES, ['done', 'dropped']);
assert.deepEqual(QUIET_STOPS, ['interrupted', 'parked', 'stopped', 'shutdown']);
const board = fs.readFileSync(path.join(path.dirname(fileURLToPath(import.meta.url)), '../src/lib/task-view.js'), 'utf8');
const shared = board.match(/import \{([^}]+)\} from '\.\/background\.js'/)?.[1].split(',').map((s) => s.trim());
for (const name of ['AGENT', 'CLOSED_STATUSES', 'QUIET_STOPS', 'taintBadge']) {
  assert.ok(shared?.includes(name), 'Tasks imports ' + name);
  assert.doesNotMatch(board, new RegExp(`const ${name}\\s*=`), `Tasks keeps its own ${name}`);
}
assert.doesNotMatch(board, /\['interrupted', 'parked'/, 'Tasks spells the quiet stops out again');

// Merged, newest first; a run in flight on top, untimed history last.
const body = {
  triggers: { rows: [
    { kind: 'trigger', name: 'morning-brief', state: 'done', started_at: hoursAgo(5), finished_at: hoursAgo(5), session: 's-t1', taint: null },
    { kind: 'trigger', name: 'nightly', state: 'running', started_at: hoursAgo(0.2), finished_at: null, session: null, taint: null },
    { kind: 'trigger', name: 'later-build', state: 'brand-new', started_at: hoursAgo(1), finished_at: hoursAgo(1), session: 's-t2', taint: null },
  ] },
  tasks: { rows: [{ kind: 'task', task: 't1', name: 'check the nightly build', state: 'done', finished_at: hoursAgo(3), conclusion: 'blocked' }] },
  follow_ups: { error: 'workflow store unreadable' },
  jobs: { unavailable: 'no systemctl' },
};
const merged = assistantRows(body);
assert.deepEqual(merged.map((r) => r.name), ['nightly', 'later-build', 'check the nightly build', 'morning-brief']);
assert.equal(merged[1].state, 'unknown', 'a state this build cannot name is drawn unknown');
assert.equal(sortKey({ state: 'done' }), -Infinity);
assert.equal(sortKey({ state: 'waiting' }), Infinity);

// Times, relative.
assert.equal(when(null, now), 'never');
assert.equal(when('garbage', now), 'unknown');
assert.equal(when(hoursAgo(0.5), now), '30m ago');
assert.equal(when(hoursAgo(5), now), '5h ago');
assert.equal(when(hoursAgo(24 * 3), now), '3d ago');
assert.equal(when(new Date(now + 2 * 3_600_000).toISOString(), now), 'in 2h');

// Jobs, one line each.
assert.equal(
  jobLine({ timer: 'mecha-mail-rules.timer', state: 'ok', last_run: hoursAgo(1), next_run: new Date(now + 600_000).toISOString() }, now),
  'mail-rules · ok · last 1h ago · next in 10m',
);
assert.equal(
  jobLine({ timer: 'mecha-ruminate.timer', state: 'failed', last_run: hoursAgo(9), next_run: null, detail: 'last run: exit-code' }, now),
  'ruminate · failed · last 9h ago · next never · last run: exit-code',
);
assert.match(jobLine({ timer: 'mecha-x.timer', state: 'weird' }, now), /· unknown ·/);

// Open chat: by session id, and nothing made up when there is none.
assert.equal(openChatHref({ session: '20261120T090000-aaaa' }), '#chat/20261120T090000-aaaa');
assert.equal(openChatHref({ session: null }), null);
assert.equal(openChatHref({ session: '  ' }), null);
// A board that is off is not a store that could not be read; a section
// that really fell short still is.
const off = { error: 'the task board is off' };
assert.equal(Boolean(partialRead({ rows: [] }, { rows: [] }, off, false)), false);
assert.equal(Boolean(partialRead({ rows: [] }, { rows: [] }, off, true)), true);
assert.equal(Boolean(partialRead({ truncated: true }, null, off, false)), true);
assert.equal(Boolean(partialRead(null, { unreadable: 2 }, null, true)), true);
console.log('background: ok');
