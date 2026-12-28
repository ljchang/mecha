import assert from 'node:assert/strict';
import test from 'node:test';
import { askCount, askHeading, retainedAsks, stillAsked, tasksById } from '../src/lib/asks.js';
import { runBadge } from '../src/lib/background.js';
import {
  activityLine, activityView, autopilotView, RECENT, checkSummary, alertsClosedWith, bellTargetTracker, finishedTitle, finishedView, hasMoreUnread, lastOutcome,
  pruneOpenRows, resultLine, runKey, runListUnread, runsOf, scheduleNames, starterLabel,
} from '../src/lib/autopilot.js';
import { pauseSchedules, taskAuto, markResultRead, draftRoute, questionActions, questionState, runActions, scheduleAction, stopTask } from '../src/lib/run-actions.js';
import { bounceFor, featureOf } from '../src/lib/features.js';
import { runVerb } from '../src/lib/keymap.js';
import { background, notifications, questions, jobs } from '../src/demo/fixtures.js';
import { ROUTES } from '../src/demo/index.js';

const feed = (triggers = [], tasks = [], follow = []) => ({
  triggers: { rows: triggers }, tasks: { rows: tasks }, follow_ups: { rows: follow },
});
const bell = (...items) => ({ items, unread: items.filter((i) => !i.read).length });
const at = (n) => new Date(1700000000000 + n).toISOString();
const schedule = (n, conclusion = 'done') => ({
  kind: 'trigger', state: 'done', name: 'sweep', started_at: at(n), finished_at: at(n + 1), conclusion,
});
const alert = (r, read = false) => ({ id: runKey(r), read, conclusion: r.conclusion, question: r.question });
const parked = { ...schedule(5, 'needs-you'), state: 'waiting', question: 'q' };

test('Runs and Schedules remain core with the board off', () => {
  const off = new Map([['tasks', { shown: false, gated: true }]]);
  for (const sub of [null, 'schedules', 'task%3A1']) {
    assert.equal(featureOf('autopilot', sub), null);
    assert.equal(bounceFor(off, 'autopilot', sub), null);
  }
  const body = { ...feed([schedule(1)]), tasks: { error: 'off' } };
  const result = runsOf(body, [{ id: 'outside-window', task: 't' }], bell(), false);
  assert.deepEqual(result.gaps, []);
  assert.equal(result.needs.length, 1);
  assert.equal(result.finished.length, 1);
});

test('the bell identifies the run, including different follow-ups sharing a chat', () => {
  assert.equal(runKey(schedule(2)), 'schedule:sweep:1700000000002');
  assert.equal(runKey({ kind: 'task', run_id: 'second' }), 'task:second');
  const a = { kind: 'follow_up', workflow: 'a', session: 'same', state: 'failed', conclusion: 'failed' };
  const b = { ...a, workflow: 'b' };
  const out = runsOf(feed([], [], [a,b]), [], bell(alert(a, true), alert(b)));
  assert.deepEqual(out.needs.map((r) => r.key), ['follow-up:b']);
  assert.deepEqual(out.finished.map((r) => r.key), ['follow-up:a']);
});

test('the latest task alert wins even if the earlier delegation is still unread', () => {
  const task = { kind: 'task', task: 't', session: 's', state: 'failed', conclusion: 'failed' };
  const old = { id: 'task:old', name: 't', session: 's', source: 'task', conclusion: 'failed', read: false };
  const current = { ...old, id: 'task:new', read: true };
  assert.equal(runsOf(feed([], [task]), [], bell(current, old)).needs.length, 0);
  const out = runsOf(feed([], [task]), [], bell({ ...current, read: false }, old));
  assert.equal(out.needs[0].key, current.id);
  assert.equal(runsOf(feed([], [task]), [], bell({ ...old, session: 'elsewhere' })).needs.length, 0);
});

test('only the five interrupting conclusions with unread alerts need attention', () => {
  for (const end of ['needs-you', 'blocked', 'failed', 'delivery-failed', 'incomplete']) {
    const r = schedule(4, end);
    assert.equal(runsOf(feed([r]), [], bell(alert(r))).needs.length, 1, end);
    assert.equal(runsOf(feed([r]), [], bell(alert(r, true))).needs.length, 0, end);
    assert.equal(runsOf(feed([r]), [], bell()).needs.length, 0, end);
  }
  for (const end of ['done', 'stopped', 'skipped', 'unknown']) {
    const r = schedule(4, end);
    assert.equal(runsOf(feed([r]), [], bell(alert(r))).needs.length, 0);
  }
});

test('unknown and future outcomes cannot pass for done in history or on a schedule', () => {
  for (const end of ['unknown', 'future', 'toString', null]) {
    const r = schedule(2, end);
    const [old] = runsOf(feed([r]), [], bell()).finished;
    assert.match(runBadge(old).word, /unknown/);
    assert.match(resultLine(old), /unknown/);
    assert.match(lastOutcome({ name: 'sweep', last: { at: r.finished_at } }, { rows: [r] }), /unknown/);
    // Outside the feed's window, or with the feed unread, the ledger's word stands.
    assert.equal(lastOutcome({ name: 'sweep', last: { at: at(999), status: 'finished' } }, { rows: [r] }), 'finished');
    assert.equal(lastOutcome({ name: 'sweep', last: { at: at(999), status: 'finished' } }, undefined), 'finished');
    const asks = { ...r, quiet: false, conclusion: 'done' };
    assert.equal(lastOutcome({ name: 'sweep', last: { at: r.finished_at, status: 'nothing to report' } }, { rows: [asks] }), 'nothing to report');
  }
});

