// The home page's pure half, and the doors it opens.
//
// `npm test` in web/. Home is counts, so the rules worth pinning are about
// what a count means: a failed read stays null (a dash, never a zero), the
// mail count is the desk's "Needs you" lane, and the task count leaves
// finished work out. Then the doors: a `tasks/<view>` target that names no
// view lands on the default one silently, and the Rust guard over home's
// queue map does not check Tasks' views, so this does.
import { get } from 'svelte/store';
import { draftCount, readDrafts, readSummary, refreshDraftCount } from '../src/lib/draft-count.svelte.js';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { needsYou, fyi, actionable, isActionable, isJob, byDue, byAdded, byMine, placeMove, workflowGroups, healthLine, queueCount } from '../src/lib/home-view.js';

// Unread passes through: null stays null, undefined stays undefined.
assert.equal(needsYou(null), null);
assert.equal(needsYou(undefined), undefined);
assert.equal(actionable(null), null);
assert.equal(fyi(null), 0);

// Mail's "Needs you" lane, in the desk's order — the count on home is the
// count the owner lands on.
const rows = [
  { thread_id: 'a', account: 'w', state: 'classified', bucket: 'respond', urgency: 'week', date: '2026-09-01' },
  { thread_id: 'b', account: 'w', state: 'classified', bucket: 'notify', urgency: 'now', date: '2026-09-02' },
  { thread_id: 'c', account: 'w', state: 'classified', bucket: 'respond', urgency: 'now', date: '2026-08-01' },
  { thread_id: 'd', account: 'w', state: 'acted', bucket: 'respond', urgency: 'now', date: '2026-09-03' },
  { thread_id: 'e', account: 'w', state: 'failed', date: '2026-09-04' },
];
assert.deepEqual(needsYou(rows).map((r) => r.thread_id), ['c', 'a', 'e']);
assert.equal(fyi(rows), 1);

