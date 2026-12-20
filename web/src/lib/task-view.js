import { AGENT, CLOSED_STATUSES, QUIET_STOPS } from './background.js';
import { byMine, compareDue, isJob } from './home-view.js';

export const COLUMNS = [
  ['next', 'To do'],
  ['working', 'Working on'],
  ['done', 'Done'],
];
export const ORDERS = [['due', 'Due date'], ['mine', 'My order'], ['now', 'Now first']];
export const WHO = [['mine', 'Mine'], ['mecha', "mecha’s"], ['both', 'Both']];

export const closed = (t) => CLOSED_STATUSES.includes(t.status);
// The marker can outlive a status change. A dead marker is stamped stalled.
export const running = (t) => t.waiting_on === AGENT && !t.stalled;

export const SHAPES = [
  ['list-item', 'List item'],
  ['reach-someone', 'Contact someone'],
  ['assemble-and-draft', 'Gather material and draft'],
  ['look-up', 'Look something up'],
  ['decide', 'Make a decision'],
  ['wait-for', 'Wait for something'],
  ['owner-only', 'Only I can do this'],
  ['unknown', 'Unsure'],
];

export function readingOf(t) {
  const shape = t.shape == null ? '' : SHAPES.some(([key]) => key === t.shape) ? t.shape : 'unknown';
  const mine = t.lane !== 'mecha' && t.lane !== 'shared';
  const mail = t.captured_from?.kind === 'mail';
  return {
    shape,
    chip: !shape ? null : mine ? 'Yours' : t.lane === 'shared' ? 'Shared' : "mecha's",
    move: !shape || mail ? null : mine
      ? { label: 'Hand to mecha', lane: 'mecha' }
      : { label: 'Keep it mine', lane: 'yours' },
    offer: shape === 'look-up' && t.lane === 'mecha' && !mail && !closed(t)
      && !t.session && !t.run && !running(t) ? t.offer : null,
  };
}

export function columnOf(t) {
  if (running(t) || t.status === 'working') return 'working';
  if (t.status === 'dropped') return null;
  return t.status === 'done' ? 'done' : 'next';
}

export function commentAction(t, questions) {
  if (running(t)) return 'steer';
  if (!questions) return 'unavailable';
  if (questions.length) return 'answer';
  return closed(t) ? 'reopen' : 'start';
}

export function filterTasks(items, { now, whose }) {
  return items.filter((t) => {
    if (now && t.now !== true) return false;
    const delegated = running(t) || isJob(t);
    return whose === 'both' || delegated === (whose === 'mecha');
  });
}

// Positions are local to a list. Keep lists together in My order and
// break date ties without comparing positions from different lists.
export function orderTasks(items, order) {
  const groups = new Map();
  for (const t of items) {
    const key = running(t) || isJob(t) ? 'mecha' : t.status === 'inbox' ? 'next' : t.status;
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(t);
  }
  const rows = [...groups.values()].flatMap(byMine);
  if (order === 'mine') return rows;
  return rows.sort((a, b) => {
    if (order === 'now' && !!a.now !== !!b.now) return a.now ? -1 : 1;
    return compareDue(a, b);
  });
}

export function boardColumns(items, order) {
  return COLUMNS.map(([status, label]) => {
    const matches = items.filter((t) => columnOf(t) === status);
    // The board returns the most recent closures first. List keeps the log.
    const rows = status === 'done' ? matches.slice(0, 10) : orderTasks(matches, order);
    return { status, label, rows, total: matches.length };
  });
}

// Only closed choices go into the fragment. No task ids or typed words.
export function taskView(sub, fallback = 'due') {
  const [name, query] = (sub ?? '').split('?');
  const params = new URLSearchParams(query);
  const board = name === 'board';
  const list = board ? params.get('list') : name;
  const choice = (choices, key) => choices.find(([value]) => value === params.get(key))?.[0];
  const whose = choice(WHO, 'whose');
  return {
    board, list: ['scheduled', 'working', 'waiting', 'done'].includes(list) ? list : 'actionable',
    now: params.get('now') === '1', whoseChosen: !!whose, whose: whose ?? (board ? 'both' : 'mine'),
    order: choice(ORDERS, 'order') ?? fallback,
  };
}

export function taskRoute(view) {
  const params = new URLSearchParams();
  if (view.board && view.list !== 'actionable') params.set('list', view.list);
  if (view.now) params.set('now', '1');
  if (view.whoseChosen) params.set('whose', view.whose);
  params.set('order', view.order);
  return `tasks/${view.board ? 'board' : view.list}?${params}`;
}

export function stateOf(t, questions, plan) {
  if (running(t)) return plan?.length ? 'working' : 'planning';
  if (questions?.length) return 'needs';
  if (t.stalled) return 'stalled';
  if (closed(t) || !t.session) return 'idle';
  const run = t.run;
  if (!run?.recorded) return 'unknown';
  if (QUIET_STOPS.includes(run.stop_cause)) return 'ready';
  return run.cut_short || run.ended_on_failed_call ? 'failed' : 'ready';
}