test('the open store overrides a read bell, and an answer overrides an unread bell', () => {
  const open = runsOf(feed([parked]), [{ id: 'q' }], bell(alert(parked, true)));
  assert.equal(open.needs.length, 1);
  assert.equal(open.needs[0].questions[0].id, 'q');
  for (const state of ['waiting', 'done']) {
    const closed = runsOf(feed([{ ...parked, state }]), [], bell(alert(parked)));
    assert.equal(closed.needs.length, 0);
    assert.deepEqual(closed.finished[0].questions, []);
    assert.match(resultLine(closed.finished[0]), /closed/);
  }
});

test('a dismissed question stays in history even if its old alert is still on the page', () => {
  const row = { ...parked, state: 'done', question_dismissed: true, detail: 'outside text' };
  const listing = runsOf(feed([row]), [], bell(alert(parked)));
  assert.equal(listing.needs.length, 0);
  assert.equal(resultLine(listing.finished[0]), 'You dismissed the question.');
  assert.equal(runBadge(listing.finished[0]).word, 'question dismissed');
});

test('all questions on the same task stay answerable, even beyond the run window', () => {
  const task = { kind: 'task', task: 't', session: 's', state: 'waiting', question: 'q1' };
  const qs = ['q1', 'q2'].map((id) => ({ id, task: 't', session: 's' }));
  const out = runsOf(feed([], [task]), [...qs, { id: 'older', session: 'elsewhere' }], bell());
  assert.equal(out.needs.length, 2);
  assert.deepEqual(out.needs[0].questions, qs);
  assert.equal(out.needs[1].key, 'question:older');
  assert.equal(out.needs.flatMap(row => row.questions).length, 3);
});

test('a missing, unreadable or truncated source is named and never an all-clear', () => {
  assert.deepEqual(runsOf(feed(), [], bell()).gaps, []);
  assert.match(runsOf({ ...feed(), results_error: true }, [], bell()).gaps.join(' '), /unread status/i);
  for (const [key, name] of [['triggers', 'Schedules'], ['tasks', 'Tasks'], ['follow_ups', 'Follow-ups']]) {
    for (const section of [undefined, { error: 'disk' }, { rows: [], unreadable: 1 }, { rows: [], truncated: true }]) {
      const out = runsOf({ ...feed(), [key]: section }, [], bell());
      assert.ok(out.gaps.some((s) => s.includes(name)));
      assert.match(activityLine({ ...out, checks: [] }, null, 0).text, /could not be read/);
    }
  }
  for (const listing of [null, { error: 'log' }, { ...bell(), unreadable: 1 }, { ...bell(), unread: 4 }]) {
    assert.ok(runsOf(feed(), [], listing).gaps.length);
  }
  assert.ok(runsOf(feed(), null, bell()).gaps.length);
  const partial = runsOf({ ...feed([parked]), tasks: { error: 'disk' } }, [{ id: 'q' }], bell());
  assert.equal(partial.needs.length, 1);
});

test('Tasks asks for a longer list when unread alerts fall off the page, even in quiet hours', () => {
  const items = [{ id: 'a', read: false, held: true }, { id: 'b', read: true }];
  assert.equal(hasMoreUnread(null), false);
  assert.equal(hasMoreUnread({ items, unread: 2 }), true);
  assert.equal(hasMoreUnread({ items, unread: 0, waiting: 1 }), false);
  const quiet = { items, unread: 0, waiting: 2 };
  assert.equal(hasMoreUnread(quiet), true);
  assert.match(runsOf(feed(), [], quiet).gaps.join(' '), /Only some notifications/);
});

test('an unread failure outside the run window cannot give an all-clear', () => {
  const past = alert(schedule(1, 'failed'));
  const missing = runsOf(feed(), [], bell(past));
  assert.ok(activityLine({ ...missing, checks: [] }, null, 0).warning);
  assert.match(activityLine({ ...missing, checks: [] }, null, 0).text, /1 unread alert in the bell/);
  // Every store answered, so nothing may claim a read failed.
  assert.deepEqual(missing.gaps, []);
  const open = { items: [{ source: 'draft', id: 'd', session: 's', task: 't' }], gaps: [] };
  const staged = { id: 'n', source: 'task', name: 't', session: 's', staged: true, read: false, conclusion: 'needs-you' };
  assert.deepEqual(autopilotView(feed(), { items: [], gaps: [] }, bell(staged), true).strays, ['n']);
  assert.deepEqual(autopilotView(feed(), open, bell(staged), true).strays, []);
  assert.deepEqual(runsOf(feed(), [], bell(alert(parked))).gaps, []);
  assert.deepEqual(runsOf(feed(), [], bell({ ...past, read: true })).gaps, []);
});

test('a task that waits for an event is not an ask, a live run or a gap', () => {
  const row = { kind: 'task', task: 'labels', name: 'labels', state: 'waiting', conclusion: 'waiting', session: 's', started_at: '2026-12-01T10:00:00Z' };
  const out = runsOf({ triggers: { rows: [] }, tasks: { rows: [row] }, follow_ups: { rows: [] } }, [], { items: [], unread: 0, waiting: 0 });
  assert.equal(out.waits.length, 1);
  assert.equal(out.needs.length + out.running.length + out.finished.length, 0);
  assert.ok(!out.gaps.some((gap) => gap.includes('waiting run')));
  assert.match(resultLine(out.waits[0]), /wait for something/);
});

