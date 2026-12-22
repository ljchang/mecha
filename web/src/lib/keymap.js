// One keymap for the triage surfaces — the mail desk, the Outbox and the
// task board — so a key means the same thing on every page that holds a
// list of things waiting on the owner (owner's ruling, 2026-12-01).
//
// Keys map to **verbs**; each page maps a verb to its own action. The table
// below is the whole contract (each page's hints spell it out in its own
// words, and `test/keymap.mjs` pins the table):
//
//   ↵         primary   the main thing: send a draft, accept mail's
//                       suggestion, mark a task done
//   a         done      finished with it: archive a thread, reject a draft
//                       (pick a reason), mark a task done
//   ⌫ / Del   remove    get rid of it: trash a thread, reject a draft,
//                       drop a task
//   e         edit      edit what is open; never archives anywhere
//   z         undo      take back the last held action, within HOLD_MS
//   j k ↑ ↓   next/prev move
//
// One letter is bound outside the table, and listed here so the next page
// to want it sees it is taken: `n` opens capture on the task board
// (`task-view.js::capturesTask`). It is not a verb, since only the board
// has something to create.
//
// **What is held, and why.** A send cannot be taken back, so on every page
// the primary verb waits `HOLD_MS` before it reaches the server and `z`
// cancels it — undo is a delay, not an inverse (`mail-desk.js` says the same
// of archive). Before this the Outbox sent on `a` at once, while `a` on the
// mail desk archived: one letter that was harmless in one tab and sent an
// email in the next.

/** How long every held action waits before it reaches the server (`z` window). */
export const HOLD_MS = 5000;

export const VERBS = Object.freeze({
  Enter: 'primary',
  a: 'done',
  Delete: 'remove',
  Backspace: 'remove',
  e: 'edit',
  z: 'undo',
  j: 'next',
  ArrowDown: 'next',
  k: 'prev',
  ArrowUp: 'prev',
});

/**
 * The verb a keydown stands for, or null. A key with a command modifier is
 * the browser's or another binding's (⌘A selects, ⌘E batch-archives on the
 * desk), never one of these.
 */
export function verbOf(e) {
  // ⇧ too: ⇧↵ and ⇧⌫ are not ↵ and ⌫ (⇧ is the desk's selection modifier,
  // and a page may give a shifted key its own meaning), and a letter with ⇧
  // arrives as its capital anyway.
  if (!e || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return null;
  return Object.hasOwn(VERBS, e.key) ? VERBS[e.key] : null;
}

/**
 * Verbs that act on an item, which a held key must not repeat: a held `a`
 * once would have sent every draft in the Outbox (found on review), and a
 * held ⌫ would empty a lane.
 */
export const ACTS = new Set(['primary', 'done', 'remove', 'edit']);

/** Whether this keydown is a repeat of an acting key, to be swallowed. */
export const isHeldRepeat = (e) => !!e?.repeat && ACTS.has(verbOf(e));

// Autopilot leaves keys on a question or a focused action to that control.
export function runVerb(e) {
  if (e.target?.closest?.('input, textarea, select, [contenteditable]')) return null;
  const verb = verbOf(e);
  if (verb === 'next' || verb === 'prev') return verb;
  if (verb === 'primary' && !e.target?.closest?.('button, a') && !isHeldRepeat(e)) return verb;
  return null;
}
