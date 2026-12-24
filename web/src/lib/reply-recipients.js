// Who a staged reply goes to, for the review of it (DRAFTS-HOME-DESIGN.md
// §3.5). The page asks the server, which asks the mailbox; nothing here
// works a recipient out. What is here is what the page does with the
// answer: show it, say what is unusual about it, and refuse to offer Send
// for a reply it could not read unless the owner saved a list.

import { toolSuffix } from './outbox-view.js';

/**
 * A reply whose recipients the server can read. Unless the owner saved
 * a list, the page's release is held to them (`review::held_reply` is
 * the server's copy of this rule, and the one that decides).
 */
export function isHeldReply(tool, args) {
  return toolSuffix(tool ?? '') === 'mail_reply' && typeof args?.thread_id === 'string';
}

const addresses = (list) =>
  Array.isArray(list) && list.every((a) => typeof a === 'string' && a.trim()) ? list.map((a) => a.trim()) : null;

/**
 * The server's answer as the page uses it, or null when it is not a list a
 * release can be held to: no To, or anything that is not addresses as text.
 * Null is a failed read, never "nobody".
 */
export function heldEntry(json) {
  const to = addresses(json?.to);
  const cc = addresses(json?.cc ?? []);
  if (!to || !to.length || !cc) return null;
  return {
    to,
    cc,
    answerId: json.answers?.id,
    from: typeof json.answers?.from === 'string' ? json.answers.from.trim() : '',
    own: json.answers?.own === true,
    replyTo: addresses(json.reply_to ?? []) ?? [],
    // Whether the list goes where the message asked: the server's word,
    // never worked out here from the addresses.
    followsReplyTo: json.follows_reply_to === true,
  };
}

const same = (a, b) => a.trim().toLowerCase() === b.trim().toLowerCase();

/** Text a sender chose, set apart from the sentence that carries it. */
const quoted = (text) => `“${String(text).replace(/[“”]/g, '"')}”`;

/**
 * What a review says beside the list, each a whole sentence. They are the
 * cases where the list is not what a reader would assume from the thread.
 */
export function heldNotes(entry) {
  const notes = [];
  const alone = entry.own && entry.to.length === 1 && !entry.cc.length && same(entry.to[0], entry.from);
  if (alone) {
    notes.push('This answers a message you wrote to yourself, so it goes to you alone.');
  } else if (entry.own) {
    notes.push('This answers a message you wrote, so it goes to the people that message went to.');
  }
  // What the message asked for is text its sender chose, and when it did
  // not read as addresses it is the raw header. It is quoted, so it is
  // read as the message's words and never as a continuation of this
  // sentence.
  const replyTo = entry.replyTo ?? [];
  const asked = replyTo.map(quoted).join(', ');
  if (replyTo.length && entry.followsReplyTo) {
    notes.push(
      `The message asks for replies at ${asked}, so this reply goes there and not to its sender, ${quoted(entry.from)}.`,
    );
  } else if (replyTo.length) {
    notes.push(`The message asks for replies at ${asked}. This reply does not go there.`);
  }
  return notes;
}

/** The thread still tells us whether the reply would answer a different
 * message. Its addressing notes describe only its own list. */
export function recipientReview(args, read, editedBy) {
  const live = read?.status === 'ok' ? read : null;
  if (!Object.hasOwn(args ?? {}, 'recipients')) {
    return { list: live, notes: live ? heldNotes(live) : [], reset: null };
  }
  const saved = heldEntry(args.recipients);
  if (!saved || typeof saved.answerId !== 'string' || !saved.answerId.trim()) {
    return { list: null, notes: [], reset: live, warning: 'The saved recipients are incomplete. Review this reply again.' };
  }
  return {
    list: saved,
    notes: [editedBy === 'owner' ? 'You changed who this reply goes to.' : 'The recipients on this draft were changed.'],
    reset: live,
    warning: live && live.answerId !== saved.answerId
      ? 'The thread has moved. Review this reply again before sending.'
      : null,
  };
}

/** The saved list replaces reply-all. Its raw argument stays available
 * under the exact arguments on both cards. */
export function hasSavedRecipients(tool, args) {
  return isHeldReply(tool, args) && Object.hasOwn(args, 'recipients');
}

export function canEditRecipients(draft) {
  return !draft.work && draft.status === 'pending' && !draft.delivery_uncertain && isHeldReply(draft.tool, draft.args);
}

/** The editor shows full addresses. Reset puts the thread's list here
 * for review before the same save, so the server decides what changed.
 * `answers` is the message this card showed the reply answering when the
 * edit began: the thread's as last read, or the saved one when the thread
 * could not be read. The save carries it back, and the server saves
 * nothing when its own read of the thread finds another message. */
export function recipientFields(list, read) {
  const live = read?.status === 'ok' ? read.answerId : null;
  return { to: list.to.join(', '), cc: list.cc.join(', '), answers: live ?? list.answerId };
}

function post(body) {
  return { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) };
}

export function saveRecipientsRequest(fields) {
  const split = (text) => text.split(/[,\n]/).map((s) => s.trim()).filter(Boolean);
  const to = split(fields.to);
  const shown = typeof fields.answers === 'string' && fields.answers.trim() ? fields.answers : null;
  return to.length && shown ? post({ to, cc: split(fields.cc), answers_id: shown }) : null;
}

/**
 * May this draft be sent from the page? Anything that is not a held reply:
 * yes, as before. A held reply: only once its recipients were read or the
 * owner saved them. A page that showed no recipients and still sent would
 * be the failure this exists to stop.
 */
export function mayRelease(tool, args, read) {
  if (!isHeldReply(tool, args)) return true;
  const review = recipientReview(args, read);
  return !!review.list && !review.warning && !read?.editing;
}

/** The approve request for a draft: a held reply's carries the list this
 * card showed, the owner's saved one included. The release compares it
 * with the draft, so a card left showing another list sends nothing. */
export function approveRequest(tool, args, read) {
  if (!isHeldReply(tool, args)) return { method: 'POST' };
  const review = recipientReview(args, read);
  if (review.warning) throw new Error(review.warning);
  if (read?.editing) throw new Error('Save or cancel the recipient changes first.');
  if (!review.list) throw new Error('its recipients were not read, so it was not sent');
  return post({ recipients: { to: review.list.to, cc: review.list.cc } });
}