test('each section sorts newest first, including two running rows with starts', () => {
  // Another schedule's name: a marker a moment after a ledger row of the same
  // schedule is that run, and is dropped.
  const live = (n) => ({ ...schedule(n), name: 'brief', state: 'running', finished_at: null });
  const alerts = [schedule(3, 'blocked'), schedule(9, 'failed')];
  const out = runsOf(feed([schedule(1), live(2), ...alerts, live(5), schedule(4)]), [], bell(...alerts.map((r) => alert(r))));
  assert.deepEqual(out.needs.map((r) => r.started_at), [at(9), at(3)]);
  assert.deepEqual(out.running.map((r) => r.started_at), [at(5), at(2)]);
  assert.deepEqual(out.finished.map((r) => r.started_at), [at(4), at(1)]);
  const row = out.running[0];
  const line = (tool, more = 0) => resultLine({ ...row, live: { turn: 14, tool, more } });
  assert.equal(line('fs_read'), 'turn 14 · reading a file');
  assert.equal(line('web_search', 1), 'turn 14 · searching the web and 1 more');
  assert.equal(line(null), 'turn 14 · thinking');
  for (const [name, words] of [
    ['mail__mail_get_thread', 'reading mail'], ['mail__mail_reply', 'drafting mail'],
    ['mail__calendar_list_events', 'reading the calendar'], ['mail__calendar_hold', 'changing the calendar'],
    ['kg_task_list', 'reading tasks'], ['kg_search', 'searching notes'], ['docs__docs_read', 'reading a document'],
    ['files__fs_read', 'reading a file'], ['code', 'running code'],
  ]) assert.equal(line(name), 'turn 14 · ' + words);
  for (const name of ['lamp_tool', 'constructor', '__proto__']) {
    assert.equal(line(name), 'turn 14 · using a tool');
  }
  assert.equal(resultLine({ ...row, turns: 4, current_tool: 'lamp_tool' }), 'In progress');
});

test('a waiting run with no question recorded stays in Needs you, and says so', () => {
  const out = runsOf(feed([{ ...schedule(5, 'needs-you'), state: 'waiting' }]), [], bell());
  assert.equal(out.needs.length, 1);
  assert.equal(out.finished.length, 0);
  assert.ok(out.gaps.some((g) => g.includes('no question')));
});

test('a run that needs you with no question on its row does not claim a draft is waiting', () => {
  const r = { ...schedule(1, 'needs-you'), questions: [] };
  assert.match(resultLine(r), /question or staged a draft/);
  assert.doesNotMatch(resultLine(r), /Check Drafts/);
});

test('a waiting run stays in Needs you when the question store cannot be read', () => {
  const out = runsOf(feed([parked]), null, bell());
  assert.equal(out.needs.length, 1);
  assert.equal(out.finished.length, 0);
  assert.ok(out.gaps.some((g) => g.includes('Questions')));
});

test('a scheduled run seen as both a marker and a ledger row is one card, and its next run is another', () => {
  const ended = schedule(1000);
  const marker = { kind: 'trigger', state: 'running', name: 'sweep', started_at: at(1001) };
  const one = runsOf(feed([marker, ended]), [], bell());
  assert.equal(one.running.length, 0);
  assert.equal(one.finished.length, 1);
  const next = { ...marker, started_at: at(60_000) };
  const two = runsOf(feed([next, ended]), [], bell());
  assert.equal(two.running.length, 1);
  const other = runsOf(feed([{ ...marker, name: 'brief' }, ended]), [], bell());
  assert.equal(other.running.length, 1);
});

test('a folded run shows a task name but keeps proposal text and the answer inside', () => {
  for (const kind of ['task', 'follow_up']) {
    const r = { kind, workflow: 'demo-42', task: 't', state: 'done', conclusion: 'done', questions: [],
      name: 'Book the room', summary: 'outside', detail: 'outside', answer: 'outside' };
    assert.equal(finishedTitle(r), kind === 'task' ? 'Book the room' : 'Follow-up 42');
    assert.doesNotMatch(finishedTitle(r) + resultLine(r), /outside/);
    assert.match(finishedTitle({ ...r, name: '  ' }), kind === 'task' ? /^Task t$/ : /^Follow-up 42$/);
  }
});

test('the demo joins all three kinds to the bell, open questions, and schedules', () => {
  const out = runsOf(background(), questions.items, notifications());
  assert.equal(out.needs.length, notifications().unread);
  assert.equal(new Set(out.running.map((r) => r.kind)).size, 3);
  assert.ok(out.finished.length > 5);
  assert.equal(lastOutcome(jobs().jobs[0], background().triggers), 'needs you');
});

test('reading one demo alert moves its card to Finished under the same key', () => {
  const route = (method, path) => ROUTES.find(([verb, re]) => verb === method && re.test(path))[2];
  const listing = route('GET', '/api/notifications')();
  const before = runsOf(background(), questions.items, listing);
  const { key } = before.needs.find((r) => r.conclusion === 'blocked');
  const read = route('POST', '/api/notifications/read')(null, [], { body: JSON.stringify({ id: key }) });
  const after = runsOf(background(), questions.items, read);
  assert.equal(after.needs.length, before.needs.length - 1);
  assert.ok(after.finished.some((r) => r.key === key));
});

test('a failed poll and recovery cannot repeat a bell tap and clear the owner’s filters', () => {
  const newTarget = bellTargetTracker();
  const first = encodeURIComponent(runKey(schedule(1)));
  const next = encodeURIComponent(runKey(schedule(2)));
  assert.equal(newTarget(first, undefined), false); // Still loading.
  assert.equal(newTarget(first, 'Finished'), true);
  assert.equal(newTarget(first, undefined), false); // Failed poll.
  assert.equal(newTarget(first, 'Finished'), false);
  assert.equal(newTarget(next, 'Finished'), true); // Same section, different run.
  assert.equal(newTarget(next, 'Needs you'), false);
  assert.equal(newTarget(null, null), false);
  assert.equal(newTarget(next, 'Finished'), true); // Left the target and returned.
});

