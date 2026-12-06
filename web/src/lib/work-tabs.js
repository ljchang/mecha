// Which sub-tab of the one Tasks tab a route lands on (owner's ruling,
// 2026-12-01: the Tasks and Review tabs merge into To do · Review · Outbox;
// 2026-12-02, J4: a fourth, Jobs, for what is set up to run on its own).
//
// **No link changes.** Both views keep their hashes — `#tasks/waiting`,
// `#review/outbox`, `#review/graph`, the server's proposal links, Home's
// queue cards — and this table decides where each lands inside the merged
// tab. Rewriting ~20 links across the app and the server would be the risky
// way; reading them is not.
//
//   #tasks, #tasks/<actionable|scheduled|waiting|done>  → To do
//   #tasks/jobs                                          → Review · Results
//   #jobs, #jobs/new                                     → Jobs · Scheduled
//   #tasks/background                                    → Jobs · Running now
//   #tasks/workflows                                     → Jobs · Workflows
//   #review/outbox, #review                              → Outbox
//   #review/<graph|frontdoor|harness|rules|…>            → Review · that queue

/** Sub-routes of `tasks` that belong to Review rather than To do — Tasks.svelte's
 *  JOBS, pinned against it by test/work-tabs.mjs. */
export const REVIEW_TASK_SUBS = ['jobs'];

/** Sub-routes of `tasks` that belong to Jobs — Tasks.svelte's WORKFLOWS and
 *  BACKGROUND, its own views that are not filters over the board. */
export const JOBS_TASK_SUBS = ['workflows', 'background'];

/** Review's panes other than the outbox (Review.svelte's `panes`). */
export const REVIEW_PANES = ['graph', 'frontdoor', 'harness', 'rules', 'entities', 'followups', 'proposedjobs'];

/** 'todo' | 'review' | 'outbox' | 'jobs' for a route. */
export function workTab(view, sub) {
  if (view === 'jobs') return 'jobs';
  if (view === 'tasks' && JOBS_TASK_SUBS.includes(sub)) return 'jobs';
  // An unknown pane is the Outbox — the old Review tab's default — so a
  // stale `#review/xyz` lands on, and lights, the Outbox tab.
  if (view === 'review') return REVIEW_PANES.includes(sub) ? 'review' : 'outbox';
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
  ['Proposals', 'review/harness'],
];

/** The Jobs chips, in order: [label, route]. Running now and Workflows
 *  keep their old hashes, so every link to them still lands. */
export const JOBS_CHIPS = [
  ['Scheduled', 'jobs'],
  ['Running now', 'tasks/background'],
  ['Workflows', 'tasks/workflows'],
];

/** Which Jobs chip a route lights. */
export function jobsChip(view, sub) {
  return view === 'jobs' ? 'jobs' : `${view}/${sub}`;
}

/** The proposal stores, which all live under the one Proposals chip. */
// Pinned against Review.svelte by test/work-tabs.mjs, so a new store lights
// its chip or fails the test.
export const PROPOSAL_STORES = ['harness', 'rules', 'entities', 'followups', 'proposedjobs'];

/** Which Review chip a route lights, by its route. */
export function reviewChip(view, sub) {
  if (view === 'review' && PROPOSAL_STORES.includes(sub)) return 'review/harness';
  return `${view}/${sub}`;
}
