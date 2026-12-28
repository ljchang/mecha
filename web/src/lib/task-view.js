import { AGENT, CLOSED_STATUSES, QUIET_STOPS, taintBadge } from './background.js';
import { byMine, compareDue, isJob } from './home-view.js';

// Mirror capture::is_harness_mail_name and mail_triage::REQUEST_TYPES.
// A generated name may lack either slot, or both.
const REQUEST_TYPES = new Set([
  'student-advising', 'letter', 'lab-application', 'meeting',
  'speaking', 'review', 'grant-support', 'data-request',
]);

export function isHarnessMailName(name) {
  if (typeof name !== 'string') return false;
  const match = /^Mail(?: from ([^ ]+))?(?: on (\d{4}-\d{2}-\d{2}))?(?: \(([a-z-]+)\))?$/.exec(name);
  if (!match) return false;
  const [, address, day, kind] = match;
  if (address) {
    if (address.length > 254) return false;
    const [local, domain, extra] = address.split('@');
    if (!local || !domain || extra !== undefined) return false;
    if (local.split('.').some((part) => !/^[a-z0-9!#$%&'*+/=?^_`{|}~-]+$/.test(part))) return false;
    if (domain.split('.').some((part) => !/^[a-z0-9-]+$/.test(part) || part.startsWith('-') || part.endsWith('-'))) return false;
  }
  if (day) {
    const date = new Date(day + 'T00:00:00Z');
    if (Number.isNaN(date.getTime()) || date.toISOString().slice(0, 10) !== day) return false;
  }
  return !kind || REQUEST_TYPES.has(kind);
}

// Display only. Keep the row (and every action sent to the board) unchanged.
export function taskTitle(t) {
  const source = t.captured_from;
  if (source?.kind === 'mail' && typeof source.label === 'string' && isHarnessMailName(t.name)) {
    // Mirror title::is_format_char: no bidi or zero-width marks in a title.
    const title = source.label
      .replace(/[\u00ad\u061c\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff\u{e0001}\u{e0020}-\u{e007f}]/gu, '')
      .replace(/\p{Cc}/gu, ' ').trim();
    if (title) return { title, secondary: t.name };
  }
  return { title: t.name ?? '', secondary: null };
}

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

const replyOwed = t => t.captured_from?.kind === 'mail' && t.reply_owed?.task && t.reply_owed.task === t.id;

// Mirror capture::lane_of for moves and as a second check on server offers.
export function defaultLane(t) {
  const mail = t.captured_from?.kind === 'mail';
  if (replyOwed(t)) {
    if (t.reply_owed.closing === 'unknown') return 'yours';
    const waiting = !t.reply_owed.returned || (t.reply_owed.returned === 'late' && !t.reply_owed.ready);
    return waiting && ['mecha', 'shared'].includes(t.lane) ? t.lane : 'yours';
  }
  if (t.shape === 'look-up' && !mail) return 'mecha';
  if (['reach-someone', 'assemble-and-draft', 'decide', 'wait-for'].includes(t.shape) && (!mail || isHarnessMailName(t.name))) return 'shared';
  return 'yours';
}

export function canOffer(t, lane = defaultLane(t)) {
  if (t.shape === 'wait-for' && !replyOwed(t) && (t.status === 'waiting' || t.waiting_on || waitOf(t))) return false;
  return lane !== 'yours' && t.lane === lane
    && ['working', 'next', 'inbox', 'scheduled', 'waiting'].includes(t.status)
    && t.session == null && t.run == null && t.waiting_on !== AGENT;
}

export function readingOf(t) {
  const shape = t.shape == null ? '' : SHAPES.some(([key]) => key === t.shape) ? t.shape : 'unknown';
  const mine = t.lane !== 'mecha' && t.lane !== 'shared';
  const lane = defaultLane(t);
  let move = null;
  if (shape && !mine) move = { label: 'Keep it mine', lane: 'yours' };
  else if (lane === 'shared') move = { label: 'Share with mecha', lane };
  else if (lane === 'mecha') move = { label: 'Hand to mecha', lane };
  return {
    shape,
    chip: !shape ? null : mine ? 'Yours' : t.lane === 'shared' ? 'Shared' : "mecha's",
    move,
    offer: typeof t.offer === 'string' && canOffer(t, lane) ? t.offer : null,
  };
}

export function columnOf(t) {
  if (running(t) || t.status === 'working') return 'working';
  if (t.status === 'dropped') return null;
  return t.status === 'done' ? 'done' : 'next';
}

export function commentAction(t, questions, { planning = false } = {}) {
  if (planning) return 'plan';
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

// Activity reads only the states, even when the step words are visible.
export function planSummary(plan) {
  if (!plan?.length) return null;
  const parts = [];
  for (const [status, label] of [['completed', 'done'], ['in_progress', 'in progress'], ['pending', 'to do']]) {
    const count = plan.filter((item) => item.status === status).length;
    if (count) parts.push(`${count} ${label}`);
  }
  const total = `${plan.length} ${plan.length === 1 ? 'step' : 'steps'}`;
  return parts.length ? `${total}: ${parts.join(', ')}` : total;
}

// A cached plan belongs to one conversation. A task whose run started
// again must not draw the earlier steps under the new run's reading.
export function cachedPlan(plans, t) {
  const cached = plans?.[t.id];
  return t.session && cached?.session === t.session ? cached : undefined;
}

function wordsGate(badge, revealed, { live, stored } = {}) {
  if (badge === null) return { badge, warning: null, show: true };
  let warning;
  if (stored) {
    warning = badge === 'outside'
      ? 'An earlier run on this task read outside content. These steps may carry someone else’s instructions.'
      : 'mecha cannot tell what the runs that wrote these steps read.';
  } else if (badge === 'outside') {
    warning = 'This run read outside content. These steps may carry someone else’s instructions.';
  } else {
    warning = live
      ? 'This run is still going, and mecha has not yet recorded what it read.'
      : 'mecha cannot tell what this run read.';
  }
  return { badge, warning, show: revealed?.badge === badge };
}

export function planReveal(t, plan, badge) {
  const { source, generation, revision, plan_revision } = plan;
  return { session: t.session, source, badge, generation, revision, plan_revision };
}

// A poll can replace the list without changing the conversation or warning.
export function planGate(t, revealed, plan) {
  const source = plan?.source ?? 'transcript';
  const stored = source === 'stored';
  const same = revealed?.session === t.session && (revealed?.source ?? 'transcript') === source
    && (!stored || (revealed.generation === plan.generation && revealed.revision === plan.revision
      && revealed.plan_revision === plan.plan_revision));
  const badge = stored
    ? plan.taint === 'clean' ? null : plan.taint === 'outside' ? 'outside' : 'unknown'
    : taintBadge(t.run);
  return wordsGate(badge, same ? revealed : null, { stored, live: running(t) });
}

export function needsNotesReview(t) {
  return !!t.notes && t.notes_confirmed === false;
}

// Only the loaded proposal can be approved. The warning stays above it.
export function proposalGate(q) {
  const badge = q.tainted === false ? null : q.tainted === true ? 'outside' : 'unknown';
  const { steps, questions } = q.plan ?? {};
  const line = text => typeof text === 'string' && !!text.trim();
  const show = !!q.id && q.kind === 'plan' && Array.isArray(steps) && steps.length > 0
    && steps.every(step => line(step?.text))
    && Array.isArray(questions) && questions.every(line);
  return { ...wordsGate(badge), show };
}

export function planAnswers(q, drafts) {
  return q.plan.questions.map((_, index) => drafts[q.id]?.[index] ?? '');
}

export function approvalLabel(answers) {
  return answers.some(text => !text.trim()) ? 'Approve, mecha decides the rest' : 'Approve plan';
}

export const shortDay = (iso) => {
  const at = new Date(iso);
  return Number.isNaN(at.getTime()) ? 'an unknown date'
    : at.toLocaleString([], { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
};

// What an open wait is for, in this file's words. The model's own line about
// what it does next is separate, because it can carry outside text.
// A word this page does not know is said, never drawn as a plain wait.
export function waitOf(t, reveal) {
  const w = t?.wait;
  if (!w || !['waiting', 'expired'].includes(w.state)) return null;
  const badge = w.taint?.untrusted === false ? null : w.taint?.untrusted === true ? 'outside' : 'unknown';
  const hidden = !!badge && !(w.id && reveal?.id === w.id && reveal.badge === badge);
  const check = w.kind === 'check';
  const reply = w.kind === 'reply' && typeof w.from === 'string' && w.from.length > 0;
  const pending = reply && w.waiting_on_release;
  const people = w.kind === 'reply' && w.people;
  const draft = reply && typeof w.what === 'string' && /^[a-zA-Z0-9_-]{1,80}$/.test(w.what)
    ? (pending ? `#drafts/${w.what}` : `/api/outbox/${w.what}`) : null;
  const target = w.kind === 'date'
    ? (typeof w.what === 'string' && Number.isFinite(Date.parse(w.what))
      ? new Date(w.what).toLocaleString([], { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit', timeZoneName: 'short' })
      : 'an unknown date')
    : w.kind === 'task' ? `“${w.what_name || w.what}” to be done`
    : pending ? `you to send the mail to ${w.from}`
    : reply ? `a reply from ${w.from}`
    : check ? hidden ? 'a check mecha wrote to change' : `a change in: ${w.what}`
    : 'something this page cannot name';
  return {
    line: people || (reply && !pending && w.release_problem ? `Cannot watch for a reply from ${w.from}` : `Waiting for ${target}`),
    check, hidden, draft, pending,
    program: check && typeof w.program === 'string' && w.program.trim() ? w.program : null,
    when: w.kind === 'date' || people || pending || w.release_problem ? null : `since ${shortDay(w.since)} · ${w.state === 'expired' ? 'asked you' : `asks you ${shortDay(w.deadline)}`}`,
    trouble: w.release_problem || (w.checked?.result === 'cannot_check' ? `mecha could not check this at ${shortDay(w.checked.at)}.` : null),
    then: typeof w.then === 'string' && w.then.trim() ? w.then : null,
    badge,
  };
}

// The outbox also includes sources. Show only what the owner released.
export function sentDraftText(id, detail) {
  if (detail?.id !== id || detail.status !== 'sent' || typeof detail.body !== 'string'
      || !['mail_reply', 'mail_send'].includes(detail.tool?.split('__').at(-1))) return null;
  return detail.body;
}

export function stateOf(t, questions, plan) {
  if (running(t)) return plan?.items?.length && !plan.earlier ? 'working' : 'planning';
  if (questions?.length) return 'needs';
  if (t.stalled) return 'stalled';
  if (!closed(t) && waitOf(t)) return 'waiting';
  if (closed(t) || !t.session) return 'idle';
  const run = t.run;
  if (run?.started_by === 'manager' && ['failed', 'blocked', 'incomplete'].includes(run.conclusion)) return 'failed';
  if (!run?.recorded) return 'unknown';
  if (QUIET_STOPS.includes(run.stop_cause)) return 'ready';
  return run.cut_short || run.ended_on_failed_call ? 'failed' : 'ready';
}

/**
 * Whether a keydown opens the capture sheet: `n` alone while not typing, or
 * ⌘N anywhere on the board. A browser keeps ⌘N for a new window and rarely
 * hands it to a page, so `n` is the key that always works. Ctrl+N counts only
 * outside a text box: on a Mac it moves the cursor down a line in one.
 */
export function capturesTask(e, typing) {
  if (!e || e.repeat || e.altKey || e.shiftKey) return false;
  if ((e.key ?? '').toLowerCase() !== 'n') return false;
  return e.metaKey ? true : !typing;
}

/**
 * The due date a capture sends: the one typed in the Due box, else the one
 * read out of the sentence unless its chip was dismissed, else none. The box
 * wins because typing there is the more deliberate act, and the server sends
 * on whatever arrives without reading the name again.
 */
export function captureDue(typed, when, dismissed) {
  return (typed ?? '').trim() || (!dismissed && when?.due) || null;
}

/**
 * What a keydown does while the capture sheet is open: Esc closes it, ↵ in
 * one of its boxes captures, and anything else is left alone. ↵ on a button
 * is that button's, or ↵ on Cancel would capture.
 */
export function sheetAction(e, busy) {
  if (e?.key === 'Escape') return 'close';
  if (e?.key === 'Enter' && !e.isComposing && !busy && e.target?.closest?.('.sheet input')) return 'capture';
  return null;
}

/** How many tag chips the capture sheet shows at once. */
export const TAG_CHOICES = 8;

/**
 * The tags the capture sheet offers: every `context` on the board, closed
 * tasks included, most used first, then by name. A task holds one, so each
 * value is one choice. `typed` narrows them to the tags that contain it, and
 * the tag already in the box is not offered back.
 */
export function tagChoices(items, typed = '') {
  const count = new Map();
  for (const t of items ?? []) {
    const tag = typeof t?.context === 'string' ? t.context.trim() : '';
    if (tag) count.set(tag, (count.get(tag) ?? 0) + 1);
  }
  const want = (typed ?? '').trim().toLowerCase();
  return [...count]
    .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
    .map(([tag]) => tag)
    .filter((tag) => tag.toLowerCase().includes(want) && tag.toLowerCase() !== want)
    .slice(0, TAG_CHOICES);
}