// The Tasks card counts what its tap lands on — the board's actionable view
// (next or inbox) — not every open task: scheduled and waiting are other
// views, and closed statuses are none. `completed_at` alone does not close a
// task here, because it does not on the board either: one predicate, two
// readers, and the fixture below holds a row that would split two copies.
const tasks = [
  { id: 'w', status: 'waiting' },
  { id: 'n', status: 'next' },
  { id: 'late', status: 'next', due_at: '2026-09-20', overdue: true },
  { id: 'new', status: 'inbox' },
  { id: 'later', status: 'scheduled', due_at: '2026-10-01' },
  { id: 'done', status: 'done', overdue: true },
  { id: 'gone', status: 'dropped' },
  { id: 'finished', status: 'next', completed_at: '2026-09-01' },
  // Shapes the board really hands out (`tasks work`, `open_task_conversation`):
  // in flight — waiting on the agent, with its session.
  { id: 'job', status: 'waiting', waiting_on: 'mecha', session: 'ses-1' },
  // closed after a delegation — Done's, not a job.
  { id: 'ruled', status: 'done', session: 'ses-2', waiting_on: null },
  // a conversation opened about a to-do: a session, status untouched.
  { id: 'chatted', status: 'next', session: 'ses-3', run: { recorded: true } },
];
assert.deepEqual(actionable(tasks).map((t) => t.id), ['n', 'late', 'new', 'finished', 'chatted']);
assert.ok(isJob(tasks.find((t) => t.id === 'job')), 'a delegated open task is a job');
assert.ok(!isJob(tasks.find((t) => t.id === 'chatted')), 'a to-do you only opened a conversation about stays a to-do');
// A delegation that finished: handed back to the owner (the board resolves
// `@owner` to the owner's name), session kept, run recorded.
assert.ok(isJob({ status: 'waiting', waiting_on: 'Ada', session: 's', run: { recorded: true } }), 'a run that finished and handed back is still a job');
assert.ok(isJob({ status: 'waiting', waiting_on: 'mecha', session: 's', stalled: true }), 'a stalled run is a job');
assert.ok(!isJob({ status: 'waiting', waiting_on: 'Ada' }), 'waiting on someone, never delegated, is a to-do');
assert.ok(!isJob(tasks.find((t) => t.id === 'ruled')), 'a closed delegation is not a job: it is Done');
assert.ok(!isJob(tasks.find((t) => t.id === 'n')), 'a task never delegated is a to-do');
// Due-date order: soonest first, undated after, ties in board order.
assert.deepEqual(
  byDue([
    { id: 'undated-a' },
    { id: 'dec', due_at: '2026-12-09' },
    { id: 'today', due_at: '2026-12-01T17:00:00' },
    { id: 'undated-b' },
    { id: 'today-2', due_at: '2026-12-01' },
  ]).map((t) => t.id),
  ['today', 'today-2', 'dec', 'undated-a', 'undated-b'],
);
// A dragged order breaks due-date ties and orders the undated.
assert.deepEqual(
  byDue([
    { id: 'u1' }, { id: 'u2', position: 2 }, { id: 'u3', position: 1 },
    { id: 'd1', due_at: '2026-12-02' }, { id: 'd2', due_at: '2026-12-02', position: 1 },
  ]).map((t) => t.id),
  ['d2', 'd1', 'u3', 'u2', 'u1'],
);
assert.deepEqual(
  byAdded([{ id: 'old', created_at: '2026-01-01' }, { id: 'none' }, { id: 'new', created_at: '2026-11-30' }]).map((t) => t.id),
  ['new', 'old', 'none'],
);
// The graph's SQLite spelling and ISO compare as times, not as strings.
assert.deepEqual(
  byAdded([{ id: 'iso-earlier', created_at: '2026-11-30T09:00:00Z' }, { id: 'sqlite-later', created_at: '2026-11-30 10:00:00' }]).map((t) => t.id),
  ['sqlite-later', 'iso-earlier'],
);
assert.deepEqual(
  byMine([{ id: 'a' }, { id: 'b', position: 2 }, { id: 'c', position: 1 }, { id: 'd' }]).map((t) => t.id),
  ['c', 'b', 'a', 'd'],
);
assert.deepEqual(byMine([{ id: 'x', position: 'first' }, { id: 'y' }]).map((t) => t.id), ['x', 'y'], 'a non-number position is unplaced');
{
  // Dragging c to the top of an unplaced list places everyone once…
  const list = [{ id: 'a' }, { id: 'b' }, { id: 'c' }];
  const first = placeMove(list, 'c', 0);
  assert.deepEqual(first.order.map((t) => t.id), ['c', 'a', 'b']);
  assert.deepEqual(first.moves, [{ task: 'c', position: 1 }, { task: 'a', position: 2 }, { task: 'b', position: 3 }]);
  // …and the next drag writes only the stretch that moved.
  const placed = first.order.map((t, i) => ({ ...t, position: i + 1 }));
  const second = placeMove(placed, 'a', 2);
  assert.deepEqual(second.order.map((t) => t.id), ['c', 'b', 'a']);
  assert.deepEqual(second.moves, [{ task: 'b', position: 2 }, { task: 'a', position: 3 }]);
  assert.deepEqual(placeMove(placed, 'nope', 0).moves, [], 'an unknown task moves nothing');
}
assert.deepEqual(
  actionable(tasks).map((t) => t.id),
  tasks.filter(isActionable).map((t) => t.id),
  'the card counts with the same predicate the board filters with',
);

// The workflows view shows workflows only — every section, urgent included
// (overdue work must show during a snooze) — and leaves loose drafts and
// questions to the outbox and the waiting view.
const today = {
  items: [
    { id: 'd1', title: 'mail__mail_reply {…', section: 'urgent', state: 'delivery uncertain', outbox: ['d1'] },
    { id: 'w0', title: 'Send the grades', section: 'urgent', state: 'idle', workflow: true, snoozed_until: '2026-09-29T00:00:00Z' },
    { id: 'w2', title: 'Chase the letters', section: 'waiting', state: 'awaiting_owner', workflow: true },
    { id: 'w3', title: 'Ship the syllabus', section: 'ready', state: 'idle', workflow: true },
    { id: 'q1', title: 'Which paper?', section: 'decisions', state: 'answer needed', questions: ['q1'] },
  ],
  closed: [],
};
assert.deepEqual(
  workflowGroups(today).map((g) => [g.key, g.items.map((i) => i.id)]),
  [['urgent', ['w0']], ['ready', ['w3']], ['waiting', ['w2']]],
);
assert.deepEqual(workflowGroups(null), []);

