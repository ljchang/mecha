// The home page's logic, kept out of Home.svelte so node can test it
// (web/test/home-view.mjs).
//
// Home is counts and doors: one card per place, a number, a tap into the
// tab that has the rest. Rows belong to their tabs — a home that listed the
// head of every tab was tried on 2026-09-28 and read as a second copy of
// each, busier than any of them.
//
// **A store that could not be read is not an empty one.** Every count here
// is `null` when its read failed and `undefined` before it answers, so a
// card can show a dash, and never a zero it did not measure.

import { laneOf, sortRows } from './mail-desk.js';
import { CLOSED_STATUSES } from './background.js';

/** The threads in mail's "Needs you" lane, in the order the desk shows them. */
export function needsYou(rows) {
  if (!Array.isArray(rows)) return rows;
  return sortRows(rows.filter((r) => laneOf(r) === 'respond'));
}

/** Mail's FYI lane: classified, and the classifier said notify. */
export const fyi = (rows) => (Array.isArray(rows) ? rows.filter((r) => laneOf(r) === 'notify').length : 0);

/**
 * The board's default view, `actionable`: do next, or newly captured. One
 * predicate for two readers — `Tasks.svelte` filters its default view with
 * it and home's Tasks card counts with it — because the card lands on that
 * view, so it must count what that view shows. Counting every open task
 * (scheduled and waiting too) put a 9 on the card and three rows under the
 * tap, and a second copy of the predicate is how the two drift again.
 */
export const isActionable = (t) => (t.status === 'next' || t.status === 'inbox') && !isJob(t);

/**
 * **An agent job, not a to-do** (owner's ruling, 2026-12-01: To do holds
 * only your own tasks; Review holds what mecha needs a verdict on). A task
 * delegated to mecha and not yet closed, read off what the board really
 * holds (D5):
 *
 * - delegation moves the task to `waiting` — on the agent while the run is
 *   in flight, then handed back on the owner (`tasks work`: "the run is
 *   over, so the ball is yours") — and records the run's `session`;
 * - opening a conversation about a task records `session` too, but never
 *   moves the status (`open_task_conversation`: the card must not vanish
 *   from the view it was tapped in);
 * - the board stamps `stalled` on a task the agent holds with no run alive.
 *
 * So a job is `session` + `waiting`, or `stalled`. Both earlier spellings
 * were wrong: `session` alone moved every chatted-about to-do into Review,
 * and keying on `previously_waiting_on` matched nothing (the board writes it
 * only on close), leaving every finished delegation in To do (found in
 * review of #934). A task waiting on a colleague after an old conversation
 * also reads as a job — rare, and visible there with its *waiting on* chip.
 */
export const isJob = (t) =>
  !!t?.session && !CLOSED_STATUSES.includes(t.status) && (t.status === 'waiting' || !!t.stalled);

/** The owner's manual place (`position`, set by a drag), when there is one. */
const placeOf = (t) => (typeof t?.position === 'number' && Number.isFinite(t.position) ? t.position : null);

/** Ties broken by the owner's order, then the board's (input order). */
function byPlace([a, i], [b, j]) {
  const pa = placeOf(a);
  const pb = placeOf(b);
  if (pa !== null && pb !== null && pa !== pb) return pa - pb;
  if ((pa === null) !== (pb === null)) return pa !== null ? -1 : 1;
  return i - j;
}

function stable(items, cmp) {
  if (!Array.isArray(items)) return items;
  return items.map((t, i) => [t, i]).sort((x, y) => cmp(x, y) || byPlace(x, y)).map(([t]) => t);
}

/**
 * Due-date order, To do's default: the soonest due first, undated after.
 * The board orders by status before due date, which put an undated `next`
 * above an `inbox` task due today; across the view, the date is what
 * decides. Ties — the same day, or no date — go by the owner's dragged order,
 * so a manual order shows through the default view too.
 */
export function byDue(items) {
  return stable(items, ([a], [b]) => {
    const da = a.due_at ? a.due_at.slice(0, 10) : null;
    const db = b.due_at ? b.due_at.slice(0, 10) : null;
    if (da && db && da !== db) return da < db ? -1 : 1;
    if (!!da !== !!db) return da ? -1 : 1;
    return 0;
  });
}