test('keys leave answer fields and focused buttons alone', () => {
  assert.equal(runVerb({ key: 'j' }), 'next');
  assert.equal(runVerb({ key: 'Enter', repeat: true }), null);
  assert.equal(runVerb({ key: 'Enter', target: { closest: () => true } }), null);
  assert.equal(runVerb({ key: 'ArrowUp', target: { closest: () => true } }), null);
});

test('shared actions post once, keep the answer through startup and retry after six polls', async (t) => {
  const calls = [];
  const state = questionState();
  const errors = [];
  const q = { id: 'q' };
  const actions = questionActions(state, {
    load: () => actions.reconcile([q]), watch: () => {}, report: (e) => errors.push(e),
  });
  let reply = { detached: true };
  t.mock.method(globalThis, 'fetch', async (path, init) => {
    assert.equal(init.method, 'POST');
    assert.equal(init.headers.get('X-Mecha-Request'), '1');
    calls.push([path, JSON.parse(init.body)]);
    return Response.json(reply);
  });
  state.answers.q = '  separate file ';
  await Promise.all([actions.answer(q), actions.answer(q)]);
  actions.dismiss(q);
  assert.deepEqual(state.dismissing, {});
  for (let i = 0; i < 5; i++) actions.reconcile([q]);
  assert.equal(state.resuming.q, 6);
  assert.deepEqual(calls, [['/api/questions/answer', { question: 'q', answer: 'separate file' }]]);
  actions.reconcile([q]);
  assert.match(errors.at(-1), /did not start/);
  assert.equal(state.answers.q.trim(), 'separate file');
  await actions.answer(q);
  actions.reconcile([]);
  assert.equal(state.answers.q, undefined);
  reply = { resumed: 'chat', session: 's', key: 'wrong' };
  await actions.answer(q, 'Next week');
  assert.equal(state.continued[0].session, 's');
  assert.deepEqual(state.resuming, {});
  actions.dismiss(q);
  actions.flush();
  await stopTask('t');
  await scheduleAction({ name: 'brief' }, 'stop');
  await scheduleAction({ name: 'brief', version: 'v' }, 'run');
  assert.deepEqual(calls.slice(-4), [
    ['/api/questions/dismiss', { question: 'q' }],
    ['/api/tasks/stop', { task: 't' }],
    ['/api/jobs/stop', { name: 'brief' }],
    ['/api/jobs/run', { name: 'brief', version: 'v' }],
  ]);
});

test('Dismiss holds only that question, preserves typed words on Undo and commits once', async (t) => {
  const calls = [];
  t.mock.timers.enable({ apis: ['setTimeout'] });
  t.mock.method(globalThis, 'fetch', async (path, init) => {
    calls.push([path, JSON.parse(init.body), init.keepalive]);
    return Response.json({ ok: true });
  });
  const state = questionState();
  const actions = questionActions(state, { load() {}, report() {} });
  const q = { id: 'q' };
  state.answers.q = 'file';
  actions.dismiss(q);
  await actions.answer(q);
  t.mock.timers.tick(4999);
  assert.equal(actions.undo(q.id), true);
  t.mock.timers.tick(1);
  assert.deepEqual(calls, []);
  assert.equal(state.answers.q, 'file');
  actions.dismiss(q);
  actions.dismiss(q);
  t.mock.timers.tick(5000);
  actions.flush();
  assert.deepEqual(calls, [['/api/questions/dismiss', { question: 'q' }, false]]);
});

test('only a pending draft belonging to the selected run opens directly', async (t) => {
  const drafts = [{ id: 'old', status: 'released' }, { id: 'd', status: 'pending' }];
  t.mock.method(globalThis, 'fetch', async (path) => Response.json({
    '/api/results?schedule_run=s': { cards: [{ kind: 'trigger', session: 's', drafts }] },
    '/api/results?schedule_run=other': { cards: [] },
    '/api/today': { items: [{ workflow: true, session_id: 's', task_id: 't', outbox: ['d'] }] },
    '/api/outbox': { pending: drafts.slice(1) },
  }[path]));
  assert.equal(await draftRoute({ kind: 'trigger', session: 's' }), 'drafts/d');
  assert.equal(await draftRoute({ kind: 'trigger', session: 'other' }), 'drafts');
  assert.equal(await draftRoute({ kind: 'task', session: 's', task: 't' }), 'drafts/d');
});

test('cards and rows share read marks, action feedback and one in-flight request per run', async (t) => {
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (path, init) => {
    calls.push([path, JSON.parse(init.body)]);
    return Response.json({});
  });
  const feedback = {};
  const { seen, act } = runActions(feedback, {
    markRead: id => calls.push(['bell', id]), reload: () => calls.push('reload'),
    navigate: () => assert.fail('no waiting draft'),
  });
  const row = { ...schedule(1), key: 'one', notice: { id: 'alert', read: false }, result: { id: 'answer', unread: true } };
  await seen(row);
  await Promise.all([act(row, 'run'), act(row, 'run')]);
  assert.deepEqual(calls, [
    ['bell', 'alert'], ['/api/results/read', { id: 'answer' }], 'reload',
    ['/api/jobs/run', { name: 'sweep' }], ['bell', 'alert'], 'reload',
  ]);
  await act({ kind: 'task', task: 'box', key: 'two' }, 'stop');
  assert.deepEqual(calls.slice(-2), [['/api/tasks/stop', { task: 'box' }], 'reload']);
  await act({ key: 'three' }, 'drafts');
  assert.match(feedback.one.note, /another run/);
  assert.equal(feedback.one.requested, 'run');
  assert.match(feedback.two.note, /stop/);
  assert.equal(feedback.two.requested, 'stop');
  assert.match(feedback.three.note, /No draft/);
});

