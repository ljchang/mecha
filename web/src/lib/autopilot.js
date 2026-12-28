import { askGaps, askKey, questionsOf } from './asks.js';
import { projectName } from './projects.js';
import { runBadge, runState, sectionOf } from './background.js';
import { conclusionOf, shown } from './notifications.js';
import { toolPhrase } from './persona.js';
import { isHarnessMailName } from './task-view.js';

const interrupts = new Set(['needs-you', 'blocked', 'failed', 'delivery-failed', 'incomplete']);
const sources = { triggers: 'Schedules', follow_ups: 'Follow-ups', tasks: 'Tasks' };
export const RECENT = 5;
const starters = { schedule: 'scheduled', owner: 'manual', manager: 'started by mecha', 'follow-up': 'follow-up' };
export const starterLabel = word => Object.hasOwn(starters, word) ? starters[word] : 'starter unknown';

// A session can hold several follow-ups and several delegations of a task.
export function runKey(r) {
  if (r.kind === 'follow_up') return `follow-up:${r.workflow}`;
  if (r.kind === 'trigger') return `schedule:${r.name}:${Date.parse(r.started_at)}`;
  if (r.run_id) return `task:${r.run_id}`;
  return `task-row:${r.task}:${r.session}:${r.finished_at ?? r.question ?? r.state}`;
}

function noticeFor(row, items) {
  if (row.kind !== 'task' || row.run_id) return items.find((n) => n.id === runKey(row));
  // Older rows can lack the latest delegation’s run id.
  // The newest post for that task and transcript can name it. Never look
  // past a read post for an older unread one in the same conversation.
  if (!row.task || !row.session || row.state === 'running') return;
  const n = items.find((n) => n.source === 'task' && n.name === row.task && n.session === row.session);
  if (!n || n.conclusion !== row.conclusion) return;
  if (row.question) return n.question === row.question ? n : undefined;
  // For a failed turn the workflow writes its finish after posting.
  if (row.state !== 'failed' && Date.parse(n.at) < Date.parse(row.finished_at)) return;
  return n;
}

function fallbackTitle(r) {
  if (r.kind === 'follow_up') return r.workflow ? `Follow-up ${r.workflow.split('-').at(-1)}` : 'Follow-up';
  return r.task ? `Task ${r.task}` : 'Parked question';
}

// A follow-up's name is the proposal's text. Keep it out of the list and
// search, just like mail_title and the run's summary, detail and answer.
function listName(row) {
  if (row.kind !== 'trigger' && row.kind !== 'task') return '';
  return typeof row.name === 'string' ? row.name.trim() : '';
}

export function finishedTitle(row) {
  return listName(row) || fallbackTitle(row);
}

export function scheduleNames(rows) {
  return [...new Set(rows.filter(r => r.kind === 'trigger' && r.name).map(r => r.name))].sort();
}

// A target can arrive before its run. Once found, a missing poll or a
// move between sections must not replay the bell tap.
export function bellTargetTracker() {
  let last;
  return (target, destination) => {
    if (!target) last = null;
    if (!target || !destination || target === last) return false;
    last = target;
    return true;
  };
}

// First match wins. A send is staged, so it reads as drafting.
const LIVE = [
  [/^mail_(reply|send|forward)$/, 'drafting mail'],
  [/^mail_/, 'reading mail'],
  [/^calendar_(create|update|delete|hold)/, 'changing the calendar'],
  [/^calendar_/, 'reading the calendar'],
  [/^kg_task_(create|update)$/, 'updating tasks'],
  [/^kg_task_list$/, 'reading tasks'],
  [/^kg_(upsert|verdict)$/, 'saving to notes'],
  [/^kg_/, 'searching notes'],
  [/^(docs|sheets|slides)_(list|read)$|^document_read$/, 'reading a document'],
  [/^(docs|sheets|slides)_/, 'working on a document'],
  [/^fs_(list|search)$/, 'looking through files'],
  [/^fs_(write|edit)$/, 'writing a file'],
  [/^(web_open|http_fetch|browse\w*)$/, 'reading a web page'],
  [/^(code|shell)$/, 'running code'],
  [/^todo$/, 'updating its steps'],
];

