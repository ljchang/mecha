// The chat header's **auto** chip (`ASSISTANT-FOLLOW-THROUGH-DESIGN.md` F7,
// and J2 for jobs): while on, the follow-ups and scheduled jobs this
// conversation proposes are accepted for the owner, also once it has read
// outside content (since 2026-12-07; a job proposed after that runs as
// having read it). Drafts are not covered — they always wait. The server
// owns the state (`POST /api/chat/{key}/auto`, the `auto` event, the
// transcript's `auto`); the chip only shows it.

import { isShown } from './features.js';

/**
 * The chip's words, its tooltip, and its pressed state. `jobs` is whether a
 * chat can propose a scheduled job here ({@link autoCoversJobs}): the
 * tooltip names exactly what the switch accepts, no more.
 */
export function autoChip(on, jobs = false, followUps = true) {
  const what = !jobs
    ? 'Follow-ups only'
    : followUps
      ? 'Follow-ups and scheduled jobs only'
      : 'Scheduled jobs only';
  return {
    label: on ? 'auto on' : 'auto off',
    pressed: on ? 'true' : 'false',
    title: on
      ? `${what}: what this chat proposes is accepted for you, also once the conversation has read outside content${jobs ? ' (a job proposed after that runs as having read it)' : ''}. Every draft still waits for you. Tap to turn off.`
      : `${what}: tap to have what this chat proposes accepted for you, also once the conversation has read outside content. Drafts always wait.`,
  };
}

/**
 * Whether proposed jobs are on, so auto covers them too (a part of
 * follow-ups). A registry with no such row — an older server, a fixture, a
 * list not loaded yet — is a no: the tooltip says what the switch accepts,
 * and a row nobody sent is not something it accepts.
 */
export function autoCoversJobs(rows) {
  return !!rows?.get('proposed_jobs') && isShown(rows, 'proposed_jobs');
}

/**
 * Whether the chip is offered at all: never in a memory or incognito chat
 * (no recorded conversation, so nothing to propose into), and not with
 * `[features] followups` off — a switch for what does not run promises it.
 * With follow-ups' own tool withheld and jobs still offered, the chip stays:
 * it is the only control over what such a chat proposes.
 */
export function autoOffered({ memoryIntent, incognito, rows }) {
  return !memoryIntent && !incognito && (isShown(rows, 'followups') || autoCoversJobs(rows));
}

/** The state after a server word: the event's or the transcript's, off when absent. */
export function autoFrom(value) {
  return value === true;
}