test('a schedules section that answered an error is said, as a failed fetch is', () => {
  assert.equal(runListUnread(null), false);
  assert.equal(runListUnread({}), true);
  assert.equal(runListUnread({ triggers: { error: 'the ledger could not be read' } }), true);
  assert.equal(runListUnread({ triggers: { unavailable: 'off' } }), true);
  assert.equal(runListUnread({ triggers: { rows: [] } }), false);
});

test('a quiet run stays in Finished with a fixed line and a chat', () => {
  const row = { ...schedule(2), session: 'chat', quiet: true, summary: 'untrusted', result: { unread: false } };
  const { finished, needs, running } = runsOf(feed([row]), [], bell());
  assert.equal(needs.length, 0);
  assert.equal(running.length, 0);
  assert.equal(finished.length, 1);
  assert.equal(finished[0].session, 'chat');
  assert.equal(resultLine(finished[0]), 'nothing to report');
  assert.equal(lastOutcome({ name: row.name, last: { session: 'chat' } }, { rows: [row] }), 'nothing to report');
});

test('Schedules reads all three choices and changes just the requested kind', async (t) => {
  t.mock.method(globalThis, 'fetch', async (path, init) => {
    assert.equal(path, '/api/tasks/auto');
    const route = ROUTES.find(([verb, re]) => verb === (init?.method || 'GET') && re.test(path));
    return Response.json(route[2](null, [], init));
  });
  const off = { 'look-up': null, 'reach-someone': null, 'assemble-and-draft': null };
  assert.deepEqual(await taskAuto(), off);
  for (const shape of Object.keys(off)) {
    const saved = await taskAuto({ shape, on: true });
    assert.ok(Date.parse(saved[shape]));
    assert.deepEqual(await taskAuto(), { ...off, [shape]: saved[shape] });
    assert.deepEqual(await taskAuto({ shape, on: false }), off);
  }
});

test('Pause all and Resume send an explicit state and keep the schedules', async (t) => {
  const route = (verb, path) => ROUTES.find(([method, pattern]) => method === verb && pattern.test(path))[2];
  const schedules = () => route('GET', '/api/jobs')().jobs;
  t.mock.method(globalThis, 'fetch', async (path, init) => {
    assert.equal(path, '/api/autopilot/pause');
    return Response.json(route('POST', path)(null, [], init));
  });
  const before = schedules();
  await pauseSchedules(true);
  assert.ok(route('GET', '/api/background')().pause.since);
  assert.equal(schedules()[0].next, null);
  assert.equal(schedules()[0].enabled, true);
  await pauseSchedules(false);
  assert.equal(route('GET', '/api/background')().pause, null);
  assert.deepEqual(schedules(), before);
});

test('a pending retry gives the local time on the card', () => {
  const retry_at = at(300000);
  const r = { ...schedule(0, 'failed'), state: 'failed', retry_at };
  const { finished } = runsOf(feed([r]), [], bell(), false);
  const time = new Date(retry_at).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
  assert.equal(resultLine(finished[0]), `No model reply. Trying again at ${time}.`);
});

test('reading a follow-up names its workflow even in a shared chat', async (t) => {
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (path, init) => {
    calls.push([path, JSON.parse(init.body)]);
    return Response.json({ ok: true });
  });
  await markResultRead('followup:w');
  assert.deepEqual(calls, [['/api/results/read', { id: 'followup:w' }]]);
});

test('reading the demo result clears earlier runs of its schedule too', () => {
  const call = (method, path, body) => {
    const url = new URL(path, 'https://demo.invalid');
    const [, , handler] = ROUTES.find(([verb, re]) => verb === method && re.test(url.pathname));
    return handler(url, [], { body: JSON.stringify(body) });
  };
  const [card] = call('GET', '/api/results').cards;
  const result = (id) => call('GET', '/api/background').triggers.rows.find((r) => r.result?.id === id).result;
  assert.equal(result(card.earlier[0]).unread, true);
  call('POST', '/api/results/read', { id: card.id });
  assert.deepEqual(result(card.id), { id: card.id, unread: false });
  assert.equal(result(card.earlier[0]).unread, false);
  assert.equal(call('GET', '/api/results?count=1').count, 0);
});

test('closing a question never marks read an alert that also carries a staged draft', () => {
  const notices = { items: [
    { id: 'draft', question: 'q1', read: false, staged: true },
    { id: 'ask', question: 'q1', read: false },
    { id: 'seen', question: 'q1', read: true },
    { id: 'other', question: 'q2', read: false },
  ] };
  assert.deepEqual(alertsClosedWith(notices, 'q1'), ['ask']);
  assert.deepEqual(alertsClosedWith({ items: [notices.items[0]] }, 'q1'), []);
  assert.deepEqual(alertsClosedWith(undefined, 'q1'), []);
});

const finished = (...rows) => runsOf(feed(rows), [], bell()).finished;
const stamp = n => new Date(Date.parse('2026-12-24T00:00:00Z') + n * 60000).toISOString();
const attempt = (name, n, conclusion = 'done', extra = {}) => ({
  kind: 'trigger', state: 'done', started_at: stamp(n), finished_at: stamp(n + 1), name, conclusion, ...extra,
});

