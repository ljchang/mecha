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
 * Whether a chat offers *Schedule* at all. Not an incognito chat, whose
 * words are kept nowhere; not a memory session; and not a task's
 * conversation, whose opening turn is the harness's brief and whose
 * hand-off is its own button. `taskChat` is the server's word
 * (`task_chat`), true where the `task` record is absent too: a task's
 * transcript reopened from the drawer or after a restart (review of #940).
 */
export function scheduleOffered({ incognito = false, memory = false, task = null, taskChat = false } = {}) {
  return !(incognito || memory || task || taskChat);
}

// The transcript reader's stand-in for a picture the owner attached: one
// line per picture, after their words (serve/chat.rs `transcript_entries_with`).
const PICTURE = '[image]';

/** The owner's words in a message as the transcript reads it back, without
 *  the stand-in for a picture: a job starts fresh and is handed no picture,
 *  so a prompt ending "[image]" would point at nothing (review of #940). */
function wordsOf(text) {
  const lines = (typeof text === 'string' ? text : '').split('\n');
  while (lines.length && lines[lines.length - 1].trim() === PICTURE) lines.pop();
  return lines.join('\n').trim();
}

// How an attached file reads in the owner's message (attach.js).
const ATTACHED = /^Attached file at \S/m;

/** Whether a request handed the chat a file. Such a request is about this
 *  conversation's work, not a thing to ask again every morning, and a job
 *  starts in its own folder, where the file is not (owner, 2026-12-11: the
 *  button read as mecha proposing to schedule the task in hand). */
export const carriesFiles = (text) => ATTACHED.test(typeof text === 'string' ? text : '');

/**
 * Which replies offer *Schedule*, and the request each one answered:
 * `Map<index of the reply, the request's text>`.
 *
 * One per turn, on its last reply — a turn that called tools has several
 * replies and one request. The request is the message that opened the turn,
 * not a line typed at the run to steer it (`queued`, `steered`), and never a turn the
 * harness opened (`harness`: a follow-up's wake, a task's brief), nor one
 * that attached a file (`carriesFiles`). A turn still running has no last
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
    // A steer is `queued` while it is live and `steered` as the transcript
    // reads it back (picture.js's pair, review of #444): neither opens a turn.
    if (e?.kind === 'user' && !e.queued && !e.steered) {
      close();
      const text = wordsOf(e.text);
      // `harness` is the record's own mark for a turn the harness opened
      // (serve/chat.rs `Entry::User`); the wake's text is checked as well,
      // for a transcript read by an older server.
      request = text && !e.harness && followUpWake(e.text) === null && !carriesFiles(text) ? text : null;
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

/** A refusal on the card it was asked of. "Not running" and no more: the
 *  run either never started or started and ended at once, and the server
 *  cannot always tell which (serve/mail.rs `spawn_watched`). */
export function notRunningLine(why) {
  return `Not running — ${why}`;
}

// A line the chat leaves for the board, for the one navigation: a hand-over
// ends on the Tasks page, and what became of it has to arrive with it. Held
// like the job draft above — in memory, once.
let boardNote = null;

/** Leave `{text, warn}` for the Tasks page's next opening. */
export function offerBoardNote(note) {
  boardNote = note;
}

/** The line left for the board, once. */
export function takeBoardNote() {
  const note = boardNote;
  boardNote = null;
  return note;
}

/**
 * What a hand-over's answer means for the chat page that asked:
 * `{stay}` with the reason when the conversation is still this page's (the
 * release itself was refused), else `{go, note}` — the route to leave for
 * and the line to leave on the board. `released` is the server saying the
 * conversation was given up before the run refused: this page no longer
 * holds it, so it must not stay on it.
 */
export function handoverOutcome(name, ok, body) {
  const what = name ? `“${name}”` : 'It';
  if (!ok) {
    let said = null;
    try {
      said = JSON.parse(body);
    } catch {
      // Plain words: a refusal that released nothing.
    }
    if (said?.released) {
      // The run's own sentence may already end itself; a second full stop
      // after `?`, `!` or `…` would be one too many.
      const why = String(said.error ?? 'its run did not start').trim();
      const stop = /[.!?…]$/.test(why) ? '' : '.';
      return {
        go: 'tasks',
        note: { warn: true, text: `${what} was not handed over — ${why}${stop} Its conversation is on its card.` },
      };
    }
    return { stay: (body ?? '').trim() || 'the hand-over was refused' };
  }
  let said = null;
  try {
    said = JSON.parse(body);
  } catch {
    // An older server's bare acknowledgement.
  }
  // The server's words name Autopilot, where the run will show. The board
  // draws the note, so the note carries the way there.
  if (said?.started === false) return { go: 'tasks', note: { warn: false, text: handedLine(name, said), go: 'autopilot' } };
  return { go: 'tasks', note: null };
}
