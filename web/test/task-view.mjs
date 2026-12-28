import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { compile, compileModule } from 'svelte/compiler';
import { render } from 'svelte/server';
import { tasks as demoTasks, taskOffers, taskPlan as demoPlan, outboxDetail } from '../src/demo/fixtures.js';
import { SHAPES, defaultLane, TAG_CHOICES, isHarnessMailName, taskTitle, boardColumns, cachedPlan, columnOf, captureDue, capturesTask, sheetAction, tagChoices, commentAction, filterTasks, orderTasks, planGate, planReveal, proposalGate, planSummary, readingOf, running, stateOf, taskRoute, taskView, waitOf, sentDraftText } from '../src/lib/task-view.js';
import { openTaskCard, openTaskPlan, takeTaskPlan, watchTaskPlans } from '../src/lib/question-resume.js';
import { questionActions, questionState, startTask, steerTask, writeTask } from '../src/lib/run-actions.js';

let passed = 0;
function test(name, check) {
  check();
  console.log('  ok   ', name);
  passed++;
}

const old = { id: 'first', name: 'Check the list', status: 'next', due_at: '2026-12-04', position: 2 };
const flagged = { id: 'second', status: 'inbox', now: true, position: 1 };
const mine = { id: 'third', status: 'working' };
const live = { id: 'fourth', status: 'waiting', session: 'file-list', waiting_on: 'mecha' };
const parked = { ...live, id: 'fifth', waiting_on: 'owner' };
const gone = { ...live, stalled: true };
const questions = [{ id: 'pick', question: 'Which folder?', handle: 'pick', tainted: true }];
const all = [old, flagged, mine, live, parked];

test('only a real completion goes in Done', () => {
  for (const status of ['next', 'inbox', 'scheduled', 'waiting', 'future', 'constructor', undefined]) {
    assert.equal(columnOf({ status }), 'next');
  }
  assert.equal(columnOf({ status: 'done' }), 'done');
  assert.equal(columnOf({ status: 'dropped' }), null);
  assert.equal(columnOf(mine), 'working');
  assert.equal(running(mine), false);
});

const wait = {
  id: 'w', kind: 'task', what: 'crates', what_name: 'Count the crates', state: 'waiting',
  since: '2026-12-01T15:00:00Z', deadline: '2026-12-08T15:00:00Z',
  checked: { at: '2026-12-02T15:00:00Z', result: 'not_yet' }, then: 'Order labels.', taint: { untrusted: false },
};
const waiting = { ...parked, waiting_on: '', run: { recorded: true, stop_cause: 'waiting' }, wait };

test('an open wait is its own state and never an ask, a success or a failure', () => {
  assert.equal(stateOf(waiting, []), 'waiting');
  assert.equal(stateOf(waiting, questions), 'needs');
  assert.equal(stateOf({ ...waiting, waiting_on: 'mecha' }, []), 'planning');
  for (const state of ['fired', 'cancelled', 'unknown', 'later word']) {
    assert.equal(waitOf({ ...waiting, wait: { ...wait, state } }), null, state);
  }
  assert.equal(waitOf({}), null);
});

test('a wait says what for, when it asks, and that a failed check is not a no', () => {
  assert.equal(waitOf(waiting).line, 'Waiting for “Count the crates” to be done');
  assert.match(waitOf(waiting).when, /^since .* · asks you /);
  assert.equal(waitOf(waiting).trouble, null);
  const failed = waitOf({ ...waiting, wait: { ...wait, checked: { ...wait.checked, result: 'cannot_check' } } });
  assert.match(failed.trouble, /could not check/);
  assert.match(waitOf({ ...waiting, wait: { ...wait, state: 'expired' } }).when, /asked you$/);
  assert.match(waitOf({ ...waiting, wait: { ...wait, kind: 'reply' } }).line, /cannot name/);
  assert.match(waitOf({ ...waiting, wait: { ...wait, kind: 'date', what: 'soon' } }).line, /unknown date/);
});

test('the words a run wrote for later keep the badge of what it read', () => {
  assert.equal(waitOf(waiting).badge, null);
  assert.equal(waitOf({ ...waiting, wait: { ...wait, taint: { untrusted: true } } }).badge, 'outside');
  assert.equal(waitOf({ ...waiting, wait: { ...wait, taint: undefined } }).badge, 'unknown');
});

test('who holds the task wins over any status until the marker dies', () => {
  for (const status of ['waiting', 'working', 'next', 'done', 'dropped', 'future']) {
    const task = { ...live, status };
    assert.equal(columnOf(task), 'working');
    assert.equal(commentAction(task, []), 'steer');
  }
  assert.equal(columnOf(gone), 'next');
  assert.equal(stateOf(gone, []), 'stalled');
  assert.equal(stateOf(gone, questions), 'needs');
});

test('the comment acts on the run and never assumes an unread question store is empty', () => {
  assert.equal(commentAction(old, []), 'start');
  assert.equal(commentAction(mine, []), 'start');
  assert.equal(commentAction(parked, []), 'start');
  assert.equal(commentAction(parked, questions), 'answer');
  assert.equal(commentAction(parked, null), 'unavailable');
  assert.equal(commentAction({ status: 'done' }, []), 'reopen');
});

test('filters compose, and opening a conversation alone does not delegate', () => {
  const chat = { ...old, session: 'open' };
  assert.deepEqual(filterTasks([...all, chat], { whose: 'mine' }), [old, flagged, mine, chat]);
  assert.deepEqual(filterTasks(all, { whose: 'mecha' }), [live, parked]);
  assert.deepEqual(filterTasks(all, { whose: 'both', now: true }), [flagged]);
  assert.deepEqual(filterTasks(all, { whose: 'mecha', now: true }), []);
});

test('order is stable, local to a list and leaves the source alone', () => {
  const other = { ...old, status: 'scheduled', position: 1 };
  const rows = [old, other, flagged];
  assert.deepEqual(orderTasks(rows, 'mine'), [flagged, old, other]);
  assert.deepEqual(orderTasks(rows, 'due'), [old, other, flagged]);
  assert.deepEqual(orderTasks(rows, 'now'), [flagged, old, other]);
  assert.deepEqual(rows, [old, other, flagged]);
});

test('the board shows recent completions and each live task exactly once', () => {
  const done = Array.from({ length: 12 }, (_, id) => ({ id, status: 'done' }));
  const columns = boardColumns([...all, ...done], 'due');
  assert.deepEqual(columns.map((c) => c.rows), [[old, flagged, parked], [mine, live], done.slice(0, 10)]);
});

test('view choices round trip in the hash, unknown choices fall back', () => {
  const view = { list: 'scheduled', board: true, whoseChosen: true, order: 'now', whose: 'mecha', now: true };
  assert.deepEqual(taskView(taskRoute(view).split('/')[1]), view);
  assert.deepEqual(taskView('other?now=yes&whose=all&order=created'), taskView(null));
  assert.equal(taskView('board').whose, 'both');
});