test('only the same trigger folds, across intervening names, sessions and manual starts', () => {
  const tasks = ['a', 'b'].map(task => ({ kind: 'task', name: 'lamps', task, state: 'done', conclusion: 'done' }));
  const follow = ['a', 'b'].map(workflow => ({ kind: 'follow_up', name: 'lamps', workflow, state: 'done', conclusion: 'done' }));
  const rows = runsOf(feed([
    attempt('lamps', 1, 'done', { session: 'a', started_by: 'schedule' }),
    attempt('crates', 2), attempt('lamps', 3, 'done', { session: 'b', started_by: 'owner' }),
  ], tasks, follow), [], bell()).finished;
  const { groups } = finishedView(rows.reverse(), { expanded: true });
  assert.equal(groups.length, 6);
  assert.deepEqual(groups[0].rows.map(r => r.session), ['b', 'a']);
  assert.deepEqual(groups.slice(1).map(g => g.rows.length), [1, 1, 1, 1, 1]);
  assert.deepEqual(scheduleNames(rows), ['crates', 'lamps']);
});

test('a later success cannot hide the worst unread outcome, even after the bell was read', () => {
  const latest = attempt('lamps', 5);
  const early = attempt('lamps', 3, 'incomplete');
  const failed = attempt('lamps', 1, 'failed', { result: { unread: true } });
  const rows = runsOf(feed([latest, early, failed]), [], bell(alert(failed, true))).finished;
  const group = finishedView(rows).groups[0];
  assert.equal(group.rows[0].key, runKey(latest));
  assert.equal(group.worst.key, runKey(failed));
  const read = { ...failed, result: { unread: false } };
  assert.equal(finishedView(finished(latest, early, read)).groups[0].worst.key, runKey(early));
  const dismissed = { ...early, question_dismissed: true };
  assert.equal(finishedView(finished(latest, dismissed, read)).groups[0].worst, null);
});

test('problems come first, then newest in each tier, without promoting dismissed questions', () => {
  const rows = finished(attempt('crates', 9), attempt('lamps', 2, 'failed'),
    attempt('gaskets', 5, 'incomplete'), attempt('boxes', 8, 'needs-you', { question_dismissed: true }),
    attempt('sockets', 1, 'delivery-failed'), attempt('sockets', 7));
  const { groups } = finishedView(rows);
  assert.deepEqual(groups.map(g => g.rows[0].name), ['sockets', 'gaskets', 'lamps', 'crates', 'boxes']);
  assert.equal(rows[0].name, 'crates');
});

test('outcome, schedule and trimmed name search intersect before grouping', () => {
  const rows = finished(...['failed', 'incomplete', 'blocked', 'delivery-failed', 'needs-you', 'done', 'unknown', 'stopped']
    .map((end, i) => attempt('lamps', i, end)), attempt('lamps-west', 10, 'failed'));
  const { groups, count } = finishedView(rows, { outcome: 'Problems', schedule: 'lamps', query: '  LAmP ' });
  assert.equal(count, 6);
  assert.equal(groups.length, 1);
  assert.deepEqual(groups[0].rows.map(r => r.conclusion), ['unknown', 'needs-you', 'delivery-failed', 'blocked', 'incomplete', 'failed']);
  assert.equal(finishedView(rows, { outcome: 'Done' }).count, 1);
  assert.equal(finishedView(rows, { schedule: 'lamps', query: 'west' }).count, 0);
});

test('name search and schedule options never read follow-up words, mail titles or run prose', () => {
  const task = { kind: 'task', task: 't', name: 'Sort crates', state: 'done', conclusion: 'done' };
  const follow = { kind: 'follow_up', workflow: 'w-42', state: 'done', conclusion: 'done' };
  const mail = { ...task, task: 'm', name: 'Mail from gaskets@example.com on 2026-12-24' };
  const rows = runsOf(feed([attempt('lamps', 1)], [task, mail], [follow]), [], bell()).finished;
  for (const row of rows) {
    const fields = ['mail_title', 'answer', 'summary', 'detail', 'expectation'];
    if (row.kind === 'follow_up') fields.push('name');
    for (const field of fields) Object.defineProperty(row, field, { get() { assert.fail(field); } });
  }
  assert.deepEqual(scheduleNames(rows), ['lamps']);
  assert.equal(finishedView(rows, { query: 'CRATES' }).count, 1);
  assert.equal(finishedView(rows, { query: 'Follow-up' }).count, 0);
  assert.equal(finishedView(rows, { query: '42' }).count, 0);
  assert.equal(finishedView(rows, { query: 'gaskets' }).count, 0);
  assert.equal(finishedTitle(rows.find(r => r.task === 'm')), mail.name);
  assert.equal(finishedTitle(rows.find(r => r.kind === 'follow_up')), 'Follow-up 42');
});

test('RECENT limits groups, older counts their hidden runs, and filters show every match', () => {
  const rows = finished(...Array.from({ length: RECENT + 2 }, (_, i) => attempt('lamp-' + i, i)),
    attempt('lamp-1', 20), attempt('lamp-1', 21), attempt('lamp-0', -1), attempt('lamp-0', -2));
  const first = finishedView(rows, { query: '  ' });
  assert.equal(first.groups.length, RECENT);
  assert.equal(first.groups[0].rows.length, 3);
  assert.equal(first.count, rows.length);
  assert.equal(first.older, 4);
  const all = finishedView(rows, { expanded: true });
  assert.deepEqual(all.groups.slice(RECENT).map(g => g.rows.length), [1, 3]);
  assert.equal(all.older, first.older);
  for (const filter of [{ query: 'lamp' }, { outcome: 'Done' }]) {
    const view = finishedView(rows, filter);
    assert.equal(view.groups.length, RECENT + 2);
    assert.equal(view.older, 0);
  }
});

