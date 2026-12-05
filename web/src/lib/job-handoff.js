// The hand-off buttons (ASSISTANT-FOLLOW-THROUGH-DESIGN.md §Jobs from the
// web, step 3): a chat request made into a job, and the words a task card
// says about a run it started. Pure helpers, tested in test/job-handoff.mjs.
import { followUpWake } from './chat-wake.js';

// The draft a chat hands the New job form, held for the one navigation.
// In this module's memory and nowhere else: a prompt is not a thing to
// leave in the URL's history, and the page stores nothing on the device
// (test/no-storage.mjs).
let pending = null;

/** Hold `draft` for the New job form's next opening. */
export function offerJobDraft(draft) {
  pending = draft;
}

/** The held draft, once: a second opening of the form starts blank. */
export function takeJobDraft() {
  const draft = pending;
  pending = null;
  return draft;
}

/** The form's two fields for a request: the words as asked, and their
 *  first line as what the list shows under the job's name. */
export function jobDraftFrom(request) {
  const prompt = (request ?? '').trim();
  const line = prompt.split('\n').map((l) => l.trim()).find(Boolean) ?? '';
  const description = line.length > 80 ? `${line.slice(0, 79).trimEnd()}…` : line;
  return { prompt, description };
}

/**
 * Which replies offer *Schedule*, and the request each one answered:
 * `Map<index of the reply, the request's text>`.
 *
 * One per turn, on its last reply — a turn that called tools has several
 * replies and one request. The request is the message that opened the turn,
 * not a line typed at the run to steer it (`queued`), and never a turn the
 * harness opened (a follow-up's wake). A turn still running has no last
 * reply yet.
 */
export function scheduleRequests(entries, running = false) {
  const out = new Map();
  let request = null;
  let lastReply = null;
  const close = () => {
    if (request && lastReply !== null) out.set(lastReply, request);
  };
  (entries ?? []).forEach((e, i) => {
    if (e?.kind === 'user' && !e.queued) {
      close();
      const text = typeof e.text === 'string' ? e.text.trim() : '';
      request = text && followUpWake(e.text) === null ? text : null;
      lastReply = null;
    } else if (e?.kind === 'assistant' && (e.text ?? '').trim()) {
      lastReply = i;
    }
  });
  if (!running) close();
  return out;
}

/**
 * What the board says after *run in background*: the line that stays when
 * the card has left the view it was tapped in. `started` false is the
 * server's "still starting" — its own words are kept, never upgraded.
 */
export function handedLine(name, answer) {
  const what = name ? `“${name}”` : 'It';
  if (answer?.started === false) return `${what}: ${answer.note ?? 'still starting'}`;
  return `${what} is running in the background.`;
}