// Render the real card, including the shared question controls, without
// starting a dev server or depending on a browser.
registerHooks({
  load(url, context, next) {
    if (!url.endsWith('.svelte') && !url.endsWith('.svelte.js')) return next(url, context);
    const source = readFileSync(new URL(url), 'utf8');
    const compiler = url.endsWith('.svelte') ? compile : compileModule;
    return { format: 'module', shortCircuit: true, source: compiler(source, { filename: url, generate: 'server' }).js.code };
  },
});
const { default: Card } = await import('../src/lib/TaskCard.svelte');
const draw = (t, extra = {}) => render(Card, {
  props: { t, open: true, questions: [], actions: { state: questionState() }, comment: '', starting: null, ...extra },
}).body;

test('checklists suppress a saved reading while keeping edit and the task conversation accessible', () => {
  const html = draw({ ...old, lane: 'mecha', shape: 'look-up', project_listed: true, project_layout: 'checklist', offer: 'Read the catalogue' }, { grouped: true, edit: () => {} });
  assert.doesNotMatch(html, /Kind of task|Read the catalogue|Keep it mine|mecha will do this/);
  assert.match(html, />Edit</);
  assert.match(html, /Run in background/);
});

const { default: TaskForm } = await import('../src/lib/TaskForm.svelte');
const { default: TaskBoard } = await import('../src/lib/TaskBoard.svelte');
test('the whole task form keeps the footer outside its scroller and preserves an unlisted label', () => {
  const html = render(TaskForm, { props: {
    row: { ...old, name: 'Fold fins', project: 'Blue kite', project_id: 'p1', project_listed: false, notes: 'thin paper' },
    projects: [], items: demoTasks.items,
  } }).body;
  for (const label of ['Edit task', 'Fold fins', 'Who does it', 'Together', 'Next week', 'No project · Blue kite', 'Tag', 'thin paper', 'mecha reads these when it takes the task']) {
    assert.ok(html.includes(label), label);
  }
  assert.match(html, /<textarea[^>]*>thin paper<\/textarea>\s*<\/div>.*<footer[^>]*>.*Cancel.*Save.*<\/footer>/s);
  const css = readFileSync(new URL('../src/lib/TaskForm.svelte', import.meta.url), 'utf8');
  assert.match(css, /\.fields \{[^}]*min-height: 0;[^}]*overflow-y: auto;[^}]*overscroll-behavior: contain/);
  assert.match(css, /footer \{[^}]*flex: none;[^}]*safe-area-inset-bottom/);
});

test('a folded project keeps its drop surface and an open checklist keeps its input', () => {
  const columns = [
    { key: 'p:1', label: 'Paper', project: { node_id: '1', name: 'Paper' }, open: false, rows: [] },
    { key: 'p:2', label: 'Brass', project: { node_id: '2', name: 'Brass', layout: 'checklist' }, open: true, rows: [] },
  ];
  const html = render(TaskBoard, { props: { columns, layout: false } }).body;
  assert.match(html, /data-column="p:1"/);
  assert.match(html, /Options for Paper/);
  assert.match(html, /Add a task to Brass/);
  assert.doesNotMatch(html, /Add a task to Paper/);
});

const { default: ReplyAfter } = await import('../src/lib/ReplyAfter.svelte');
test('thread actions follow the link and never offer an automatic send', () => {
  const drawReply = (row) => render(ReplyAfter, { props: { row } }).body;
  assert.match(drawReply({ reply_line: 'Check the room' }), /Reply after…/);
  const reply = { task: 'birch', linked: true, line: 'Check <room>', lane: 'shared', since: '2026-10-01T00:00:00Z' };
  for (const bad of [{ unreadable: true, task: 'birch' }, { ...reply, closing: 'unknown' }]) {
    const html = drawReply({ reply_owed: bad });
    assert.match(html, /Drop reply/);
    assert.doesNotMatch(html, /Work done|I replied elsewhere/);
  }
  assert.match(drawReply({ reply_owed: { ...reply, returned: 'unknown' } }), /returned, reason unknown/);
  assert.match(drawReply({ reply_owed: { ...reply, closing: 'unknown' } }), /closing, outcome unknown/);
  const waiting = drawReply({ reply_owed: reply });
  for (const text of ['Open task', 'Work done', 'I replied elsewhere', 'Drop task', 'Both', 'Check &lt;room']) {
    assert.ok(waiting.includes(text), text);
  }
  const ready = drawReply({ reply_owed: { ...reply, ready: true, returned: 'draft' } });
  assert.match(ready, /Ready to reply/);
  assert.doesNotMatch(ready, /Work done|>Send</);
  const incomplete = drawReply({ reply_owed: { ...reply, linked: false } });
  assert.doesNotMatch(incomplete, /Open task|Drop task/);
});

test('an owed reply stays on both cards and offers Start through its chosen lane', () => {
  const row = { ...old, lane: 'mecha', shape: 'unknown', offer: 'Check availability', captured_from: { kind: 'mail', id: 'spruce', account: 'office' }, reply_owed: { line: 'Check the room', task: old.id } };
  for (const open of [true, false]) {
    const html = draw(row, { open });
    assert.match(html, /Check the room/);
    assert.match(html, /spruce/);
  }
  assert.match(draw(row), />Start</);
  assert.match(draw({ ...row, shape: 'wait-for', status: 'waiting' }), />Start</);
  for (const bad of [{ returned: 'unknown' }, { closing: 'unknown' }]) {
    const html = draw({ ...row, reply_owed: { ...row.reply_owed, ...bad } });
    assert.match(html, /unknown/);
    assert.doesNotMatch(html, /Ready to reply|>Start</);
  }
  const late = { ...row.reply_owed, returned: 'late' };
  assert.match(draw({ ...row, reply_owed: late }), />Start</);
  assert.doesNotMatch(draw({ ...row, reply_owed: { ...late, ready: true } }), />Start</);
  assert.doesNotMatch(draw({ ...row, lane: 'yours' }), />Start</);
  const ready = { ...row, reply_owed: { ...row.reply_owed, returned: 'done' } };
  assert.match(draw(ready), /the reply is still to send/);
  assert.doesNotMatch(draw(ready), />Start</);
});

