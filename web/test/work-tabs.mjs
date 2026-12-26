import assert from 'node:assert/strict';
import fs from 'node:fs';
import { workRoute, movedRoute, workView, REVIEW_CHIPS, REVIEW_PANES, PROPOSAL_STORES, reviewChip } from '../src/lib/work-tabs.js';
import { bounceFor } from '../src/lib/features.js';

const route = (path, board = true, runs) => {
  const [view, sub, item] = movedRoute(path).split('/');
  assert.ok(workView(view));
  return workRoute(view, sub, item, board, runs);
};
for (const path of ['tasks', 'tasks/working', 'tasks/done', 'tasks/waiting?whose=both', 'tasks/board', 'tasks/plan/q']) {
  assert.equal(route(path).tab, 'list');
  assert.equal(route(path, false).tab, 'activity');
  assert.equal(bounceFor(new Map([['tasks', { shown: false }]]), 'tasks', path.split('/')[1]), null);
}
for (const path of ['autopilot', 'tasks/jobs', 'review', 'review/missing', 'tasks/background']) {
  assert.equal(route(path).tab, 'activity');
}
for (const path of ['jobs', 'jobs/new', 'jobs/other', 'autopilot/schedules/new', 'tasks/workflows', 'autopilot/followups']) {
  assert.equal(route(path, false).tab, 'schedules');
}
assert.equal(route('jobs/new').schedule, 'new');
assert.equal(route('tasks/workflows').schedule, 'followups');
assert.equal(route('tasks/jobs').results, true);
const row = { key: 'task:r/a', session: 's/a', run_id: 'r/a' };
const runs = { checks: [], running: [], waits: [], finished: [row], targets: new Map() };
for (const path of ['autopilot/session/s%2Fa', 'autopilot/run/r%2Fa', 'autopilot/task%3Ar%2Fa']) {
  assert.equal(route(path, true, runs).target, row.key);
}
runs.targets.set(row.key, 'question:q');
for (const board of [true, false]) {
  const bell = route('autopilot/task%3Ar%2Fa', board, runs);
  assert.equal(bell.tab, board ? 'list' : 'activity');
  assert.equal(bell.ask, 'question:q');
}
assert.equal(route('autopilot/session/s%2Fa', true, runs).tab, 'activity');
assert.equal(route('tasks/plan/q').ask, 'question:q');
assert.ok(!workView('mail'));
const read = file => fs.readFileSync(new URL('../src/' + file, import.meta.url), 'utf8');
const review = read('lib/Review.svelte');
const array = name => JSON.parse(review.match(new RegExp('const ' + name + ' = (\\[[^\\]]*\\]);'))[1].replaceAll("'", '"'));
assert.deepEqual(REVIEW_PANES, array('panes'));
assert.deepEqual(PROPOSAL_STORES, REVIEW_PANES.filter(p => !array('ownPanes').includes(p)));
for (const pane of REVIEW_PANES) {
  assert.equal(route('review/' + pane).tab, 'review');
  assert.equal(reviewChip(pane), PROPOSAL_STORES.includes(pane) ? 'review/rules' : 'review/' + pane);
}
assert.deepEqual(REVIEW_CHIPS.map(([name]) => name), ['Graph queue', 'Front door', 'Proposals']);
const nav = read('lib/Nav.svelte');
assert.doesNotMatch(nav, /\['(?:autopilot|review)', 'M/);
assert.equal(nav.match(/\['tasks', 'M/g)?.length, 1);
assert.equal(read('App.svelte').match(/<Work /g)?.length, 1);
assert.equal(route('tasks/scheduled').status, 'scheduled');
assert.equal(route('tasks/working').status, 'working');
assert.equal(route('tasks/waiting?whose=both').status, undefined);
assert.equal(route('tasks/working?order=due').status, 'working');
const failed = { ...runs, gaps: ['questions'], targets: new Map() };
const selected = route('autopilot/task%3Ar%2Fa', true, runs);
assert.equal(workRoute('autopilot', 'task%3Ar%2Fa', null, true, failed, selected).ask, 'question:q');
assert.equal(workRoute('autopilot', 'other', null, true, failed, selected).tab, 'activity');
assert.equal(workRoute('autopilot', 'task%3Ar%2Fa', null, true, { ...failed, gaps: [] }, selected).tab, 'activity');
console.log('Tasks routes ok');