function livePhrase(tool) {
  // A server's tools carry its name in front, as mail__mail_search.
  const bare = String(tool).split('__').at(-1);
  return toolPhrase(bare) ?? LIVE.find(([name]) => name.test(bare))?.[1] ?? 'using a tool';
}

export function liveLine(live) {
  if (!Number.isInteger(live?.turn)) return '';
  const doing = live.tool == null ? 'thinking' : livePhrase(live.tool);
  const more = Number.isInteger(live.more) && live.more > 0 ? ` and ${live.more} more` : '';
  return `turn ${live.turn} · ${doing}${more}`;
}

export function resultLine(r) {
  if (r.questions.length) return r.questions.length === 1 ? 'One question is open.' : `${r.questions.length} questions are open.`;
  if (r.question_dismissed === true) return 'You dismissed the question.';
  if (r.state === 'running') {
    if (r.checking) return 'Checking for a change';
    return liveLine(r.live) || 'In progress';
  }
  if (r.conclusion === 'waiting') return 'It stopped to wait for something. The task’s card says what.';
  if (r.quiet) return 'nothing to report';
  if (r.retry_at) return `No model reply. Trying again at ${new Date(r.retry_at).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}.`;
  if (r.state === 'waiting') return 'Could not confirm whether the question is still open.';
  if (r.state === 'unknown') return 'How the run ended is unknown.';
  if (r.question && r.state === 'done') return 'The question is closed.';
  return {
    // Also how a run that parked a question ends, and the row drops the
    // question once it is closed, so this cannot say which.
    'needs-you': 'It asked a question or staged a draft for review.',
    blocked: 'The run could not carry out a requested action.',
    failed: 'The run failed to produce an answer.',
    'delivery-failed': 'The result did not reach its destination.',
    incomplete: 'The run ended early. Its work may be partial.',
    stopped: 'A person stopped the run.',
    done: r.session ? 'The result is in the chat.' : 'The run finished.',
    skipped: 'The schedule skipped this time.',
    unknown: 'How the run ended is unknown.',
  }[conclusionOf(r.conclusion)];
}

function time(r) {
  const at = Date.parse(r.questions?.[0]?.asked_at ?? r.finished_at ?? r.started_at);
  return Number.isFinite(at) ? at : -Infinity;
}

// A parked run keeps its conclusion even after a dismissal. It can still
// be found under Problems, but it should no longer raise a warning.
const SETTLED = new Set(['done', 'stopped', 'skipped', 'waiting']);

function severity(row) {
  if (row.conclusion === 'failed') return 5;
  if (row.conclusion === 'delivery-failed') return 4;
  if (row.conclusion === 'incomplete') return 3;
  if (row.conclusion === 'blocked') return 2;
  if (row.state === 'failed') return 5;
  if (row.conclusion === 'needs-you') return 1;
  // An outcome this page does not know is not a clean one: it is found
  // under Problems, beside the red "state unknown" its row shows.
  return SETTLED.has(row.conclusion) ? 0 : 1;
}

function priority(row) {
  if (row.question_dismissed || (row.question && row.conclusion === 'needs-you')) return 0;
  return severity(row);
}

// RunRow.name is the trigger store key. Other kinds never fold.
function groupKey(row) {
  return row.kind === 'trigger' && row.name ? `trigger:${row.name}` : row.key;
}

// A fold can belong to a schedule or to one of its individual attempts.
// Use the whole feed so filtering or hiding older groups keeps both.
export function pruneOpenRows(openRows, finished) {
  if (!openRows.size) return;
  const keys = new Set();
  for (const row of finished) {
    keys.add(groupKey(row));
    keys.add(row.key);
  }
  for (const key of openRows) if (!keys.has(key)) openRows.delete(key);
}

function filterRuns(rows, { outcome, schedule, query = '' }) {
  const term = query.trim().toLowerCase();
  return rows.filter(row => {
    if (schedule && (row.kind !== 'trigger' || row.name !== schedule)) return false;
    if (term && row.kind === 'task' && isHarnessMailName(row.name)) return false;
    if (term && !listName(row).toLowerCase().includes(term)) return false;
    if (outcome === 'Problems') return row.state !== 'running' && severity(row) > 0;
    if (outcome === 'Done') return row.state === 'done' && row.conclusion === 'done';
    return true;
  });
}

