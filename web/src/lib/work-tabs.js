// Which sub-tab of the one Tasks tab a route lands on (owner's ruling,
// 2026-12-01: the Tasks and Review tabs merge into To do · Review · Outbox).
//
// **No link changes.** Both views keep their hashes — `#tasks/waiting`,
// `#review/outbox`, `#review/graph`, the server's proposal links, Home's
// queue cards — and this table decides where each lands inside the merged
// tab. Rewriting ~20 links across the app and the server would be the risky
// way; reading them is not.
//
//   #tasks, #tasks/<actionable|scheduled|waiting|done>  → To do
//   #tasks/jobs                                          → Review · Agent jobs
//   #tasks/<workflows|background>                        → Review · Running now
//   #review/outbox, #review                              → Outbox
//   #review/<graph|frontdoor|harness|rules|…>            → Review · that queue

/** Sub-routes of `tasks` that belong to Review rather than To do. */
export const REVIEW_TASK_SUBS = ['jobs', 'workflows', 'background'];

/** 'todo' | 'review' | 'outbox' for a route. */
/** Review's panes other than the outbox (Review.svelte's `panes`). */
export const REVIEW_PANES = ['graph', 'frontdoor', 'harness', 'rules', 'entities', 'followups'];

export function workTab(view, sub) {
  // An unknown pane is the Outbox, as Review.svelte itself falls back — so a
  // stale `#review/xyz` lights the tab it actually shows.
  if (view === 'review') return REVIEW_PANES.includes(sub) ? 'review' : 'outbox';
  return REVIEW_TASK_SUBS.includes(sub) ? 'review' : 'todo';
}

/** The Review chips, in order: [label, route, feature or null]. */
export const REVIEW_CHIPS = [
  ['Agent jobs', 'tasks/jobs', null],
  ['Graph queue', 'review/graph', 'graph'],
  ['Front door', 'review/frontdoor', 'frontdoor'],
  ['Proposals', 'review/harness', null],
  ['Running now', 'tasks/background', null],
];

/** The proposal stores, which all live under the one Proposals chip. */
const PROPOSAL_STORES = ['harness', 'rules', 'entities', 'followups'];

/** Which Review chip a route lights, by its route. */
export function reviewChip(view, sub) {
  if (view === 'review' && PROPOSAL_STORES.includes(sub)) return 'review/harness';
  if (view === 'tasks' && sub === 'workflows') return 'tasks/background';
  return `${view}/${sub}`;
}
