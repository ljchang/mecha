// Which sub-tab of the one Tasks tab a route lands on (owner's ruling,
// 2026-12-01: the Tasks and Review tabs merge into To do · Review · Outbox;
// 2026-12-14, D4: Drafts moves to Mail; 2026-12-21: the Jobs sub-tab is
// gone, its three panes now in Autopilot).
//
// Both views keep their hashes — `#tasks/waiting`,
// `#review/graph`, the server's proposal links, Home's
// queue cards — and this table decides where each lands inside the merged
// tab. Rewriting ~20 links across the app and the server would be the risky
// way; reading them is not.
//
//   #tasks, #tasks/<actionable|scheduled|waiting|done>  → To do
//   #tasks/jobs                                          → Review · Results
//   #review, #review/<unknown>                           → Review · Results
//   #review/<graph|frontdoor|rules|…>                    → Review · that queue
//
// The Jobs sub-tab's hashes still land, in Autopilot (`movedRoute`):
//
//   #jobs               → #autopilot/schedules
//   #jobs/new           → #autopilot/schedules/new
//   #tasks/background   → #autopilot
//   #tasks/workflows    → #autopilot/followups

/** Sub-routes of `tasks` that belong to Review rather than To do — Tasks.svelte's
 *  JOBS, pinned against it by test/work-tabs.mjs. */
export const REVIEW_TASK_SUBS = ['jobs'];

const MOVED = {
  jobs: 'autopilot/schedules',
  'jobs/new': 'autopilot/schedules/new',
  'tasks/background': 'autopilot',
  'tasks/workflows': 'autopilot/followups',
};

/** Where a hash of the retired Jobs sub-tab lands now; any other path as it is. */
export function movedRoute(path) {
  if (Object.hasOwn(MOVED, path)) return MOVED[path];
  return path.startsWith('jobs/') ? MOVED.jobs : path;
}

/** Review's panes (Review.svelte's `panes`). */
export const REVIEW_PANES = ['graph', 'frontdoor', 'rules', 'entities', 'followups', 'proposedjobs', 'browses'];

/** 'todo' | 'review' for a route. */
export function workTab(view, sub) {
  if (view === 'review') return 'review';
  return REVIEW_TASK_SUBS.includes(sub) ? 'review' : 'todo';
}

/**
 * The Review chips, in order: [label, route]. Which feature a chip needs is
 * read from `features.js` (`featureFor`, its `PANE_FEATURE` table) and never
 * written here: a feature id spelled out in a second place escapes the Rust
 * guard that checks every id the web app names (found in review of #934).
 */
export const REVIEW_CHIPS = [
  ['Results', 'tasks/jobs'],
  ['Graph queue', 'review/graph'],
  ['Front door', 'review/frontdoor'],
  ['Proposals', 'review/rules'],
];

/** The proposal stores, which all live under the one Proposals chip. */
// Pinned against Review.svelte by test/work-tabs.mjs, so a new store lights
// its chip or fails the test.
export const PROPOSAL_STORES = ['rules', 'entities', 'followups', 'proposedjobs', 'browses'];

/** Which Review chip a route lights, by its route. */
export function reviewChip(view, sub) {
  // Results is first and opens even with the board off. A stale link
  // must light the same chip as the page it draws.
  if (view === 'review' && !REVIEW_PANES.includes(sub)) return REVIEW_CHIPS[0][1];
  if (view === 'review' && PROPOSAL_STORES.includes(sub)) return 'review/rules';
  return `${view}/${sub}`;
}