// Filter individual runs first so a matching earlier attempt can lead its group.
export function finishedView(rows, { outcome = 'All', schedule = '', query = '', expanded = false } = {}) {
  const term = query.trim().toLowerCase();
  const active = !!(term || schedule || outcome !== 'All');
  const matches = filterRuns(rows, { outcome, schedule, query });
  const byKey = new Map();
  for (const row of matches.sort((a, b) => time(b) - time(a))) {
    const key = groupKey(row);
    if (!byKey.has(key)) byKey.set(key, { key, rows: [], worst: null });
    const group = byKey.get(key);
    // Reading the bell need not read the result. Without either mark,
    // don't assume the owner has seen a failure.
    const seen = row.result?.unread === false || (!row.result && row.notice?.read === true);
    if (!seen && priority(row) > (group.worst ? priority(group.worst) : 0)) group.worst = row;
    group.rows.push(row);
  }
  // Map insertion order breaks ties by the newest matching run.
  const problem = group => !!group.worst || priority(group.rows[0]) > 0;
  const groups = [...byKey.values()].sort((a, b) => Number(problem(b)) - Number(problem(a)));
  const older = active ? 0 : groups.slice(RECENT).reduce((sum, group) => sum + group.rows.length, 0);
  return { groups: older && !expanded ? groups.slice(0, RECENT) : groups, older, active, count: matches.length };
}

const MARKER_LAG_MS = 2000;
function sameStart(record, marker) {
  const lag = Date.parse(marker.started_at) - Date.parse(record.started_at);
  return record.name === marker.name && lag >= 0 && lag < MARKER_LAG_MS;
}

// Quiet hours move unread alerts into waiting. Both belong on the page.
export function hasMoreUnread(listing) {
  if (!Array.isArray(listing?.items)) return false;
  const total = (listing.unread ?? 0) + (listing.waiting ?? 0);
  return total > listing.items.filter((n) => !n.read).length;
}

export function runsOf(body, questions, listing, boardOn = true, projects) {
  const notices = shown(listing);
  const { items, state, unread, atLeast } = notices;
  const gaps = [];
  const needs = [], running = [], waits = [], finished = [];
  const remaining = new Map((questions ?? []).map((q) => [q.id, q]));
  if (body?.results_error) gaps.push('Some results may have the wrong unread status.');
  if (!questions) gaps.push('Questions could not be read.');
  if (state === 'pending') gaps.push('Checking notifications…');
  else if (state === 'error' || unread === null) gaps.push('Notifications could not be read.');
  else if (atLeast || hasMoreUnread(notices)) gaps.push('Only some notifications could be read.');

  for (const [key, label] of Object.entries(sources)) {
    if (key === 'tasks' && !boardOn) continue;
    const section = sectionOf(body, key);
    if (!section.rows || section.unreadable) gaps.push(`${label} could not be read in full.`);
    if (section.truncated) gaps.push(`${label} were cut short.`);
    // A scheduled run that ends between the server's two reads is both a
    // live marker and a ledger row in one answer. The two stamp their own
    // starts, the marker a moment after the record, so they are matched by
    // name and by starts that close together, never by key. `fire` stamps
    // the record before it marks the run, so the marker is the later one. A later run of
    // the same schedule starts well outside that window and is kept.
    const ended = key === 'triggers' ? section.rows?.filter((r) => r.state !== 'running') ?? [] : [];
    for (const raw of section.rows ?? []) {
      if (raw.state === 'running' && ended.some((e) => sameStart(e, raw))) continue;
      const r = { ...raw, state: runState(raw.state), questions: [] };
      if (r.kind === 'trigger') r.project = projectName(projects, r.project_id);
      r.notice = noticeFor(r, items);
      r.key = r.notice?.id ?? runKey(r);
      // A single turn can park several questions. Only one rides on
      // RunRow, and a shared chat by itself proves no match.
      for (const q of remaining.values()) {
        if (q.id === r.question || q.id === r.notice?.question || (r.task && q.task === r.task && q.session === r.session)) {
          r.questions.push(q);
          remaining.delete(q.id);
        }
      }
      if (r.questions.length) {
        r.state = 'waiting';
        r.session ??= r.questions[0].session;
        needs.push(r);
      } else if (r.state === 'running') {
        running.push(r);
      } else if (r.conclusion === 'waiting' && r.state === 'waiting') {
        waits.push(r);
      } else if (r.question || r.notice?.question || r.state === 'waiting') {
        // The open list wins a race with the background poll. A closed
        // question must not come back just because its alert is unread.
        if (questions && (r.question || r.notice?.question)) {
          r.question ??= r.notice?.question;
          if (r.state === 'waiting') r.state = 'done';
        } else if (r.state === 'waiting' && questions) {
          gaps.push('A waiting run has no question to show.');
        }
        // Still waiting here means the question could not be shown: the
        // store was unread, or the run recorded none. Either way a person
        // may be what it waits on, so it stays where they look.
        (r.state === 'waiting' ? needs : finished).push(r);
      } else if (interrupts.has(r.conclusion) && r.notice?.read === false) {
        needs.push(r);
      } else {
        finished.push(r);
      }
    }
  }

  // Questions do not expire with the seven-day run list. The question
  // store is core even when the board cannot be read.
  for (const q of remaining.values()) {
    const notice = items.find((n) => n.question === q.id);
    needs.push({
      key: notice?.id ?? `question:${q.id}`, notice, kind: 'question', task: q.task,
      session: q.session, state: 'waiting', conclusion: 'needs-you', question: q.id,
      questions: [q], taint: { untrusted: q.tainted }, finished_at: q.asked_at,
    });
  }
  // The bell outlives the run window. An old question can be checked
  // against the open store, but an old failure can still need attention.
  // It is not a gap: every store answered.
  const matched = new Set(needs.map((r) => r.key));
  const strays = items.filter((n) => !n.read && !n.question && interrupts.has(n.conclusion) &&
    (boardOn || n.source !== 'task') && !matched.has(n.id)).map((n) => n.id);
  for (const rows of [needs, running, waits, finished]) rows.sort((a, b) => time(b) - time(a));
  return { needs, running, waits, finished, gaps, strays };
}