test('open groups and attempts expire only when they leave the unfiltered feed', () => {
  const rows = finished(attempt('boxes', 1), attempt('boxes', 2), attempt('lights', 3));
  const [lights, boxes] = finishedView(rows).groups;
  const open = new Set([lights.key, boxes.key, boxes.rows[1].key]);
  pruneOpenRows(open, rows);
  assert.equal(open.size, 3);
  pruneOpenRows(open, [boxes.rows[0]]);
  assert.deepEqual([...open], [boxes.key]);
  pruneOpenRows(open, rows);
  assert.deepEqual([...open], [boxes.key]);
});

test('starter chips use closed labels and the demo includes grouped history beyond RECENT', () => {
  assert.deepEqual(['owner', 'schedule', 'manager', 'follow-up', 'toString'].map(starterLabel),
    ['manual', 'scheduled', 'started by mecha', 'follow-up', 'starter unknown']);
  const get = path => ROUTES.find(([verb, re]) => verb === 'GET' && re.test(path))[2]();
  const rows = runsOf(get('/api/background'), questions.items, notifications()).finished;
  const view = finishedView(rows);
  assert.ok(view.older > 0);
  const lamps = view.groups.find(g => g.rows[0].name === 'lamps');
  assert.equal(lamps.rows.length, 3);
  assert.equal(lamps.rows[0].started_by, 'owner');
  assert.ok(lamps.rows[0].taint.untrusted);
});

test('a checking slot stays in Running with its own wording', () => {
  const row = { ...schedule(1), state: 'running', checking: true, finished_at: null };
  const { running } = runsOf(feed([row]), [], bell(), false);
  assert.equal(runBadge(running[0]).word, 'checking');
  assert.equal(resultLine(running[0]), 'Checking for a change');
});

test('a check span describes silence separately from the last run', () => {
  const job = { timezone: 'UTC', unchanged: { count: 14, since: '10:00', last: '11:05' }, last: { status: 'failed' } };
  assert.equal(checkSummary(job, (at, tz) => at + ' ' + tz), 'Checked 14 times since 10:00 UTC, last at 11:05 UTC, nothing changed.');
  assert.equal(lastOutcome(job, null), 'failed');
});


test('Needs you counts each open record once and keeps failures separate', () => {
  const q = { id: 'q', task: 'a', question: 'Untrusted words' };
  const failed = { ...schedule(2, 'failed'), state: 'failed', summary: 'Private summary' };
  const draft = { ...schedule(3, 'needs-you'), session: 'fog' };
  const notices = bell(alert(parked), alert(failed), alert(draft));
  const body = feed([parked, failed, draft]);
  const items = [
    { source: 'question', id: 'q', task: 'a', name: 'Same', question: q },
    { source: 'job', id: 'q', task: 'a', name: 'Same' },
    { source: 'browse', id: 'q', task: 'b', name: 'Same' },
    { source: 'draft', id: 'q', session: 'fog', schedule: draft.name },
  ];
  const list = { items, gaps: [] };
  const view = autopilotView(body, list, notices);
  assert.equal(askCount(list), 4);
  assert.equal(view.waits[0].key, runKey(parked));
  assert.equal(view.checks[0].key, runKey(failed));
  assert.equal(view.targets.get(runKey(parked)), 'question:q');
  assert.equal(view.targets.get(runKey(draft)), 'draft:q');
  const closed = autopilotView(body, { items: [], gaps: [] }, notices);
  assert.equal(closed.checks.length, 1);
  assert.equal(closed.targets.size, 0);
});

test('a partial list never says nothing waits', () => {
  const view = autopilotView(feed(), { items: [], gaps: ['drafts'] }, bell());
  assert.match(view.gaps.join(' '), /drafts/);
  assert.ok(view.gaps.length);
  assert.equal(activityLine(view, null, 0).warning, true);
});

test('a failed follow-up keeps model words out of Needs you headings and counts', () => {
  const row = { kind: 'follow_up', workflow: 'wake-3', name: 'Private words',
    state: 'failed', conclusion: 'failed', mail_title: 'Private subject' };
  const view = autopilotView(feed([], [], [row]), { items: [], gaps: [] }, bell(alert(row)));
  assert.equal(view.checks.length, 1);
  assert.doesNotMatch(finishedTitle(view.checks[0]), /Private/);
  assert.equal(view.targets.size, 0);
});

test('Activity splits a schedule at local midnight and filters all sections', () => {
  const now = new Date(2026, 11, 25, 12).getTime();
  const today = { ...attempt('tiles', 1), finished_at: new Date(now).toISOString() };
  const yesterday = { ...attempt('tiles', 2), finished_at: new Date(now - 86400000).toISOString() };
  const live = { ...attempt('lamps', 3), state: 'running' };
  const body = feed([today, yesterday, live]);
  const runs = autopilotView(body, { items: [], gaps: [] }, bell());
  assert.deepEqual(activityView(runs, {}, now).days.map(d => d.label), ['Today', 'Yesterday']);
  assert.equal(activityView(runs, { schedule: 'tiles' }, now).running.length, 0);
  assert.equal(activityView(runs, { outcome: 'Problems' }, now).count, 0);
  assert.match(activityLine(runs, null, now).text, /1 running/);
  assert.match(activityLine({ ...runs, running: [] }, null, now).text, /1 finished/);
  assert.match(activityLine({ ...runs, checks: [{ name: 'private' }] }, {}, now).text, /paused.*1 problem/i);
  assert.doesNotMatch(activityLine({ ...runs, checks: [{ name: 'private' }] }, {}, now).text, /private/);
  assert.match(activityLine(autopilotView({}, { items: [], gaps: [] }, bell()), null, now).text, /could not be read/);
});