test('a reply shows its address literally, with no clock until release', () => {
  const sent = demoTasks.items.find(t => t.wait?.kind === 'reply');
  assert.match(waitOf(sent).line, /Waiting for a reply from dispatch@example.org/);
  assert.match(waitOf(sent).when, /since .*asks you/);
  const row = { ...sent, wait: { ...sent.wait, from: 'x&y@example.org', waiting_on_release: true } };
  assert.equal(waitOf(row).when, null);
  for (const open of [true, false]) {
    const html = draw(row, { open });
    assert.match(html, /Waiting for you to send the mail to x&amp;y@example.org/);
    assert.doesNotMatch(html, /asks you|Compare the slot/);
  }
  assert.match(draw(row), /#drafts\/ob-4402/);
  assert.match(draw(sent), /View sent draft/);
  assert.match(draw(sent), /\/api\/outbox\/ob-4402/);
  const record = outboxDetail[sent.wait.what];
  assert.equal(sentDraftText(sent.wait.what, record), 'Could you confirm the delivery slot for the lamps?');
  assert.equal(sentDraftText('other', record), null);
  assert.equal(sentDraftText(sent.wait.what, { ...record, status: 'pending' }), null);
  assert.doesNotMatch(draw(sent), /confirm the delivery slot for the lamps/);
  assert.equal(waitOf({ ...sent, wait: { ...sent.wait, what: '../other' } }).draft, null);
  row.wait.release_problem = 'Delivery is unknown.';
  assert.match(draw(row), /Delivery is unknown/);
});

test('a check hides its program and guards both lines under the same warning', () => {
  const check = { ...wait, kind: 'check', what: 'the lantern tally', program: 'fs_read(path="tally.txt")' };
  const row = { ...waiting, wait: check };
  assert.equal(waitOf(row).line, 'Waiting for a change in: the lantern tally');
  assert.equal(waitOf(row).program, check.program);
  assert.match(draw(row), /Show the check/);
  assert.doesNotMatch(draw(row), /tally.txt/);
  for (const taint of [undefined, {}, { untrusted: true }]) {
    const task = { ...row, wait: { ...check, taint } };
    const w = waitOf(task);
    assert.equal(w.line, 'Waiting for a check mecha wrote to change');
    for (const open of [true, false]) {
      const html = draw(task, { open });
      assert.match(html, /Waiting for a check mecha wrote to change/);
      assert.doesNotMatch(html, /lantern tally|Order labels|tally.txt/);
    }
    assert.match(draw(task), /outside content|source unknown/);
    const reveal = { id: check.id, badge: w.badge };
    assert.equal(waitOf(task, reveal).line, waitOf(row).line);
    assert.equal(waitOf(task, { ...reveal, id: 'other' }).line, w.line);
    assert.equal(waitOf(task, { ...reveal, badge: null }).line, w.line);
  }
  assert.equal(waitOf(waiting).program, null);
  assert.ok(demoTasks.items.some(t => t.wait?.kind === 'check' && waitOf(t).program));
});

const items = [
  { status: 'completed', content: 'Count the lamps' },
  { status: 'in_progress', content: 'Pack the crates' },
  { status: 'pending', content: 'Check the gaskets' },
];
const plan = { source: 'transcript', items };
const clean = { ...live, run: { taint: { untrusted: false } } };
const outside = { ...live, run: { taint: { untrusted: true } } };

const proposal = {
  id: 'crates', kind: 'plan', task: parked.id, session: parked.session, tainted: false,
  question: 'A plan with 2 steps and 1 question waits for your approval.', options: ['Approve'],
  plan: { steps: [{ text: 'Count crates', by: 'mecha' }, { text: 'Check lamps', by: 'owner' }],
    questions: ['Which gaskets?'] },
};
test('a proposal needs its steps and questions before approval, even when clean', () => {
  assert.equal(proposalGate(proposal).show, true);
  for (const plan of [null, { steps: [] }, { steps: proposal.plan.steps }, { ...proposal.plan, questions: [null] }]) {
    assert.equal(proposalGate({ ...proposal, plan }).show, false);
  }
  for (const tainted of [true, null, undefined]) {
    const gate = proposalGate({ ...proposal, tainted });
    assert.ok(gate.show && gate.warning);
  }
});

test('date waits name the hour and zone across the clock change', () => {
  const lines = ['2026-11-01T01:30:00-04:00', '2026-11-01T01:30:00-05:00'].map(what => {
    const shown = waitOf({ wait: { ...wait, kind: 'date', what } });
    assert.equal(shown.when, null);
    assert.match(shown.line, /\d:\d\d\D* \S+$/);
    return shown.line;
  });
  assert.notEqual(lines[0], lines[1]);
});

test('the open card alone shows a clean proposal and accepts changes', () => {
  const html = draw(parked, { questions: [proposal] });
  assert.match(html, /What mecha wrote[\s\S]*Plan to approve[\s\S]*<ol[\s\S]*mecha[\s\S]*Count crates[\s\S]*you[\s\S]*Check lamps[\s\S]*Which gaskets\?/);
  assert.doesNotMatch(html.split('What mecha wrote')[0], /Count crates|Check lamps|Which gaskets/);
  assert.match(html, /<button(?![^>]*disabled)[^>]*>Approve, mecha decides the rest<\/button>/);
  assert.match(html, /Change the plan/);
  assert.doesNotMatch(html, />Approve<|Show plan/);
  const face = draw(parked, { questions: [proposal], open: false });
  assert.doesNotMatch(face, /Count crates|Check lamps|Which gaskets|Approve plan|>Approve<|answer &amp; resume|Open task/);
});

const { default: AskRow } = await import('../src/lib/AskRow.svelte');
test('the task and Needs you share the warning, draft link and proposal review controls', () => {
  const asks = [
    { kind: 'approve', source: 'draft', id: 'box 1' },
    ...['job', 'browse', 'follow-up'].map(source => ({ kind: 'approve', source, id: 'box', tainted: false })),
    { kind: 'approve', source: 'question', id: proposal.id, question: { ...proposal, tainted: true } },
  ];
  const row = ask => render(AskRow, { props: { ask, actions: { state: questionState() } } }).body;
  for (const html of [asks.map(row).join(''), draw(parked, { asks, questions: [asks.at(-1).question] })]) {
    assert.match(html, /outside the conversation[\s\S]*#drafts\/box%201/);
    assert.equal(html.match(/Review proposal/g)?.length, 3);
    assert.match(html, /outside content[\s\S]*Count crates[\s\S]*Which gaskets/);
    assert.doesNotMatch(html, /Show plan|>Accept</);
  }
});

const { default: RunQuestion } = await import('../src/lib/RunQuestion.svelte');
test('a wait question offers its own answers and no text box', () => {
  const q = { id: 'w', kind: 'wait', question: 'What should happen next?', options: ['Keep waiting', 'Stop'], tainted: false };
  const html = render(RunQuestion, { props: { q, onRun: true, actions: { state: questionState() } } }).body;
  assert.ok(html.includes('Keep waiting') && html.includes('Stop') && html.includes('Dismiss'));
  assert.ok(!html.includes('<input') && !html.includes('answer &amp; resume'));
  const ask = render(RunQuestion, { props: { q: { ...q, kind: 'ask' }, onRun: true, actions: { state: questionState() } } }).body;
  assert.ok(ask.includes('<input'));
});

test('a plan without steps keeps the question warning and offers no approval', () => {
  for (const plan of [undefined, { steps: [] }]) {
    const q = { ...proposal, tainted: true, plan };
    const html = draw(parked, { questions: [q] });
    assert.match(html, /This run read third-party content\. Someone else may have suggested this question\./);
    assert.doesNotMatch(html, /Approve/);
  }
});

test('an unfamiliar assignee makes no claim about who will do the step', () => {
  const q = { ...proposal, plan: { questions: [], steps: [{ by: 'packer', text: 'Count crates' }] } };
  assert.match(draw(parked, { questions: [q] }), /unassigned<\/strong> · <bdi[^>]*>Count crates/);
});

test('Needs you opens that proposal on the task card without copying it to the route', () => {
  const html = render(RunQuestion, { props: { q: proposal, onRun: true, actions: { state: questionState() } } }).body;
  assert.match(html, /A plan with 2 steps[\s\S]*Open task card/);
  assert.match(html, /Dismiss/);
  assert.doesNotMatch(html, /Count crates|Check lamps|Which gaskets|Approve|<input/);
  const location = globalThis.location;
  const window = globalThis.window;
  try {
    globalThis.location = {};
    globalThis.window = new EventTarget();
    openTaskPlan(proposal);
    assert.equal(globalThis.location.hash, '#tasks/waiting?whose=both');
    const loads = [];
    const leave = watchTaskPlans((id) => loads.push(id));
    const [preferredQuestion] = loads;
    assert.equal(preferredQuestion, proposal.id);
    assert.equal(takeTaskPlan(), undefined);
    assert.match(draw(parked, { questions: [...questions, proposal], preferredQuestion }), /Plan to approve/);
    openTaskPlan({ ...proposal, id: 'lamps' });
    openTaskCard('birch');
    assert.deepEqual(loads, [proposal.id, 'lamps', { task: 'birch' }]);
    assert.equal(takeTaskPlan(), undefined);
    leave();
    openTaskPlan(proposal);
    assert.equal(takeTaskPlan(), undefined);
    assert.equal(loads.length, 3);
  } finally {
    globalThis.window = window;
    globalThis.location = location;
  }
});

test('the warning precedes a loaded plan and each answer stays with its question', () => {
  for (const tainted of [true, undefined, null]) {
    const q = { ...proposal, tainted, plan: { ...proposal.plan, questions: ['Which gaskets?', 'Which lamps?'] } };
    const actions = { state: questionState() };
    actions.state.planAnswers[q.id] = ['Small', '  '];
    const card = () => draw(parked, { questions: [q], actions });
    assert.match(card(), /(?:outside content|cannot tell)[\s\S]*Count crates[\s\S]*Which gaskets[\s\S]*<textarea[\s\S]*Small[\s\S]*Which lamps[\s\S]*<textarea[\s\S]*Approve, mecha decides the rest/);
    actions.state.planAnswers[q.id][1] = 'Amber';
    assert.match(card(), />Approve plan</);
    actions.state.sending[q.id] = true;
    assert.match(card(), /<button[^>]*disabled[^>]*>Approve plan</);
  }
});

test('the change box cannot approve a plan', () => {
  for (const tainted of [false, true, undefined]) {
    for (const text of ['Approve', 'Approve ', 'Check the crates first']) {
      const actions = { state: questionState() };
      actions.state.answers[proposal.id] = text;
      const html = draw(parked, { actions, questions: [{ ...proposal, tainted }] });
      const disabled = /<button[^>]*disabled[^>]*>Send changes and start<\/button>/.test(html);
      assert.equal(disabled, text === 'Approve');
    }
  }
});

test('Activity counts steps in each state and skips empty counts', () => {
  assert.equal(planSummary([]), null);
  assert.equal(planSummary([items[0]]), '1 step: 1 done');
  assert.equal(planSummary([items[1]]), '1 step: 1 in progress');
  assert.equal(planSummary([items[2]]), '1 step: 1 to do');
  assert.equal(planSummary(items), '3 steps: 1 done, 1 in progress, 1 to do');
  assert.equal(planSummary([items[2], items[0], items[0]]), '3 steps: 2 done, 1 to do');
});

test('only a known clean run shows steps without a warning', () => {
  assert.deepEqual(planGate(clean), { badge: null, warning: null, show: true });
  assert.deepEqual(planGate(outside), {
    badge: 'outside', warning: 'This run read outside content. These steps may carry someone else’s instructions.', show: false,
  });
  for (const task of [live, { ...live, run: {} }, { ...live, run: { taint: null } }]) {
    assert.deepEqual(planGate(task), {
      badge: 'unknown', warning: 'This run is still going, and mecha has not yet recorded what it read.', show: false,
    });
  }
  const revealed = { session: live.session, badge: 'unknown' };
  assert.equal(planGate(live, revealed).show, true);
  assert.equal(planGate(outside, revealed).show, false);
  assert.equal(planGate({ ...live, session: 'lamps' }, revealed).show, false);
});

test('stored steps use every writer’s reading and transcript steps use the current run', () => {
  const stored = { items, source: 'stored', taint: 'outside', earlier: true };
  const warning = 'An earlier run on this task read outside content. These steps may carry someone else’s instructions.';
  assert.deepEqual(planGate(clean, null, stored), { badge: 'outside', warning, show: false });
  for (const taint of ['unknown', undefined, 'unrecognized']) {
    assert.deepEqual(planGate(clean, null, { ...stored, taint }), {
      badge: 'unknown', warning: 'mecha cannot tell what the runs that wrote these steps read.', show: false,
    });
  }
  assert.equal(planGate(outside, null, { ...stored, taint: 'clean' }).show, true);
  assert.equal(planGate(outside, null, { ...plan, taint: 'clean' }).show, false);
  assert.equal(planGate(clean, null, { ...plan, taint: 'outside' }).show, true);
  const html = draw(clean, { plan: stored });
  assert.match(html, /What mecha wrote[\s\S]*From an earlier run[\s\S]*Show steps/);
  assert.ok(html.includes(warning));
  assert.doesNotMatch(html, /Count the lamps|Check the gaskets|Pack the crates/);
});

test('revealing steps applies only to that session, source and warning', () => {
  const stored = { items, source: 'stored', taint: 'outside' };
  const reveal = { session: outside.session, source: 'stored', badge: 'outside' };
  assert.equal(planGate(outside, reveal, stored).show, true);
  assert.equal(planGate(outside, reveal, plan).show, false);
  assert.equal(planGate(outside, { ...reveal, source: 'transcript' }, stored).show, false);
  assert.equal(planGate(outside, { ...reveal, session: 'gaskets' }, stored).show, false);
  assert.equal(planGate(outside, reveal, { ...stored, taint: 'unknown' }).show, false);
});

test('a stored list needs a fresh reveal when its link or plan revision changes', () => {
  const stored = { items, source: 'stored', taint: 'outside', generation: 1, revision: 'task-a', plan_revision: 'plan-a' };
  const reveal = planReveal(outside, stored, 'outside');
  assert.equal(planGate(outside, reveal, { ...stored }).show, true);
  for (const change of [{ generation: 2 }, { revision: 'task-b' }, { plan_revision: 'plan-b' }]) {
    const replacement = { ...stored, ...change };
    assert.equal(planGate(outside, reveal, replacement).show, false);
    assert.equal(planGate(outside, planReveal(outside, replacement, 'outside'), replacement).show, true);
  }
});

test('earlier steps do not count as progress by a live run', () => {
  const stored = { items, source: 'stored', taint: 'clean', earlier: true };
  assert.equal(stateOf(live, [], stored), 'planning');
  assert.equal(stateOf(live, [], { ...stored, earlier: false }), 'working');
  assert.equal(stateOf(live, [], plan), 'working');
  assert.match(draw(live, { plan: stored, open: false }), />planning</);
  assert.match(draw(live, { plan: stored }), /From an earlier run[\s\S]*Pack the crates/);
});

test('the demo card hides the saved list even though the current run is clean', () => {
  const task = demoTasks.items.find((t) => t.session === 'demo-lamps');
  const { todo, ...metadata } = demoPlan({ task: task.id, session: task.session });
  const entry = { ...metadata, items: todo, session: task.session };
  const html = draw(task, { plan: cachedPlan({ [task.id]: entry }, task) });
  assert.match(html, /From an earlier run[\s\S]*Show steps/);
  for (const item of todo) assert.ok(!html.includes(item.content));
  assert.equal(demoPlan({ session: task.session }).source, 'transcript');
});

test('step words appear only in What mecha wrote on an open card', () => {
  for (const board of [false, true]) {
    const face = draw(clean, { board, plan, open: false });
    assert.match(face, /mecha is working, step 2 of 3/);
    assert.doesNotMatch(face, /Pack the crates/);
    const html = draw(clean, { board, plan });
    assert.match(html, /Activity[\s\S]*3 steps: 1 done, 1 in progress, 1 to do[\s\S]*What mecha wrote[\s\S]*Pack the crates[\s\S]*Comment/);
    assert.doesNotMatch(html, /Show steps/);
    assert.doesNotMatch(html.split('What mecha wrote')[0], /lamps|crates|gaskets/);
  }
  assert.doesNotMatch(draw(live, { plan: { items: [] } }), /What mecha wrote|Show steps|0 steps/);
});

test('a warning keeps all step words out of the card until requested', () => {
  for (const task of [outside, live, { ...live, run: { taint: null } }]) {
    const html = draw(task, { plan });
    assert.match(html, /3 steps: 1 done, 1 in progress, 1 to do/);
    assert.match(html, task === outside ? /someone else’s instructions/ : /has not yet recorded what it read/);
    assert.match(html, /Show steps/);
    assert.doesNotMatch(html, /lamps|crates|gaskets/);
  }
});

test('generated mail names match the Rust grammar', () => {
  // Same cases in capture::tests::harness_mail_name_grammar.
  for (const [name, expected] of [
    ['Mail', true],
    ['Mail (meeting)', true],
    ['Mail from parts+lamps@example.com', true],
    ['Mail on 2024-02-29', true],
    ['Mail from parts@example.com on 2026-12-18 (review)', true],
    ['Mail from parts@example.com open crates', false],
    ['Mail from a..b@example.com', false],
    ['Mail on 2026-02-29', false],
    ['Mail on 2026-2-01', false],
    ['Mail (crates)', false],
    ['Mail on 2026-12-18\n', false],
  ]) assert.equal(isHarnessMailName(name), expected, name);
  assert.equal(isHarnessMailName('Mail from ' + 'a'.repeat(388) + '@example.com'), false);
  // The request types are the Rust list's, read from its source.
  const rust = readFileSync(new URL('../../mecha-core/src/mail_triage.rs', import.meta.url), 'utf8');
  const types = [...rust.match(/pub const REQUEST_TYPES[^;]*;/)[0].matchAll(/"([a-z-]+)"/g)].map(([, t]) => t);
  assert.ok(types.length >= 8, 'the Rust list was found');
  for (const t of types) assert.ok(isHarnessMailName(`Mail (${t})`), t);
  const mailRow = (label) => ({ name: 'Mail on 2026-12-18', captured_from: { kind: 'mail', label } });
  assert.deepEqual(taskTitle(mailRow('Count\u202e the\u200b lamps\n')), { title: 'Count the lamps', secondary: 'Mail on 2026-12-18' });
  assert.deepEqual(taskTitle(mailRow('\u200b ')), { title: 'Mail on 2026-12-18', secondary: null });
});

test('the card shows a mail label above the muted generated name only', () => {
  const mail = { ...old, name: 'Mail on 2026-12-24', captured_from: { kind: 'mail', label: 'Check the lamps' } };
  const html = draw(mail);
  assert.match(html, /Check the lamps[\s\S]*<span class="evline[^"]*">Mail on 2026-12-24/);
  assert.doesNotMatch(draw({ ...mail, name: 'Count the gaskets' }), /Check the lamps/);
  assert.doesNotMatch(draw({ ...mail, captured_from: { kind: 'session', label: 'Crates' } }), /Crates/);
  assert.match(draw({ ...mail, captured_from: { kind: 'mail' } }), /Mail on 2026-12-24/);
});

const { default: RunCard } = await import('../src/lib/RunCard.svelte');
const { default: AutoStarts } = await import('../src/lib/AutoStarts.svelte');
test('Schedules shows only the three offered kinds and waits for saved choices', () => {
  const html = render(AutoStarts).body;
  assert.match(html, /Starts on its own/);
  const switches = html.match(/<button[^>]*role="switch"[^>]*>/g);
  assert.equal(switches.length, 3);
  for (const [i, label] of ['Look something up', 'Contact someone', 'Gather and draft'].entries()) {
    assert.ok(switches[i].includes('aria-label="' + label + '"') && switches[i].includes('disabled'));
  }
  assert.match(html, /for you to send/);
  assert.match(html, /approve a plan/);
  const work = readFileSync(new URL('../src/lib/Work.svelte', import.meta.url), 'utf8');
  assert.match(work, /#if schedules && boardOn}.*<AutoStarts/);
});

test('the run row and card name a manager start and use closed words for an attempt', () => {
  const row = { kind: 'task', task: 'lamp', state: 'failed', questions: [], started_by: 'manager', conclusion: 'failed' };
  assert.match(render(RunCard, { props: { row, now: 0 } }).body, /started by mecha/);
  const card = change => draw({ ...old, session: 'chat', run: { ...row, ...change } });
  assert.match(card({}), /started by mecha.*mecha tried.*failed/);
  assert.doesNotMatch(card({ conclusion: 'send the inventory' }), /send the inventory/);
  for (const conclusion of ['done', 'needs-you']) assert.doesNotMatch(card({ conclusion }), /mecha tried/);
  assert.doesNotMatch(card({ started_by: 'owner' }), /started by mecha|mecha tried/);
});

test('Activity shows a mail title in the open detail and links the task by id', () => {
  const row = { kind: 'task', task: 'crates', state: 'done', questions: [],
    name: 'Mail on 2026-12-18', mail_title: 'Check the lamps' };
  const html = render(RunCard, { props: { row, now: 0 } }).body;
  assert.doesNotMatch(html, /Check the lamps|Open task/);
  const task = { id: 'crates', project: 'Green lamps' };
  const opened = render(RunCard, { props: { row, now: 0, open: true, task } }).body;
  assert.match(opened, /Mail on 2026-12-18[\s\S]*Green lamps[\s\S]*Check the lamps[\s\S]*Open task/);
});

test('the result warning precedes the answer and the run keeps its drafts and earlier unread history', () => {
  const row = { key: 'r', kind: 'trigger', name: 'lanterns', project: 'Green lamps', state: 'done', questions: [],
    result: { id: 'r', unread: true }, taint: { untrusted: false } };
  const result = { id: 'r', answer: 'Count the wicks', earlier: ['first'], taint: { untrusted: true },
    drafts: [{ id: 'wax', status: 'pending', summary: 'Request more wax' }] };
  const props = { row, result, now: 0 };
  assert.match(render(RunCard, { props }).body, /Green lamps/);
  assert.doesNotMatch(render(RunCard, { props }).body, /Count the wicks|Mark read/);
  const html = render(RunCard, { props: { ...props, open: true } }).body;
  assert.match(html, /outside content[\s\S]*Count the wicks[\s\S]*Request more wax[\s\S]*1 earlier run unread[\s\S]*Drafts[\s\S]*Mark read/);
});

const lookup = { ...old, lane: 'mecha', shape: 'look-up', offer: 'mecha can look this up and say where it found the answer.' };

test('the reading uses closed words and offers an idle look-up outside mail', () => {
  assert.equal(readingOf(old).chip, null);
  assert.equal(readingOf(old).move, null);
  assert.equal(readingOf(lookup).chip, "mecha's");
  assert.equal(readingOf(lookup).offer, lookup.offer);
  assert.deepEqual(readingOf(lookup).move, { label: 'Keep it mine', lane: 'yours' });
  assert.equal(readingOf({ ...lookup, lane: 'shared' }).chip, 'Shared');
  for (const lane of ['yours', 'future', null]) {
    const reading = readingOf({ ...lookup, lane });
    assert.equal(reading.chip, 'Yours');
    assert.deepEqual(reading.move, { label: 'Hand to mecha', lane: 'mecha' });
  }
  for (const change of [
    { shape: 'future' }, { shape: null }, { lane: 'shared' }, { lane: 'future' },
    { session: 'previous' }, { run: {} }, { waiting_on: 'mecha' }, { status: 'done' },
    { captured_from: { kind: 'mail' } }, { offer: null },
  ]) assert.equal(readingOf({ ...lookup, ...change }).offer, null);
});

const contact = { ...old, name: 'Call about the lamps', shape: 'reach-someone', lane: 'shared',
  offer: 'mecha can find the contact details or draft the message for you to send.' };
const reply = { ...contact, name: 'Mail from parts@example.com', captured_from: { kind: 'mail', label: 'Lamp order' } };

const draft = { ...contact, shape: 'assemble-and-draft',
  offer: "mecha can gather the material and write a draft, after you approve its plan." };

test('every shape follows the board lane and offer rules for typed and mail tasks', () => {
  const rust = readFileSync(new URL('../../mecha-core/src/capture.rs', import.meta.url), 'utf8');
  const lanes = rust.match(/fn lanes_depend_on_the_shape_and_the_mail_name\(\)[\s\S]*?\] \{/)[0];
  const cases = [...lanes.matchAll(/\(([A-Z]\w*), (\w+), (\w+)\)/g)];
  const word = name => name.replace(/(?!^)[A-Z]/g, '-$&').toLowerCase();
  assert.deepEqual(cases.map(([, name]) => word(name)).sort(), SHAPES.map(([key]) => key).sort());
  for (const [, name, typed, mail] of cases) {
    const shape = word(name);
    for (const [source, lane] of [
      [old, word(typed)],
      [reply, word(mail)],
      [{ ...reply, name: 'Open the crates' }, 'yours'],
      [{ ...reply, name: null }, 'yours'],
    ]) {
      const row = { ...source, shape, lane, offer: taskOffers[shape] ?? 'unexpected' };
      assert.equal(defaultLane(row), lane, shape);
      assert.equal(readingOf(row).offer, lane === 'yours' ? null : taskOffers[shape], shape);
      assert.equal(readingOf({ ...row, lane: 'shared' }).offer, lane === 'shared' ? taskOffers[shape] : null, shape);
    }
  }
});

test('new offers wait for Start and an old decision stays yours until shared', () => {
  for (const shape of ['decide', 'wait-for']) {
    const row = demoTasks.items.find(t => t.shape === shape && t.lane === 'shared');
    const html = draw(row);
    assert.ok(html.includes(taskOffers[shape]));
    assert.match(html, />Start<\/button>/);
  }
  const saved = { ...old, shape: 'decide', lane: 'yours', offer: taskOffers.decide };
  assert.deepEqual(readingOf(saved), {
    shape: 'decide', chip: 'Yours', offer: null,
    move: { label: 'Share with mecha', lane: 'shared' },
  });
  assert.match(draw(saved), /Share with mecha/);
});

test('a wait offer is hidden while the task is already waiting', () => {
  const row = { ...contact, shape: 'wait-for', offer: taskOffers['wait-for'] };
  for (const change of [{ status: 'waiting' }, { waiting_on: 'Pip' }, { wait }, { wait: { ...wait, state: 'expired' } }]) {
    assert.equal(readingOf({ ...row, ...change }).offer, null);
  }
  assert.equal(readingOf({ ...row, waiting_on: '', wait: { ...wait, state: 'cancelled' } }).offer, row.offer);
});

test('drafts are shared only with a safe name and an offer waits for Start', () => {
  for (const row of [draft, { ...reply, shape: draft.shape, offer: draft.offer }]) {
    assert.equal(readingOf(row).offer, draft.offer);
    assert.match(draw(row), /after you approve its plan[\s\S]*>Start<\/button>/);
    assert.equal(readingOf({ ...row, lane: 'yours' }).move.lane, 'shared');
    for (const change of [{ lane: 'yours' }, { session: 'lamp' }, { run: {} }, { status: 'done' }]) {
      assert.equal(readingOf({ ...row, ...change }).offer, null);
    }
  }
});

test('sharing a contact task takes a separate tap from starting it', () => {
  for (const row of [contact, reply]) {
    assert.deepEqual(readingOf(row), {
      shape: 'reach-someone', chip: 'Shared', offer: row.offer,
      move: { label: 'Keep it mine', lane: 'yours' },
    });
    assert.match(draw(row), /mecha can find the contact details[\s\S]*>Start<\/button>/);
    const saved = { ...row, lane: 'yours' };
    assert.deepEqual(readingOf(saved), {
      shape: 'reach-someone', chip: 'Yours', offer: null,
      move: { label: 'Share with mecha', lane: 'shared' },
    });
    assert.match(draw(saved), /Share with mecha/);
    for (const change of [
      { lane: 'mecha' }, { shape: 'owner-only' }, { session: 'lamp' }, { run: {} },
      { waiting_on: 'mecha' }, { waiting_on: 'mecha', stalled: true },
      { status: 'done' }, { status: 'dropped' }, { status: 'future' }, { offer: undefined },
    ]) assert.equal(readingOf({ ...row, ...change }).offer, null);
  }
});

test('the card omits moves the board would refuse', () => {
  for (const row of [
    { ...reply, name: 'Mail from parts@example.com open crates' },
    { ...reply, name: null },
    { ...reply, shape: 'look-up', lane: 'mecha' },
    { ...draft, captured_from: reply.captured_from },
    { ...contact, shape: 'future' },
  ]) {
    assert.equal(readingOf(row).offer, null);
    assert.equal(readingOf({ ...row, lane: 'yours' }).move, null);
  }
});

test('only the open card offers Start and the question gate still applies', () => {
  assert.match(draw(lookup), /mecha can look this up/);
  assert.match(draw(lookup), />Start<\/button>/);
  assert.match(draw(lookup), /Keep it mine/);
  assert.match(draw(lookup), /Kind of task/);
  assert.match(draw({ ...lookup, lane: 'yours' }), /Hand to mecha/);
  for (const props of [{ open: false }, { questions }, { questions: null }]) {
    assert.doesNotMatch(draw(lookup, props), /mecha can look this up/);
  }
});

test('a row without either new field renders with empty notes and Now off', () => {
  for (const board of [true, false]) {
    const html = draw(old, { board });
    assert.match(html, /Check the list/);
    assert.match(html, /aria-label="Notes"[^>]*><\/textarea>/);
    assert.match(html, /aria-pressed="false"[^>]*>Mark now/);
    assert.match(draw(flagged, { board, open: false }), />Now<\/span>/);
  }
});

test('one answer box, with the warning, even with more than one open question', () => {
  const html = draw(parked, { questions: [...questions, { id: 'other' }] });
  assert.equal(html.match(/<input /g)?.length, 1);
  assert.match(html, /third-party content/);
  assert.match(html, /answer &amp; resume/);
  assert.match(html, />Dismiss<\/button>/);
  assert.doesNotMatch(html, /Start run|Steer run|aria-label="Comment"/);
});

test('a run in flight with no reading yet says so, and stays hidden', () => {
  const live = { id: 'x', status: 'next', waiting_on: 'mecha', run: { taint: null } };
  assert.equal(running(live), true);
  const gate = planGate(live, null);
  assert.equal(gate.show, false);
  assert.match(gate.warning, /still going/);
  const ended = planGate({ id: 'x', status: 'next', run: { taint: null } }, null);
  assert.match(ended.warning, /cannot tell/);
});

test('n opens capture, and so does ⌘N where the browser hands it over', () => {
  assert.equal(capturesTask({ key: 'n' }, false), true);
  assert.equal(capturesTask({ key: 'n' }, true), false, 'an n typed into a box is a letter');
  assert.equal(capturesTask({ key: 'n', metaKey: true }, true), true);
  assert.equal(capturesTask({ key: 'N', metaKey: true }, false), true);
  assert.equal(capturesTask({ key: 'n', ctrlKey: true }, true), false, 'Ctrl+N moves the cursor in a Mac text box');
  assert.equal(capturesTask({ key: 'n', ctrlKey: true }, false), true);
  assert.equal(capturesTask({ key: 'n', repeat: true }, false), false);
  assert.equal(capturesTask({ key: 'n', altKey: true }, false), false);
  assert.equal(capturesTask({ key: 'N', shiftKey: true }, false), false);
  assert.equal(capturesTask({ key: 'm' }, false), false);
});

test('a due date typed in its box beats the one read out of the sentence', () => {
  const when = { due: '2026-12-22', text: 'tomorrow' };
  assert.equal(captureDue(' 2027-01-05 ', when, false), '2027-01-05');
  assert.equal(captureDue('', when, false), '2026-12-22');
  assert.equal(captureDue('  ', when, true), null, 'a dismissed chip sends nothing');
  assert.equal(captureDue('+3d', null, false), '+3d');
  assert.equal(captureDue('', null, false), null);
});

test('in the capture sheet Esc closes, ↵ in a box captures, and ↵ on a button is the button\'s', () => {
  const box = { closest: (sel) => (sel === '.sheet input' ? {} : null) };
  const button = { closest: () => null };
  assert.equal(sheetAction({ key: 'Escape', target: button }, false), 'close');
  assert.equal(sheetAction({ key: 'Enter', target: box }, false), 'capture');
  assert.equal(sheetAction({ key: 'Enter', target: button }, false), null);
  assert.equal(sheetAction({ key: 'Enter', target: box }, true), null, 'not while an add is in flight');
  assert.equal(sheetAction({ key: 'Enter', target: box, isComposing: true }, false), null);
  assert.equal(sheetAction({ key: 'a', target: box }, false), null);
});

test('the tag box offers each tag on the board once, most used first', () => {
  const items = [{ context: '@desk' }, { context: '@phone' }, { context: ' @phone ' }, { context: null }, { context: '' }, {}, { context: '@anywhere' }];
  assert.deepEqual(tagChoices(items), ['@phone', '@anywhere', '@desk']);
  assert.deepEqual(tagChoices(null), []);
  assert.deepEqual(tagChoices(items, 'PH'), ['@phone'], 'typing narrows, whatever the case');
  assert.deepEqual(tagChoices(items, ' @phone '), [], 'the tag in the box is not offered back');
  assert.deepEqual(tagChoices(items, 'zzz'), []);
  assert.equal(tagChoices(Array.from({ length: 20 }, (_, i) => ({ context: `@t${i}` }))).length, TAG_CHOICES);
});

test('the capture sheet shows due and tag without a click', () => {
  const sheet = readFileSync(new URL('../src/lib/TaskForm.svelte', import.meta.url), 'utf8');
  assert.ok(!sheet.includes('moreFields') && !sheet.includes('more — due'), 'nothing hides the two fields');
  assert.match(sheet, /<span>Due <i>optional<\/i><\/span>/);
  assert.match(sheet, /<span>Tag <i>optional<\/i><\/span>/);
  assert.match(sheet, /class="tagchip" onclick=\{\(\) => pickTag\(tag\)\}/, 'a tag chip fills the box');
  assert.match(sheet, /function pickTag\(tag\) \{\s*addContext = tag;\s*tagBox\?\.focus\(\);/, 'and hands the focus to the tag box, so ↵ still captures');
  assert.ok(!sheet.includes('<datalist'), 'no native popup competes for ↵ and Esc');
  assert.match(sheet, /showModal\(\);[^}]*\.focus\(\)/, 'the name box takes the focus as the sheet opens');
  assert.match(sheet, /due: captureDue\(addDue, when, whenDismissed \|\| explicit\)/, 'the add sends the date captureDue picks');
});

test('a cached plan is drawn only for the conversation it came from', () => {
  const plans = { t1: { session: 'a', items: [{ content: 'count the lamps', status: 'pending' }] } };
  assert.equal(cachedPlan(plans, { id: 't1', session: 'a' }), plans.t1);
  // The run started again and is clean: the earlier steps must not draw.
  assert.equal(cachedPlan(plans, { id: 't1', session: 'b', run: { taint: { untrusted: false } } }), undefined);
  assert.equal(cachedPlan(plans, { id: 't1' }), undefined);
  assert.equal(cachedPlan(plans, { id: 't2', session: 'a' }), undefined);
  assert.equal(cachedPlan({ t3: {} }, { id: 't3' }), undefined);
});

test('a dismissed question is history on the task card', () => {
  const run = { recorded: true, stop_cause: 'parked', conclusion: 'needs-you', question_dismissed: true };
  const html = draw({ ...parked, run });
  assert.match(html, /question dismissed/);
  assert.doesNotMatch(html, /answer needed|needs you|answer &amp; resume/);
});

test('the running card offers steering but no status move, and shows only run evidence', () => {
  const t = { ...live, run: { live: { turn: 3, tool: 'fs_read', more: 2 }, summary: 'unverified' } };
  const row = { ...t.run, kind: 'task', task: t.id, state: 'running', questions: [] };
  const html = draw(t, { board: true });
  assert.match(html, /Steer the live run/);
  const run = render(RunCard, { props: { row, now: 0 } }).body;
  for (const card of [run, html, draw(t, { open: false, grouped: true })]) {
    assert.match(card, /turn 3 · reading a file and 2 more/);
    assert.doesNotMatch(card, /fs_read|unverified|Move…|work on it|>drop</);
  }
  assert.doesNotMatch(draw({ ...t, stalled: true }), /turn 3/);
  assert.doesNotMatch(draw({ ...live, run: { turns: 9, current_tool: 'lamp_tool' } }), /turn 9|lamp_tool/);
});

test('an unsaved draft outranks a poll and never fills the instruction box', () => {
  const html = draw({ ...old, notes: 'stored words' }, { draft: 'edited words', problem: 'Write refused.' });
  assert.match(html, /Write refused\./);
  assert.match(html, /aria-label="Notes"[^>]*>edited words<\/textarea>/);
  assert.match(html, /aria-label="Comment"[^>]*><\/textarea>/);
  assert.doesNotMatch(html, /stored words/);
  assert.match(html, /mecha reads these when it takes the task[\s\S]*Saving starts no work/);
  const unverified = draw({ ...old, notes: 'earlier words', notes_confirmed: false });
  assert.match(unverified, /Review and save these notes[\s\S]*<button(?![^>]*disabled)[^>]*>Save<\/button>/);
  assert.match(draw({ ...old, notes: 'saved words' }), />saved words<\/textarea>/);
});

// The instruction is singular on the wire. Empty notes and false are writes.
const original = globalThis.fetch;
const calls = [];
try {
  globalThis.fetch = async (path, init) => {
    assert.equal(init.method, 'POST');
    assert.equal(init.headers.get('X-Mecha-Request'), '1');
    calls.push([path, JSON.parse(init.body)]);
    return Response.json({ ok: true });
  };
  await writeTask('a', { notes: 'for later' });
  await writeTask('a', { notes: '' });
  await writeTask('a', { now: false });
  await writeTask('a', { lane: 'yours' });
  await writeTask('a', { lane: readingOf({ ...contact, lane: 'yours' }).move.lane });
  await writeTask('a', { shape: 'look-up' });
  await steerTask('a', 'change direction');
  await startTask('a', 'check the index');
  await startTask('a');
  test('notes, flags, steering and background work post only their own fields', () => {
    assert.deepEqual(calls, [
      ['/api/tasks/set', { task: 'a', notes: 'for later' }],
      ['/api/tasks/set', { task: 'a', notes: '' }],
      ['/api/tasks/set', { task: 'a', now: false }],
      ['/api/tasks/lane', { task: 'a', lane: 'yours' }],
      ['/api/tasks/lane', { task: 'a', lane: 'shared' }],
      ['/api/tasks/shape', { task: 'a', shape: 'look-up' }],
      ['/api/tasks/steer', { task: 'a', text: 'change direction' }],
      ['/api/tasks/work', { task: 'a', note: 'check the index' }],
      ['/api/tasks/work', { task: 'a' }],
    ]);
  });
  const reply = async (text) => {
    const state = questionState();
    const actions = questionActions(state, { load() {}, report(e) { if (e) throw e; } });
    if (text === 'Approve') {
      state.planAnswers[proposal.id] = ['Blue'];
      await actions.approve(proposal);
    }
    else {
      state.answers[proposal.id] = text;
      await actions.answer(proposal);
    }
  };
  for (const answer of ['Approve', 'Count lamps first', ' Approve ']) await reply(answer);
  test('plan approval and typed changes use the same route and preserve the exact answer', () => {
    assert.deepEqual(calls.slice(-3), ['Approve', 'Count lamps first', ' Approve '].map((answer) =>
      ['/api/questions/answer', { question: proposal.id, answer, ...(answer === 'Approve' ? { plan_answers: ['Blue'] } : {}) }]));
  });
  const large = { ...proposal, plan: {
    steps: Array(16).fill({ text: 'Sort lamps. '.repeat(40), by: 'mecha' }),
    questions: Array(7).fill('Which lamp? '.repeat(40)),
  } };
  for (const answer of ['', 'Blue']) {
    const state = questionState();
    if (answer) state.planAnswers[large.id] = Array(7).fill(answer);
    const actions = questionActions(state, { load() {}, report(e) { if (e) throw e; } });
    await actions.approve(large);
    test(`a larger stored plan can be approved ${answer ? 'with' : 'without'} answers`, () => {
      assert.deepEqual(calls.at(-1), ['/api/questions/answer', {
        question: large.id, answer: 'Approve', plan_answers: Array(7).fill(answer),
      }]);
    });
  }
  globalThis.fetch = async () => new Response('Nothing to change.', { status: 400 });
  await assert.rejects(writeTask('a', { now: true }), /Nothing to change\./);
} finally {
  globalThis.fetch = original;
}

console.log(`\n${passed} passed, 0 failed`);
