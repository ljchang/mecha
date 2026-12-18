// The bell's logic, apart from the bell: what a notification says, where it
// opens, which ones are new enough to toast, and what the tab's title reads.
// Pure, so `test/notifications.mjs` can hold it to its rules without a page.
//
// **The words are this file's, never the run's.** A notification carries a
// name, a conclusion and pointers (`mecha-core/src/notification.rs`); the
// sentence is built here from closed words, so nothing a model wrote is read
// at a glance on the bell.

import { chatHref } from './question-resume.js';

// A conclusion the server names, or `unknown` — never `done` for a word a
// newer build wrote. `Object.hasOwn`, so an inherited name is not a word.
const SAYS = {
  'needs-you': 'needs you',
  blocked: 'was blocked',
  failed: 'failed',
  'delivery-failed': 'finished, but delivery failed',
  incomplete: 'did not finish',
  done: 'finished',
  stopped: 'was stopped',
  skipped: 'was skipped',
  unknown: 'ended, and how is not recorded',
};
export const conclusionOf = (word) => (Object.hasOwn(SAYS, word) ? word : 'unknown');

const KIND = { schedule: 'scheduled run', task: 'task', 'follow-up': 'follow-up' };
export const kindOf = (source) => (Object.hasOwn(KIND, source) ? KIND[source] : 'run');

const STARTER = {
  owner: 'started by you',
  manager: 'started by the manager',
  schedule: 'started by a schedule',
  'follow-up': 'started by a follow-up',
  unknown: 'starter unknown',
};
export const startedBy = (word) => (Object.hasOwn(STARTER, word) ? STARTER[word] : STARTER.unknown);

// "morning failed" — the owner's name for the run, then what happened.
export function sentence(item) {
  const name = typeof item?.name === 'string' && item.name.trim() ? item.name.trim() : 'a run';
  return `${name} ${SAYS[conclusionOf(item?.conclusion)]}`;
}

// Where a notification opens. A parked question is answered where questions
// are answered, whatever started the run: the run has ended, so its chat
// has no card for it. Anything else opens the run as its chat; with
// neither pointer, the list of runs.
export function hrefOf(item) {
  const session = typeof item?.session === 'string' ? item.session.trim() : '';
  if (typeof item?.question === 'string' && item.question.trim()) return '#tasks/jobs';
  return session ? chatHref(session) : '#tasks/background';
}

// What the shell holds: the last listing, or that it could not be read.
// `null` is "not heard yet", which the bell draws as no count at all — an
// unread count is a claim, and before the first event there is nothing to
// base one on.
export function shown(listing) {
  if (listing === null || listing === undefined) return { state: 'pending', items: [], unread: null };
  if (typeof listing.error === 'string') return { state: 'error', error: listing.error, items: [], unread: null };
  const items = Array.isArray(listing.items) ? listing.items.filter((i) => typeof i?.id === 'string') : [];
  const unread = Number.isInteger(listing.unread) && listing.unread >= 0 ? listing.unread : null;
  // Lines that did not parse make the count a lower bound, and it says so.
  const atLeast = Number.isInteger(listing.unreadable) && listing.unreadable > 0;
  // How many notifications the log held when this was read: what a clear
  // hands back, so it covers what was shown and nothing newer.
  const posted = Number.isInteger(listing.posted) && listing.posted >= 0 ? listing.posted : null;
  const waiting = Number.isInteger(listing.waiting) && listing.waiting > 0 ? listing.waiting : 0;
  return { state: 'ready', items, unread, waiting, atLeast, posted };
}

// The badge: nothing for zero or unknown, "9+" past nine.
export function badge(view) {
  if (view.state === 'error') return '!';
  // Lines that could not be read and nothing unread is not "nothing": it
  // is not known, and the badge says so.
  if (!view.unread) return view.atLeast ? '?' : '';
  const n = view.unread > 9 ? '9+' : String(view.unread);
  return view.atLeast ? `${n}+`.replace('++', '+') : n;
}

// Which items to toast: unread ones this page has not seen before. The first
// listing toasts nothing — it is what was already waiting when the page
// opened, and the badge says that; a toast is for something that just
// happened.
export function fresh(known, view) {
  if (view.state !== 'ready') return { known, toasts: [] };
  // What the first listing holds was already waiting when the page opened,
  // held or not: the badge says it, and it never toasts, at once or when
  // quiet hours end. A page opened at night would otherwise toast a week
  // of old alerts at once in the morning.
  if (known === null) return { known: new Set(view.items.map((i) => i.id)), toasts: [] };
  // An id that arrives held while the page is open is left unknown, so it
  // gets its one toast when hours open. Ids already announced stay known
  // through later quiet periods and reconnects.
  const ready = view.items.filter((i) => !i.held);
  const toasts = ready.filter((i) => !i.read && !known.has(i.id));
  return { known: new Set([...known, ...ready.map((i) => i.id)]), toasts };
}

// The tab's title, so a background tab shows there is something. The count
// goes in front, where a narrow tab still shows it.
export function titleWith(base, view) {
  const mark = badge(view);
  return mark ? `(${mark}) ${base}` : base;
}

// The body of a "mark all read": all, and how many this page was shown.
// A listing that did not say clears nothing by count, and the server then
// clears what it holds.
export function clearBody(view) {
  return view.posted === null || view.posted === undefined ? { all: true } : { all: true, posted: view.posted };
}

// "2 min ago", for the list. Coarse on purpose.
export function ago(at, now) {
  const then = Date.parse(at);
  if (Number.isNaN(then)) return '';
  const minutes = Math.max(0, Math.round((now - then) / 60_000));
  if (minutes < 1) return 'now';
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours} h ago`;
  return `${Math.round(hours / 24)} d ago`;
}
