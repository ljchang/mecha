import { PLAN_VIEW } from './question-resume.js';

// Keep the addresses used by Home, Slack and the bell. Only retired
// addresses need a rewrite, so Back can still name an individual run.
const MOVED = {
  jobs: 'autopilot/schedules',
  'jobs/new': 'autopilot/schedules/new',
  'tasks/background': 'autopilot',
  'tasks/workflows': 'autopilot/followups',
};

export function movedRoute(path) {
  if (Object.hasOwn(MOVED, path)) return MOVED[path];
  return path.startsWith('jobs/') ? MOVED.jobs : path;
}

export const workView = view => ['tasks', 'review', 'autopilot'].includes(view);
export const REVIEW_CHIPS = [
  ['Graph queue', 'review/graph'],
  ['Front door', 'review/frontdoor'],
  ['Proposals', 'review/rules'],
];
export const PROPOSAL_STORES = ['rules', 'entities', 'followups', 'proposedjobs', 'browses'];
export const REVIEW_PANES = ['graph', 'frontdoor', ...PROPOSAL_STORES];
export const reviewChip = sub => PROPOSAL_STORES.includes(sub) ? 'review/rules' : 'review/' + sub;

function decode(value) {
  try { return decodeURIComponent(value); } catch { return value; }
}

export function workRoute(view, sub, item, boardOn = true, runs, previous) {
  const list = boardOn ? 'list' : 'activity';
  if (view === 'review' && REVIEW_PANES.includes(sub)) return { tab: 'review', chip: reviewChip(sub) };
  if (view === 'review' || (view === 'tasks' && sub === 'jobs')) return { tab: 'activity', results: true };
  if (view === 'tasks') {
    const [pane, query] = (sub ?? '').split('?');
    const plan = pane === 'plan' && (item ? decode(item) : new URLSearchParams(query).get('id'));
    // The project filters use actionable with a query. PLAN_VIEW carries
    // a selection in memory and must reveal its project.
    const filtered = sub !== PLAN_VIEW && (pane !== 'actionable' || !query);
    const status = filtered && ['actionable', 'scheduled', 'working', 'waiting', 'done'].includes(pane) ? pane : undefined;
    return { tab: list, status, ask: plan ? 'question:' + plan : null };
  }
  if (sub === 'schedules' || sub === 'followups') {
    return { tab: 'schedules', schedule: sub === 'followups' ? sub : item };
  }
  if (!sub) return { tab: 'activity' };
  const field = sub === 'session' ? 'session' : sub === 'run' ? 'run_id' : null;
  const rows = runs ? [...runs.checks, ...runs.running, ...runs.waits, ...runs.finished] : [];
  const target = field ? rows.find(r => r[field] && r[field] === decode(item))?.key : decode(sub);
  // A thread link names the run. Only a bell tap follows its pending ask.
  // Stay on an open ask across a partial read. A complete read can close it.
  const retained = runs?.gaps?.length && previous?.target === target ? previous?.ask : null;
  const ask = !field && (runs?.targets.get(target) ?? retained);
  return { tab: ask ? list : 'activity', ask, target, missing: !rows.some(r => r.key === target) };
}
