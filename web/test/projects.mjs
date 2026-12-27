import assert from 'node:assert/strict';
import { offeredList, projectChip, heldProjects, revealTask, fitSheet, taskSummary, pendingRows, dateChoice, sections, dropIndex, taskChanges, readFolds, writeFolds, projectChoices, taskForm } from '../src/lib/projects.js';

// Two cards with one id break the list as soon as they meet in a section.
const demo = (await import('../src/demo/fixtures.js')).tasks.items.map(t => t.id);
assert.equal(new Set(demo).size, demo.length);

assert.equal(dateChoice(7, new Date(2026, 11, 26)), "2027-01-02");
const now = Date.parse('2026-12-25T00:00:00Z');
const old = '2026-11-25 00:00:00.000';
const projects = [
  { node_id: 'lamp', name: 'Lamp', last_activity_at: old, rank: 1 },
  { node_id: 'tiles', name: 'Tiles', layout: 'checklist' },
  { node_id: 'paper', name: 'Paper', last_activity_at: old },
  { node_id: 'wire', name: 'Wire', status: 'archived' },
];
const a = { id: 'a', name: 'Cut cord', status: 'next', project_id: 'lamp', project_listed: true, lane: 'shared' };
const chosen = { ...a, project: 'Lamp', project_by_mecha: true };
assert.equal(projectChip(chosen), 'mecha chose Lamp');
assert.equal(projectChip({ ...chosen, project_by_mecha: false }), null);
assert.equal(taskSummary(chosen, null, null, true), 'You and mecha');
const list = { ...projects[1], status: 'active' };
const tea = { id: 'tea', status: 'inbox', shape: 'list-item', list_offer: list.node_id };
assert.equal(offeredList(tea, [list]), list);
for (const change of [{ status: 'archived' }, { status: 'paused' }, { layout: 'list' }, { node_id: 'other' }])
  assert.equal(offeredList(tea, [{ ...list, ...change }]), null);
for (const change of [{ status: 'done' }, { parked_at: old }, { project_id: 'lamp' }, { shape: 'unknown' }])
  assert.equal(offeredList({ ...tea, ...change }, [list]), null);
for (const t of [tea, chosen]) {
  const [moved] = pendingRows([t], { id: t.id, path: 'project', body: { project: 'tiles' } }, [list]);
  assert.equal(projectChip(moved), null);
  assert.equal(moved.list_offer, null);
  assert.equal(moved.project_id, 'tiles');
}
const items = [
  a, { ...a, id: 'b', lane: 'mecha', position: 1 },
  { ...a, id: 'c', lane: 'yours', project_id: 'else', project: 'Else', project_listed: false },
  { ...a, id: 'd', parked_at: old }, { ...a, id: 'e', status: 'done' },
  { ...a, id: 'f', project_id: 'tiles', status: 'done' },
  { ...a, id: 'g', project_id: 'tiles', lane: null },
  { ...a, id: 'h', project_id: 'wire' },
];
assert.equal(pendingRows(items, { id: "a", path: "project", body: { project: "" } }, projects)[0].project_listed, false);
assert.equal(pendingRows(items, { moves: [{ task: "a", position: 7 }] }, projects)[0].position, 7);
assert.equal(pendingRows(items, { id: 'd', path: 'bring-back' }, projects)[3].parked_at, null);
const returned = pendingRows(items, { id: 'd', path: 'project', body: { project: 'tiles' }, bringBack: true }, projects)[3];
assert.equal(returned.parked_at, null);
assert.equal(returned.project_layout, 'checklist');
assert.equal(items[3].parked_at, old);
assert.equal(a.project_id, "lamp");
const view = (options = {}) => sections(projects, items, { now, ...options });
const rows = (options) => view(options).flatMap(g => g.rows.map(t => t.id));
assert.deepEqual(view().map(g => g.label), ['Lamp', 'Tiles', 'No project', 'Quieter projects', 'Someday', 'Done', 'Archived projects']);
assert.deepEqual(rows(), ['b', 'a', 'g', 'f', 'c']);
assert.deepEqual(rows({ whose: 'mine' }), ['a', 'g', 'f', 'c']);
assert.deepEqual(rows({ whose: 'mecha' }), ['b', 'a']);
assert.deepEqual(rows({ folds: { 'p:lamp': true, someday: true, done: true } }), ['g', 'f', 'c', 'd', 'e']);
assert.deepEqual(revealTask({ ...a, project_id: 'paper' }, projects, { 'p:paper': true }, now),
  { 'p:paper': false, quiet: true });
assert.deepEqual(revealTask(items[2], projects, { 'p:_': true }, now), { 'p:_': false });
assert.deepEqual(revealTask(items[3], projects, {}, now), { someday: true });
assert.equal(view({ folds: { quiet: true } })[4].label, 'Paper');
assert.equal(view({ now: now - 1 })[2].label, 'Paper');
assert.deepEqual(rows({ board: true }), ['b', 'a', 'c', 'e']);
// Position 1 in one project says nothing about position 2 in another.
const dated = [{ id: 'late', status: 'next', position: 1, due_at: '2027-02-01' }, { id: 'soon', status: 'next', position: 2, due_at: '2027-01-01' }];
assert.deepEqual(sections(projects, dated, { board: true, now }).flatMap(g => g.rows.map(t => t.id)), ['soon', 'late']);
assert.equal(heldProjects(projects, null, true).projects, projects);
assert.match(heldProjects(projects, null, true).warning, /last list/);
assert.equal(heldProjects(null, null, true).projects, null);
// A graph that cannot do projects, or an empty list, replaces the old one.
assert.deepEqual(heldProjects(projects, null, false), { projects: null });
assert.deepEqual(heldProjects(projects, [], false), { projects: [] });
assert.equal(dropIndex(1, 3, false), 2);
assert.equal(dropIndex(3, 1, true), 2);
assert.equal(dropIndex(1, 1, true), null);
assert.deepEqual(projectChoices(projects, '  iL ').map(p => p.name), ['Tiles']);
assert.deepEqual(taskChanges(a, taskForm(a)), {});
assert.deepEqual(taskChanges({ ...a, notes: 'text', due_at: '2026-10-01' }, { ...taskForm(a), project: null, lane: 'mecha' }),
  { notes: '', due: '', project: null, lane: 'mecha' });