// Jobs' last.status accounts for a slot. Only a matching run says how
// it ended. A skipped slot has no row in the background feed.
export function lastOutcome(job, triggers) {
  const last = job.last;
  const run = triggers?.rows?.find((r) => r.name === job.name && r.state !== 'running' &&
    (last.session ? r.session === last.session : (r.finished_at ?? r.started_at) === last.at));
  // A quiet answer delivered with what waits on the owner is not a quiet run.
  if (run) return run.quiet || last.status === 'nothing to report' ? 'nothing to report' : runBadge(run).word;
  // No matching run: it is older than the feed's window, or the feed could
  // not be read. The ledger's own word is what Jobs shows and is all that
  // is known. It accounts for the slot and says nothing of how it went.
  return last.status;
}

// Whether the Schedules tab is showing each schedule's ledger word alone.
// The section's own answer is asked, not the fetch: an unreadable ledger
// or marker directory arrives as HTTP 200 with an error in the section.
export function runListUnread(body) {
  return !!body && !Array.isArray(body.triggers?.rows);
}

// The alerts a closed question lets the page mark read. One alert stands
// for a run's question and its staged draft, so an alert that also carries
// a draft keeps ringing: the server leaves it unread and so does the page.
export function alertsClosedWith(notices, question) {
  return (notices?.items ?? [])
    .filter((n) => n.question === question && !n.read && !n.staged)
    .map((n) => n.id);
}

export function checkSummary(job, format) {
  const { count, since, last } = job.unchanged;
  return `Checked ${count} ${count === 1 ? 'time' : 'times'} since ${format(since, job.timezone)}, last at ${format(last, job.timezone)}, nothing changed.`;
}

