import { apiFetch as fetch } from './api.js';
import { pendingDraft } from './results.js';
import { answeredChat } from './question-resume.js';

async function post(path, body) {
  const res = await fetch(path, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
  return res.json().catch(() => null);
}

export const stopTask = (task) => post('/api/tasks/stop', { task });
export const scheduleAction = (job, action, extra = {}) =>
  post(`/api/jobs/${action}`, { name: job.name, version: job.version, ...extra });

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
  return { answers: {}, sending: {}, resuming: {}, continued: [] };
}

export function questionActions(state, { load, watch, report, resolved = () => {} }) {
  function reconcile(questions) {
    const open = new Set(questions.map((q) => q.id));
    for (const id of Object.keys(state.resuming)) {
      if (!open.has(id)) {
        delete state.resuming[id];
        delete state.answers[id];
        resolved(id);
      } else if (++state.resuming[id] > RESUME_GRACE_POLLS) {
        delete state.resuming[id];
        report('That answer did not start a run — the outbox route or the graph server is the usual reason. Your words are still in the box. Try again, or run it from a terminal.');
      }
    }
  }

  async function submit(q, abandon, text) {
    const id = q.id;
    if (state.sending[id] || id in state.resuming) return;
    const answer = (text ?? state.answers[id] ?? '').trim();
    if (!abandon && !answer) return;
    state.sending[id] = true;
    try {
      const reply = abandon
        ? await post('/api/questions/abandon', { question: id })
        : await post('/api/questions/answer', { question: id, answer });
      report(null);
      const session = answeredChat(reply);
      if (abandon || session) {
        if (session) {
          state.continued = [{ id, session, question: q.question }, ...state.continued.filter((c) => c.id !== id)];
        }
        delete state.answers[id];
        resolved(id);
      } else {
        state.resuming[id] = 0;
      }
      await load();
      if (!session && !abandon) watch?.();
    } catch (e) {
      report(String(e?.message ?? e));
    } finally {
      delete state.sending[id];
    }
  }

  return {
    state, reconcile, report,
    answer: (q, text) => submit(q, false, text),
    abandon: (q) => submit(q, true),
  };
}

// RunRow has no draft ids. Resolve on the tap, never once per card on
// every poll. Results knows a schedule's drafts, workflows know their own.
//
// Three answers, kept apart: one draft (`drafts/<id>`); the Drafts list
// (`drafts`) when this run could not be looked up, since neither source
// is a full index and "not covered" is not "nothing waits"; and null only
// when the run was found, read whole, and has no draft pending.
export async function draftRoute(row) {
  const to = (id) => (id ? `drafts/${encodeURIComponent(id)}` : null);
  if (!row.session) return 'drafts';
  if (row.kind === 'trigger') {
    const res = await fetch('/api/results');
    if (!res.ok) throw new Error('Could not read run results.');
    const body = await res.json();
    // Results holds a card only for a schedule's newest unjudged run.
    const card = body.cards?.find((c) => c.kind === 'trigger' && c.session === row.session);
    if (body.error || card?.drafts_error) throw new Error('Could not read staged drafts.');
    if (!card || body.unreadable || body.truncated || !Array.isArray(card.drafts)) return 'drafts';
    return to(pendingDraft(card.drafts));
  }
  const res = await fetch('/api/today');
  if (!res.ok) throw new Error('Could not read workflow drafts.');
  const flow = (await res.json()).items?.find((w) => w.workflow && w.session_id === row.session &&
    (row.task ? w.task_id === row.task : w.id === row.workflow));
  if (!flow || !Array.isArray(flow.outbox)) return 'drafts';
  if (!flow.outbox.length) return null;
  const list = await fetch('/api/outbox');
  if (!list.ok) throw new Error('Could not read staged drafts.');
  const pending = (await list.json()).pending;
  if (!Array.isArray(pending)) return 'drafts';
  // A workflow may span many turns. A draft outside this run's window
  // cannot be attributed to it just because the chat is the same.
  return to(pendingDraft(pending.filter((d) =>
    flow.outbox.includes(d.id) &&
    (!row.started_at || Date.parse(d.created_at) >= Date.parse(row.started_at)) &&
    (!row.finished_at || Date.parse(d.created_at) <= Date.parse(row.finished_at)))));
}
