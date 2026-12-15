// Who a staged reply goes to, for the review of it (DRAFTS-HOME-DESIGN.md
// §3.5). The page asks the server, which asks the mailbox; nothing here
// works a recipient out. What is here is what the page does with the
// answer: show it, say what is unusual about it, and refuse to offer Send
// for a reply it could not read.

import { toolSuffix } from './outbox-view.js';

/**
 * A reply whose recipients the server can read, and whose release from the
 * page is held to them (`review::held_reply` is the server's copy of this
 * rule, and the one that decides).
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
  const asked = entry.replyTo.map(quoted).join(', ');
  if (entry.replyTo.length && entry.followsReplyTo) {
    notes.push(
      `The message asks for replies at ${asked}, so this reply goes there and not to its sender, ${quoted(entry.from)}.`,
    );
  } else if (entry.replyTo.length) {
    notes.push(`The message asks for replies at ${asked}. This reply does not go there.`);
  }
  return notes;
}

/**
 * May this draft be sent from the page? Anything that is not a held reply:
 * yes, as before. A held reply: only once its recipients were read. A page
 * that showed no recipients and still sent would be the failure this exists
 * to stop.
 */
export function mayRelease(tool, args, read) {
  return !isHeldReply(tool, args) || read?.status === 'ok';
}

/** The approve request for a draft: a held reply's carries the list read. */
export function approveRequest(tool, args, read) {
  if (!isHeldReply(tool, args)) return { method: 'POST' };
  if (read?.status !== 'ok') throw new Error('its recipients were not read, so it was not sent');
  return {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ recipients: { to: read.to, cc: read.cc } }),
  };
}