/** Newest captured first (`created_at`); a task without one goes last. */
export function byAdded(items) {
  // One spelling of the time before comparing: the graph writes SQLite's
  // `2026-12-01 16:43:25`, other sources ISO's `2026-12-01T16:43:25Z`, and a
  // raw string compare across the two would order them by the separator.
  const at = (t) => (t.created_at ? String(t.created_at).replace(' ', 'T').replace(/Z$/, '') : null);
  return stable(items, ([a], [b]) => {
    const ca = at(a);
    const cb = at(b);
    if (ca && cb && ca !== cb) return ca > cb ? -1 : 1;
    if (!!ca !== !!cb) return ca ? -1 : 1;
    return 0;
  });
}

/** The owner's own order: placed tasks by place, then the rest as the board has them. */
export const byMine = (items) => stable(items, () => 0);

export const SORTS = [
  ['due', 'Due date', byDue],
  ['added', 'Added', byAdded],
  ['mine', 'My order', byMine],
];

/**
 * The positions that put `list` in this order after moving `id` to `to`
 * (an index in the list as it now stands): `{ order, moves }`, where `moves`
 * are only the tasks whose stored position would change — one drag writes a
 * stretch, not the whole board. Positions are 1..n in display order.
 */
export function placeMove(list, id, to) {
  const from = list.findIndex((t) => t.id === id);
  if (from < 0) return { order: list, moves: [] };
  const order = list.slice();
  const [moved] = order.splice(from, 1);
  order.splice(Math.max(0, Math.min(to, order.length)), 0, moved);
  const moves = order
    .map((t, i) => ({ task: t.id, position: i + 1, was: placeOf(t) }))
    .filter((m) => m.was !== m.position)
    .map(({ task, position }) => ({ task, position }));
  return { order, moves };
}

/** The tasks the Tasks card's tap lands on. */
export function actionable(items) {
  if (!Array.isArray(items)) return items;
  return items.filter(isActionable);
}

/**
 * A backlog queue as a card's count: `{ n, why }`. `undefined` while the
 * backlog is still being asked. When the count is unknown, `why` carries the
 * reason — `collect_queues()` reports an unreadable store as a null depth
 * with the error in `detail`, and a card that keeps the dash but drops the
 * detail has thrown away the only account of what went wrong.
 */
export function queueCount(summary, name) {
  if (summary === undefined) return undefined;
  if (summary === null) return { n: null, why: null };
  const row = (summary.queues ?? []).find((q) => q.queue === name);
  if (!row) return { n: null, why: null };
  const n = row.depth ?? null;
  return { n, why: n === null ? (row.detail ?? null) : null };
}

/** `workflow today`'s sections, in the order a person works through them. */
export const SECTIONS = [
  ['urgent', 'Needs attention'],
  ['decisions', 'Decisions for you'],
  ['ready', 'Ready to finish'],
  ['waiting', 'In progress and waiting'],
];

/**
 * The workflows themselves, grouped by section. Loose drafts and questions
 * (`workflow today` reports those too, without `workflow: true`) are left
 * to the outbox and the board's waiting view, which already show them.
 */
export function workflowGroups(today) {
  const mine = (today?.items ?? []).filter((i) => i.workflow);
  return SECTIONS.map(([key, label]) => ({ key, label, items: mine.filter((i) => i.section === key) })).filter(
    (g) => g.items.length,
  );
}

/** "2 broken, 1 needs a look" — or null when doctor could not be read. */
export function healthLine(doctor) {
  if (!Array.isArray(doctor)) return null;
  if (!doctor.length) return 'Nothing silently wrong';
  const broken = doctor.filter((f) => f.severity === 'broken').length;
  const rest = doctor.length - broken;
  const bits = [];
  if (broken) bits.push(`${broken} broken`);
  if (rest) bits.push(`${rest} ${rest === 1 ? 'needs' : 'need'} a look`);
  return bits.join(', ');
}