// A backlog card: a count, or — when the store could not be read — the
// backlog's own reason, never a zero and never a silent dash.
const backlog = {
  queues: [
    { queue: 'outbox drafts', depth: 11, detail: '11 drafted with the trifecta armed' },
    { queue: 'blocked questions', depth: null, detail: 'reading questions: permission denied' },
  ],
};
assert.equal(queueCount(undefined, 'outbox drafts'), undefined);
assert.deepEqual(queueCount(null, 'outbox drafts'), { n: null, why: null });
assert.deepEqual(queueCount(backlog, 'outbox drafts'), { n: 11, why: null });
assert.deepEqual(queueCount(backlog, 'blocked questions'), { n: null, why: 'reading questions: permission denied' });
assert.deepEqual(queueCount(backlog, 'no such queue'), { n: null, why: null });
assert.deepEqual(queueCount({ queues: [{ queue: 'outbox drafts', depth: 0 }] }, 'outbox drafts'), { n: 0, why: null });

assert.equal(healthLine(null), null);
assert.equal(healthLine(undefined), null);
assert.equal(healthLine([]), 'Nothing silently wrong');
assert.equal(healthLine([{ severity: 'broken' }, { severity: 'broken' }, { severity: 'attention' }]), '2 broken, 1 needs a look');
assert.equal(healthLine([{ severity: 'attention' }, { severity: 'attention' }]), '2 need a look');

// Every `tasks/<view>` home links to is a view Tasks has.
const here = path.dirname(fileURLToPath(import.meta.url));
const read = (f) => fs.readFileSync(path.join(here, '..', 'src', 'lib', f), 'utf8');
const board = read('Tasks.svelte');
// The board's default view filters with the very predicate the card counts
// with — imported, not copied, so there is nothing to drift.
assert.match(board, /import \{[^}]*\bisActionable\b[^}]*\} from '\.\/home-view\.js'/, 'Tasks imports the shared predicate');
assert.match(board, /\['actionable', isActionable,/, "the board's default view is filtered by isActionable");
const views = [...board.matchAll(/^\s*\['(\w+)', (?:\(t\) =>|isActionable,)/gm)].map((m) => m[1]);
views.push(board.match(/const WORKFLOWS = '(\w+)'/)[1]);
views.push(board.match(/const JOBS = '(\w+)'/)[1]);
assert.ok(['actionable', 'waiting', 'workflows'].every((v) => views.includes(v)), `Tasks views parsed as ${views}`);
const targets = [...read('Home.svelte').matchAll(/'tasks\/(\w+)'/g)].map((m) => m[1]);
assert.ok(targets.length >= 2, 'home links into at least two board views');
for (const t of targets) assert.ok(views.includes(t), `home links to tasks/${t}, which Tasks does not have (${views})`);

// Narrower than "home stays counts": home does read mail, tasks and today
// in full to reduce each to a number. What this pins is that it does not
// read the three stores whose rows the first redesign listed — the outbox,
// questions and sessions — which home counts from the backlog summary.
const home = read('Home.svelte');
for (const f of ['/api/outbox', '/api/questions', '/api/sessions']) {
  assert.ok(!home.includes(f), `Home.svelte reads ${f} — home shows counts, its tab shows the rows`);
}

assert.ok(home.includes("fromQueue('Drafts', 'drafts'") && home.includes("'outbox drafts': 'drafts'"));
assert.ok(!home.includes('review/outbox'));

// Run the badge against both real readers. The list and summary can
// answer in the opposite order from the one the pages were opened in.
const original = globalThis.fetch;
try {
  assert.equal(get(draftCount), null);
  globalThis.fetch = async () => Response.json(backlog);
  await readSummary();
  assert.equal(get(draftCount), 11);
  let answer;
  globalThis.fetch = () => new Promise((resolve) => { answer = resolve; });
  const old = readSummary();
  globalThis.fetch = async () => Response.json({ pending: [{ tool: 'mail_send' }, { tool: 'bundle_publish' }] });
  await readDrafts();
  answer(Response.json(backlog));
  await old;
  assert.equal(get(draftCount), 2);
  console.log('  ok    the latest draft count wins across Home and the list');

  for (const unreadable of [Response.json({}), new Response('', { status: 503 })]) {
    globalThis.fetch = async () => Response.json({ pending: [] });
    await readDrafts();
    assert.equal(get(draftCount), 0);
    globalThis.fetch = async () => unreadable;
    await refreshDraftCount();
    assert.equal(get(draftCount), null);
  }
  globalThis.fetch = async () => Response.json({ queues: [{ queue: 'outbox drafts', depth: null }] });
  await readSummary();
  assert.equal(get(draftCount), null);
  console.log('  ok    an unreadable store clears the count and an empty one is zero');
} finally {
  globalThis.fetch = original;
}

console.log('home-view: ok');