// Runs retain their own history and bell links. Only the open stores can
// supply an answerable row. An old draft alert cannot resurrect a draft.
export function autopilotView(body, list, notices, boardOn, projects) {
  const questions = questionsOf(list);
  const runs = runsOf(body, questions, notices, boardOn, projects);
  const gaps = [...runs.gaps, ...askGaps(list)];
  const items = list?.items ?? [];
  const targets = new Map();
  const checks = [];
  for (const row of runs.needs) {
    if (row.questions.length) {
      if (row.kind !== 'question') runs.waits.push(row);
    } else if (row.conclusion === 'needs-you' && row.state !== 'waiting') {
      runs.finished.push(row);
    } else {
      checks.push(row);
    }
  }
  runs.waits.sort((a, b) => time(b) - time(a));
  // A session alone cannot identify a task or schedule. The bell can
  // outlive the feed, so use its source and store key in that case.
  function match(key, question, staged, session, task, schedule, followUp) {
    const q = question && items.find(a => a.question?.id === question);
    const draft = staged && session && items.find(a => a.source === 'draft' && a.session === session &&
      (a.task ? a.task === task : a.schedule ? a.schedule === schedule : followUp));
    if (q || draft) targets.set(key, askKey(q || draft));
  }
  for (const row of [...runs.needs, ...runs.finished, ...runs.waits]) {
    match(row.key, row.questions[0]?.id, row.conclusion === 'needs-you' || row.notice?.staged,
      row.session, row.task, row.kind === 'trigger' && row.name, row.kind === 'follow_up');
  }
  for (const n of shown(notices).items) {
    match(n.id, n.question, n.staged, n.session, n.source === 'task' && n.name,
      n.source === 'schedule' && n.name, n.source === 'follow-up');
  }
  // An alert whose ask is open is already under Needs you.
  const { needs, ...rest } = runs; // Every row in it now has another home.
  return { ...rest, checks, targets, gaps, strays: runs.strays.filter(id => !targets.has(id)) };
}

export function dayOf(row) {
  const date = new Date(time(row));
  return Number.isFinite(date.valueOf()) ? date.setHours(0, 0, 0, 0) : -Infinity;
}

function dayLabel(day, now) {
  if (!Number.isFinite(day)) return 'Date unknown';
  const date = new Date(now);
  if (day === date.setHours(0, 0, 0, 0)) return 'Today';
  if (day === date.setDate(date.getDate() - 1)) return 'Yesterday';
  return new Date(day).toLocaleDateString([], { weekday: 'long', month: 'short', day: 'numeric' });
}

// Fold repeats inside a local day. A later success cannot hide yesterday's failure.
export function activityView(runs, filters, now) {
  const checks = filterRuns(runs.checks, { ...filters, outcome: 'All' });
  const running = filterRuns(runs.running, filters);
  const waits = filterRuns(runs.waits, filters);
  const byDay = new Map();
  for (const row of runs.finished) {
    const day = dayOf(row);
    if (!byDay.has(day)) byDay.set(day, []);
    byDay.get(day).push(row);
  }
  const days = [];
  let count = checks.length + running.length + waits.length;
  for (const day of [...byDay.keys()].sort((a, b) => b - a)) {
    const view = finishedView(byDay.get(day), { ...filters, expanded: filters.expanded?.has(day) });
    if (!view.count) continue;
    count += view.count;
    days.push({ ...view, day, label: dayLabel(day, now) });
  }
  return { checks, running, waits, days, count };
}

export function activityLine(runs, pause, now) {
  const prefix = pause ? 'Schedules are paused. ' : '';
  if (!runs) return { text: prefix + 'Reading mecha’s activity…', warning: !!pause };
  const today = new Date(now).setHours(0, 0, 0, 0);
  const finished = runs.finished.filter(r => dayOf(r) === today);
  const problems = runs.checks.length + finished.filter(r => priority(r) > 1 || r.state === 'unknown').length;
  const summary = problems ? `${problems} problem${problems === 1 ? '' : 's'}`
    : runs.strays.length ? `${runs.strays.length} unread alert${runs.strays.length === 1 ? '' : 's'} in the bell`
    : runs.running.length ? `${runs.running.length} running` : `${finished.length} finished`;
  if (runs.gaps.length) {
    const known = problems || runs.running.length ? ' ' + summary : '';
    return { text: prefix + 'Runs could not be read in full.' + known, warning: true };
  }
  const older = (!problems && runs.strays.length) || runs.checks.some(r => dayOf(r) !== today);
  return {
    text: prefix + (older ? 'mecha’s activity: ' : 'mecha’s activity today: ') + summary,
    warning: !!(problems || runs.strays.length || pause),
  };
}
