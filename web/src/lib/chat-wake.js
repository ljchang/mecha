// A due follow-up waking its conversation arrives as a user turn written by
// the harness (`mecha_core::followup::render_wake`), never by the owner. The
// chat shows it as a note, not as the owner's bubble: "Follow-up due" and the
// words the conversation proposed. The stem is core's `WAKE_STEM`, and
// `the_page_knows_the_wake_stem` in Rust holds this copy to it.
export const WAKE_STEM = '(From the harness: a follow-up you proposed is due';

/** The proposed words when `text` is a wake turn, else null. */
export function followUpWake(text) {
  if (typeof text !== 'string' || !text.startsWith(WAKE_STEM)) return null;
  const m = text.slice(WAKE_STEM.length).match(/^ — "(.*?)", proposed /s);
  return m ? m[1] : '';
}

// A task run that takes a conversation over is told so in a user turn the
// harness writes (`mecha tasks work --resume`, with or without `--pick-up`).
// Like the wake it is not the owner's, so not the owner's bubble: a line
// saying what happened, with the words behind it. The stems are core's
// `HANDOVER_STEM` and `PICK_UP_STEM`, and `the_page_knows_the_continuing_stems`
// in Rust holds these copies to them.
export const HANDOVER_STEM = 'The owner has handed this over and left.';
export const PICK_UP_STEM = 'The owner has asked for this task to be worked on in the background again';

/** Which continuing seed `text` is — 'handover' or 'pickup' — else null. */
export function continuingSeed(text) {
  if (typeof text !== 'string') return null;
  if (text.startsWith(HANDOVER_STEM)) return 'handover';
  if (text.startsWith(PICK_UP_STEM)) return 'pickup';
  return null;
}

/** The line the chat shows in place of a continuing seed. */
export function continuingLine(kind) {
  return kind === 'pickup' ? 'Picked back up in the background' : 'Handed over to a background run';
}
