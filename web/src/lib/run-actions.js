import { apiFetch as fetch } from './api.js';
import { planAnswers, proposalGate } from './task-view.js';
import { HOLD_MS } from './keymap.js';
import { pendingDraft } from './results.js';
import { answeredChat } from './question-resume.js';

export async function post(path, body, keepalive = false) {
  const res = await fetch(path, {
    method: 'POST',
    keepalive,
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
  return res.json().catch(() => null);
}

// Only the comment goes into the run's singular note. Task notes live
// on the board and must never be copied into the instruction.
export const startTask = (task, note) => post('/api/tasks/work', { task, note });
export const steerTask = (task, text) => post('/api/tasks/steer', { task, text });
export function writeTask(task, fields, keepalive) {
  if ('shape' in fields) return post('/api/tasks/shape', { task, shape: fields.shape });
  if ('lane' in fields) return post('/api/tasks/lane', { task, lane: fields.lane });
  return post('/api/tasks/set', { task, ...fields }, keepalive);
}
export const markResultRead = (id) => post('/api/results/read', { id });
export const stopTask = (task) => post('/api/tasks/stop', { task });
export const pauseSchedules = (paused) => post('/api/autopilot/pause', { paused });
export async function taskAuto(change) {
  const path = '/api/tasks/auto';
  if (change) return post(path, change);
  const res = await fetch(path);
  if (!res.ok) throw new Error('Could not read your choices.');
  return res.json();
}
export const scheduleAction = (job, action, extra = {}) =>
  post(`/api/jobs/${action}`, { name: job.name, version: job.version, ...extra });

// Keep feedback on the attempt as it moves between sections or folds
// into a schedule. Both full cards and Finished rows use these actions.
export function runActions(feedback, { markRead, navigate, reload }) {
  function seenAlert(row) {
    if (row.notice?.read === false) markRead(row.notice.id);
  }

  function seen(row) {
    seenAlert(row);
    if (row.result?.unread) {
      return markResultRead(row.result.id).then(reload).catch(() => {
        feedback[row.key] ??= {};
        feedback[row.key].error = 'Could not mark this result read.';
      });
    }
  }

  async function act(row, action) {
    if (feedback[row.key]?.busy) return;
    feedback[row.key] = { busy: true };
    const status = feedback[row.key];
    try {
      if (action === 'drafts') {
        const route = await draftRoute(row);
        seenAlert(row);
        // No draft matched: the run may have ended on a question since
        // closed. Say so here; an empty list would say nothing.
        if (route === 'drafts') status.note = 'No draft from this run is waiting. Open the run to see what it asked.';
        else navigate(route);
        return;
      }
      if (row.kind === 'task') await stopTask(row.task);
      else await scheduleAction(row, action);
      status.requested = action;
      status.note = action === 'run' ? 'Requested another run.' : 'Asked to stop at the next safe point.';
      seenAlert(row);
      await reload();
    } catch {
      // A child process can return prose from the run in its diagnostic.
      status.error = action === 'drafts' ? 'Could not find the draft. Check Drafts.' :
        action === 'stop' ? 'Could not stop this run. Check whether it is still running.' :
        'Could not start another run. Check the schedule in Schedules.';
    } finally {
      status.busy = false;
    }
  }

  return { seen, act };
}

export async function readQuestions() {
  const res = await fetch('/api/questions');
  if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
  const body = await res.json();
  if (!Array.isArray(body?.items)) throw new Error('No question list returned');
  return body.items;
}

// A detached child can fail before it writes the answer. Keep the words
// and refuse a second tap until the store agrees or startup has timed out.
export const RESUME_GRACE_POLLS = 6;
export function questionState() {
  return { answers: {}, planAnswers: {}, sending: {}, resuming: {}, dismissing: {}, continued: [] };
}

export function questionActions(state, { load, watch, report, resolved = () => {} }) {
  function reconcile(questions) {
    const open = new Set(questions.map((q) => q.id));
    for (const id of Object.keys(state.dismissing)) {
      if (!open.has(id)) undo(id);
    }
    for (const id of Object.keys(state.resuming)) {
      if (!open.has(id)) {
        delete state.resuming[id];
        delete state.answers[id];
        delete state.planAnswers[id];
        resolved(id);
      } else if (++state.resuming[id] > RESUME_GRACE_POLLS) {
        delete state.resuming[id];
        report('That answer did not start a run — the outbox route or the graph server is the usual reason. Your words are still in the box. Try again, or run it from a terminal.', questions.find((q) => q.id === id));
      }
    }
  }

  async function submit(q, dismiss, text, keepalive = false, plan_answers) {
    const id = q.id;
    if (state.sending[id] || id in state.resuming || id in state.dismissing) return;
    const words = text ?? state.answers[id] ?? '';
    if (!dismiss && !words.trim()) return;
    const answer = q.kind === 'plan' ? words : words.trim();
    if (q.kind === 'plan' && answer === 'Approve' && !plan_answers) return;
    state.sending[id] = true;
    try {
      const reply = dismiss
        ? await post('/api/questions/dismiss', { question: id }, keepalive)
        : await post('/api/questions/answer', { question: id, answer, plan_answers });
      report(null, q);
      const session = answeredChat(reply);
      if (dismiss || session) {
        if (session) {
          state.continued = [{ id, session, question: q.question }, ...state.continued.filter((c) => c.id !== id)];
        }
        delete state.answers[id];
        delete state.planAnswers[id];
        resolved(id);
      } else {
        state.resuming[id] = 0;
      }
      await load();
      if (!session && !dismiss) watch?.();
    } catch (e) {
      report(String(e?.message ?? e), q);
    } finally {
      delete state.sending[id];
    }
  }

  function undo(id) {
    if (!(id in state.dismissing)) return false;
    clearTimeout(state.dismissing[id].timer);
    delete state.dismissing[id];
    return true;
  }

  function dismiss(q) {
    const id = q.id;
    if (state.sending[id] || id in state.resuming || id in state.dismissing) return;
    state.dismissing[id] = { task: q.task, timer: setTimeout(() => commit(id), HOLD_MS) };
  }

  function commit(id, keepalive = false) {
    const task = state.dismissing[id]?.task;
    if (undo(id)) return submit({ id, task }, true, undefined, keepalive);
  }

  function flush() {
    for (const id of Object.keys(state.dismissing)) commit(id, true);
  }

  function attach() {
    window.addEventListener('pagehide', flush);
    return () => {
      window.removeEventListener('pagehide', flush);
      flush();
    };
  }

  return {
    state, reconcile, report, dismiss, undo, flush, attach,
    approve: q => proposalGate(q).show && submit(q, false, 'Approve', false, planAnswers(q, state.planAnswers)),
    answer: (q, text) => submit(q, false, text),
  };
}

// RunRow has no draft ids. Resolve on the tap, never once per card on
// every poll. Results knows a schedule's drafts, workflows know their own.
export async function draftRoute(row) {
  if (!row.session) return 'drafts';
  if (row.kind === 'trigger') {
    const res = await fetch(`/api/results?schedule_run=${encodeURIComponent(row.session)}`);
    if (!res.ok) throw new Error('Could not read run results.');
    const body = await res.json();
    const card = body.cards?.find((c) => c.kind === 'trigger' && c.session === row.session);
    if (body.error || card?.drafts_error) throw new Error('Could not read staged drafts.');
    const id = pendingDraft(card?.drafts);
    return id ? `drafts/${encodeURIComponent(id)}` : 'drafts';
  }
  const res = await fetch('/api/today');
  if (!res.ok) throw new Error('Could not read workflow drafts.');
  const flow = (await res.json()).items?.find((w) => w.workflow && w.session_id === row.session &&
    (row.task ? w.task_id === row.task : w.id === row.workflow));
  if (!flow?.outbox?.length) return 'drafts';
  const list = await fetch('/api/outbox');
  if (!list.ok) throw new Error('Could not read staged drafts.');
  // A workflow may span many turns. A draft outside this run's window
  // cannot be attributed to it just because the chat is the same.
  const id = pendingDraft((await list.json()).pending?.filter((d) =>
    flow.outbox.includes(d.id) &&
    (!row.started_at || Date.parse(d.created_at) >= Date.parse(row.started_at)) &&
    (!row.finished_at || Date.parse(d.created_at) <= Date.parse(row.finished_at))));

  return id ? `drafts/${encodeURIComponent(id)}` : 'drafts';
}