test('live and past schedule runs use the active project name on each read', () => {
  const live = { ...schedule(10000), state: 'running', project_id: 'p1' };
  const past = { ...schedule(1), project_id: 'p1' };
  const names = projects => {
    const runs = autopilotView(feed([live, past]), { items: [], gaps: [] }, bell(), true, projects);
    return [...runs.running, ...runs.finished].map(row => row.project);
  };
  const project = { node_id: 'p1', status: 'active', name: 'Kites' };
  assert.deepEqual(names([project]), ['Kites', 'Kites']);
  assert.deepEqual(names([{ ...project, name: 'Sails' }]), ['Sails', 'Sails']);
  assert.deepEqual(names([{ ...project, status: 'archived' }, { ...project, node_id: 'sweep' }]), [undefined, undefined]);
  assert.deepEqual(names(null), [undefined, undefined]);
});

test('a read bell item still targets the open draft, and only ids carry projects', () => {
  const row = { ...schedule(10, 'needs-you'), session: 's' };
  const draft = { source: 'draft', id: 'd', schedule: row.name, session: 's' };
  const list = { items: [draft], gaps: [] };
  assert.equal(autopilotView(feed([row]), list, bell(alert(row, true))).targets.get(runKey(row)), 'draft:d');
  assert.equal(askCount(list), 1);
  assert.equal(askCount({ ...list, gaps: ['questions'] }), null);
  assert.equal(askCount(null), null);
  const byId = tasksById([{ id: 't', name: 'Same', project: 'Glaze' }]);
  assert.equal(byId.get('t').project, 'Glaze');
  assert.equal(byId.get('Same'), undefined);
  assert.equal(askHeading({ ...draft, task: 't' }, byId).subtitle, 'Draft to release · sweep · Glaze');
  assert.doesNotMatch(askHeading({ question: { question: 'outside words', tainted: true } }, byId).title, /outside words/);
  assert.equal(askHeading({ ...draft, schedule: 'morning', blocks: 'overdue' }, new Map()).subtitle.includes('Overdue'), true);
  const asked = { source: 'question', schedule: 'morning', question: { question: 'Which week?', tainted: false } };
  assert.equal(askHeading(asked, new Map()).subtitle, 'Question · morning');
});

test('the demo has a real plan, a draft and a live task with a project', () => {
  const get = path => ROUTES.find(([verb, re]) => verb === 'GET' && re.test(path))[2](new URL(path, 'https://demo.invalid'));
  const asks = get('/api/asks').items;
  assert.ok(asks.some(a => a.question?.plan?.steps?.length));
  assert.ok(asks.some(a => a.source === 'draft'));
  const tasks = get('/api/tasks').items;
  assert.ok(get('/api/background').tasks.rows.some(r => r.state === 'running' && tasks.some(t => t.id === r.task && t.project_listed)));
});

test('an ask can outlive the run window, including a staged task draft with the board off', () => {
  const notice = { id: 'task:a', source: 'task', name: 't', session: 's', staged: true, read: true };
  const draft = { source: 'draft', id: 'd', session: 's', task: 't' };
  const unrelated = { ...draft, id: 'other', task: 'different' };
  const list = { items: [unrelated, draft], gaps: [] };
  const view = autopilotView(feed(), list, bell(notice), false);
  assert.equal(view.targets.get(notice.id), 'draft:d');
  assert.equal(autopilotView(feed(), { ...list, items: [unrelated] }, bell(notice), false).targets.size, 0);
});

test('an editor opened during a partial read survives the next gap until a complete read closes it', () => {
  const a = { source: 'question', id: 'lantern' };
  const b = { source: 'draft', id: 'lantern' };
  assert.equal(stillAsked(null, a), true);
  assert.equal(stillAsked({ items: [b], gaps: ['questions'] }, a), true);
  assert.equal(stillAsked({ items: [b], gaps: [] }, a), false);
  assert.equal(stillAsked({ items: [{ ...a }], gaps: [] }, a), true);
  const open = new Set(['question:lantern']);
  const held = retainedAsks([], { items: [a, b], gaps: ['proposals'] }, open);
  assert.deepEqual(held, [a]);
  assert.deepEqual(retainedAsks(held, null, open), [a]);
  assert.deepEqual(retainedAsks(held, { items: [b], gaps: ['questions'] }, open), [a]);
  assert.deepEqual(retainedAsks(held, { items: [b], gaps: [] }, open), []);
});

test('showing more of one day leaves the other days folded', () => {
  const at = (day, n) => ({ key: `${day}-${n}`, kind: 'trigger', name: `job ${n}`, state: 'done', questions: [], finished_at: new Date(2026, 8, day, 9, n).toISOString() });
  const finished = [3, 4].flatMap(day => Array.from({ length: RECENT + 2 }, (_, n) => at(day, n)));
  const runs = { checks: [], running: [], waits: [], finished };
  const now = new Date(2026, 8, 4, 12).getTime();
  const open = activityView(runs, { expanded: new Set([new Date(2026, 8, 3).getTime()]) }, now).days;
  assert.deepEqual(open.map(d => d.groups.length), [RECENT, RECENT + 2]);
});

test('a run stopped on a question takes its place by time among the waits', () => {
  const asked = { kind: 'task', task: 't', session: 's', state: 'waiting', question: 'q', started_at: '2026-09-04T09:00:00Z' };
  const older = { kind: 'task', task: 'u', session: 'z', state: 'waiting', conclusion: 'waiting', started_at: '2026-09-01T09:00:00Z' };
  const list = { items: [{ source: 'question', id: 'q', task: 't', question: { id: 'q', task: 't', session: 's', asked_at: asked.started_at } }], gaps: [] };
  const view = autopilotView(feed([], [older, asked]), list, bell(), true);
  assert.deepEqual(view.waits.map(r => r.task), ['t', 'u']);
  assert.equal('needs' in view, false);
});