assert.deepEqual(taskChanges(a, { ...taskForm(a), project: 'tiles', lane: null }), { project: 'tiles' });
assert.deepEqual(taskChanges(items[2], taskForm(items[2])), {});
assert.deepEqual(taskChanges(items[2], { ...taskForm(items[2]), project: null }), { project: null });

let disk;
globalThis.localStorage = { setItem: (_, v) => disk = v, getItem: () => disk };
writeFolds({ 'p:lamp': true, done: true, notes: 'text', 'p:not an id': true });
assert.deepEqual(readFolds(), { 'p:lamp': true, done: true });
disk = 'not JSON';
assert.deepEqual(readFolds(), {});
delete globalThis.localStorage;
assert.deepEqual(readFolds(), {});

const viewport = Object.assign(new EventTarget(), { width: 390, height: 844, offsetTop: 0 });
const style = { setProperty(key, value) { this[key] = value; } };
const stop = fitSheet({ style }, viewport);
assert.equal(style.maxWidth, '390px');
assert.equal(style['--height'], '844px');
viewport.height = 420;
viewport.dispatchEvent(new Event('resize'));
assert.equal(style['--height'], '420px');
viewport.offsetTop = 34;
viewport.dispatchEvent(new Event('scroll'));
assert.equal(style.top, '34px');
stop();
viewport.height = 844;
viewport.dispatchEvent(new Event('resize'));
assert.equal(style['--height'], '420px');
assert.equal(taskSummary(a, null, 'due today', false), 'You and mecha · due today');
assert.equal(taskSummary(items[2], null, null, false), 'Else');
assert.equal(taskSummary({ ...a, project_layout: 'checklist' }, null, null, false), '');
assert.equal(pendingRows(items, { tick: true, id: 'g', status: 'done' }, projects)[6].status, 'done');

// Drive the same demo transport as the page. Dynamic project verbs are
// invisible to the website's check for literal URLs.
const { installDemo } = await import('../src/demo/index.js');
globalThis.location = new URL('https://board.invalid/');
installDemo();
async function request(path, fields) {
  const res = await fetch('/api/tasks' + path, fields && { method: 'POST', body: JSON.stringify(fields) });
  assert.equal(res.status, 200, path);
  return res.json();
}
assert.equal(await request('/parse', { text: 'Make sails' }), null);
const project = await request('/projects/create', { name: 'Indigo sails' });
const id = project.node_id;
assert.equal((await request('/projects/create', { name: project.name })).matches[0].node_id, id);
assert.notEqual((await request('/projects/create', { name: project.name, insist: true })).node_id, id);
assert.equal((await request('/projects/pin', { id })).rank, 1);
assert.equal((await request('/projects/unpin', { id })).rank, null);
await request('/projects/layout', { id, layout: 'checklist' });
const { id: task } = await request('/add', { name: 'Fold corners', project: id, notes: 'test fold' });
const boardRows = async () => (await request('?projects=true')).items;
const added = async () => (await boardRows()).find(t => t.id === task);
assert.equal((await added()).project_layout, 'checklist');
await request('/projects/rename', { id, name: 'Green sails' });
assert.equal((await added()).project, 'Green sails');
await request('/project', { task, project: '' });
assert.equal((await added()).project_id, null);
await request('/projects/archive', { id });
assert.equal((await request('/projects/restore', { id })).status, 'active');
const parked = (await boardRows()).find(t => t.parked_at);
assert.ok(!(await request('')).items.some(t => t.id === parked.id));
await request('/bring-back', { task: parked.id });
assert.ok((await request('')).items.some(t => t.id === parked.id));

const { foldedState, refreshProjects } = await import('../src/lib/projects.js');
assert.equal(foldedState({}, 'working', [], { items: [{}, { status: 'in_progress' }, {}] }), 'mecha is working, step 2 of 3');
assert.equal(foldedState({}, 'needs', [{ kind: 'plan' }]), 'Plan ready for you');
assert.equal(foldedState({}, 'needs', [{ kind: 'ask' }]), 'Stopped on your question');
assert.match(foldedState({ wait: { state: 'waiting', kind: 'task', what_name: 'Sort tiles', since: '2026-12-01' } }, 'waiting'), /Sort tiles.*since/);
assert.doesNotMatch(foldedState({ wait: { state: 'waiting', kind: 'check', what: 'hidden' } }, 'waiting'), /hidden/);
assert.equal(refreshProjects(true, 10000, 15000), false);
assert.equal(refreshProjects(true, 10000, 70000), true);
assert.equal(refreshProjects(false, 10000, 15000), true);
console.log('Project sections, moves, form changes and fold preferences passed.');
