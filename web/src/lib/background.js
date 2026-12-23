// The run feed's words: every unattended run in one place
// (docs/ASSISTANT-FOLLOW-THROUGH-DESIGN.md §Tasks → Background, ruling B1).
// The pane it was written for, Tasks → Jobs → Running now, was removed on
// 2026-12-21; Autopilot reads the same feed through these.
//
// GET /api/background supplies one section per run source, plus timers.
//
// Unknown is said, never zero: a section the server could not read is a line
// saying so, a state this build cannot name is `unknown` and never drawn as
// done, and a run whose taint was not recorded says so rather than looking
// clean.

import { conclusionOf } from './notifications.js';
import { chatHref } from './question-resume.js';

/// The assistant-run states, in words. A closed set: anything else is
/// `unknown`.
export const RUN_STATES = {
  running: { word: 'running now', cls: 'agent' },
  waiting: { word: 'waiting on you', cls: 'needs' },
  done: { word: 'done', cls: 'ready' },
  failed: { word: 'failed', cls: 'broke' },
  unknown: { word: 'state unknown', cls: 'broke' },
};

export const JOB_STATES = {
  running: { word: 'running', cls: 'agent' },
  ok: { word: 'ok', cls: 'ready' },
  failed: { word: 'failed', cls: 'broke' },
  unknown: { word: 'unknown', cls: 'broke' },
};

export const KIND_WORDS = { trigger: 'scheduled', follow_up: 'follow-up', task: 'task' };

/// A state as the view draws it: a known one, or `unknown` — never `done`
/// for something the server did not say was done.
export const runState = (s) => (Object.hasOwn(RUN_STATES, s) ? s : 'unknown');
export const jobState = (s) => (Object.hasOwn(JOB_STATES, s) ? s : 'unknown');

// A finished slot may have produced a partial or blocked answer. Keep the
// live state for a parked question that has since been answered or closed.
export function runBadge(row) {
  // A task that waits for an event asks nothing of the owner.
  if (row.conclusion === 'waiting' && !row.question) return { word: 'waiting', cls: 'agent' };
  const state = runState(row.state);
  if (state === 'running' && row.checking) return { word: 'checking', cls: 'agent' };
  if (state !== 'done' && state !== 'failed') return RUN_STATES[state];
  if (row.question_dismissed === true) return { word: 'question dismissed', cls: 'ready' };
  const end = conclusionOf(row.conclusion);
  if (end === 'done' || (end === 'needs-you' && row.question)) return RUN_STATES[state];
  if (end === 'unknown') return RUN_STATES.unknown;
  const cls = end === 'needs-you' ? 'needs' : end === 'stopped' ? 'ready' : 'broke';
  return { word: end.replaceAll('-', ' '), cls };
}

/// One section of the endpoint's body: `{rows}`, `{error}`, or
/// `{unavailable}`. A missing or malformed section is an error, because "the
/// server said nothing" is not "there is nothing".
export function sectionOf(body, key) {
  const s = body?.[key];
  if (Array.isArray(s?.rows)) {
    return { rows: s.rows, unreadable: s.unreadable ?? 0, truncated: !!s.truncated };
  }
  if (typeof s?.unavailable === 'string') return { unavailable: s.unavailable };
  if (typeof s?.error === 'string') return { error: s.error };
  return { error: 'the server gave no answer for this section' };
}

/// The taint badge a row carries: `outside` when third-party content was in
/// the run's conversation, `unknown` when nothing was recorded, `null` when
/// it was recorded clean.
export function taintBadge(row) {
  if (row?.taint == null) return 'unknown';
  return row.taint.untrusted ? 'outside' : null;
}

// Vocabulary used by the board cards in Tasks.svelte.

/// Who `waiting_on` names when the assistant has a task.
export const AGENT = 'mecha';
/// The statuses a task is disposed of in.
export const CLOSED_STATUSES = ['done', 'dropped'];
/// The stop causes a person, a question, or the process produced — never a
/// failure: `stopped` is a person, `parked` a question to the owner,
/// `shutdown` the process, and `interrupted` the older record that did not
/// say which.
export const QUIET_STOPS = ['interrupted', 'parked', 'stopped', 'shutdown'];

/// Newest first by when the run ended (or started, while it has not). A run
/// in flight or waiting with no time at all sorts to the top — it is about
/// now — and any other row with no time sorts last rather than pretending to
/// a date.
export function sortKey(row) {
  const at = Date.parse(row.finished_at ?? row.started_at ?? '');
  if (Number.isFinite(at)) return row.state === 'running' ? Infinity : at;
  return row.state === 'running' || row.state === 'waiting' ? Infinity : -Infinity;
}

/// Sort only the sections that answered. The page names the others.
export function assistantRows(body) {
  return ['triggers', 'follow_ups', 'tasks']
    .flatMap((k) => sectionOf(body, k).rows ?? [])
    .map((r) => ({ ...r, state: runState(r.state) }))
    .sort((a, b) => sortKey(b) - sortKey(a));
}

/// A time as a short relative phrase: `5m ago`, `in 2h`, `3d ago`, or
/// `never` for none. Relative, so the phone and the server need not agree on
/// a timezone to be read right.
export function when(iso, now = Date.now()) {
  if (iso == null) return 'never';
  const at = Date.parse(iso);
  if (!Number.isFinite(at)) return 'unknown';
  const d = at - now;
  const past = d < 0;
  const m = Math.round(Math.abs(d) / 60_000);
  if (m < 1) return past ? 'just now' : 'in under a minute';
  let span;
  if (m < 60) span = `${m}m`;
  else if (m < 48 * 60) span = `${Math.round(m / 60)}h`;
  else span = `${Math.round(m / (24 * 60))}d`;
  return past ? `${span} ago` : `in ${span}`;
}

/// A job's short name: the timer without its `mecha-` prefix and `.timer`.
export const jobName = (j) => String(j?.timer ?? '').replace(/^mecha-/, '').replace(/\.timer$/, '');

/// One job as one line: name · state · last · next.
export function jobLine(j, now = Date.now()) {
  const st = JOB_STATES[jobState(j?.state)].word;
  const bits = [jobName(j), st, `last ${when(j?.last_run, now)}`, `next ${when(j?.next_run, now)}`];
  if (j?.detail) bits.push(j.detail);
  return bits.join(' · ');
}

/// Where *Open chat* goes for a row: the chat route by session id (never a
/// chat key — question-resume.js says why), or null when the run names none.
export function openChatHref(row) {
  const s = typeof row?.session === 'string' ? row.session.trim() : '';
  return s ? chatHref(s) : null;
}


/** Whether the listing is short of what the stores hold: a section that
 *  errored, stopped at its cap or skipped lines. The task section counts
 *  only while the board is on. Off, the server answers it with the feature's
 *  sentence, and a part that is off is not a store that could not be read. */
export function partialRead(triggers, followUps, tasks, boardOn) {
  return [triggers, followUps, boardOn ? tasks : null].some(
    (s) => s?.error || s?.truncated || s?.unreadable,
  );
}
