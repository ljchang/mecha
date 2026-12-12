// What a thread's messages carry, for the mail reader: the pictures shown
// under a message and the attachments that open from it.
//
// The listing is `/api/mail/files` (`mecha-mail files`): one entry per
// message, oldest first, each under the message's `id`. A message the
// reader drew is joined to its entry by that id (`parseThread` keeps it)
// and never by its place: the reader's messages come from a parse of
// prose, where a body can add one, and a place that drifted by one drew a
// message's pictures under another's name. No id on either side, or one
// that two entries claim, shows no files.
//
// A picture is fetched from the owner's own mailbox by this server, so
// showing one tells the sender nothing; a picture on the web is still
// never fetched (`mail-markdown.js`).

import { viewKind } from './file-view.js';

/**
 * The paths this module reaches, for the docs' `check-demo.mjs`: its literal
 * scan cannot see a path built here and fetched through an injected
 * `fetcher`, an `<img src>` or the viewer's own `fetch(url)`, so the guard
 * imports this list, as it does `mail-rules.js`'s (review of #1018).
 * `web/test/mail-files.mjs` checks every URL built here is on it.
 */
const FILES_PATH = '/api/mail/files';
const FILE_PATH = '/api/mail/file';
export const MAIL_FILES_ENDPOINTS = [FILES_PATH, FILE_PATH];

const cache = new Map();
const MAX_KEPT = 40;

/**
 * The listing for a thread, asked once and shared by every message of it.
 * A failed read is not kept, so opening the thread again asks again.
 */
export function threadFiles(fetcher, account, thread) {
  const key = `${account}\n${thread}`;
  if (!cache.has(key)) {
    const asked = fetcher(`${FILES_PATH}?${new URLSearchParams({ thread, account })}`)
      .then(async (res) => {
        if (res.ok) return res.json();
        // The server's own sentence when it gave a short one: a mail
        // program that is missing or too old says so, with the command.
        const said = (await res.text().catch(() => '')).trim();
        throw new Error(said && said.length < 240 && !said.includes('\n') ? said : `the server answered ${res.status}`);
      })
      .catch((e) => {
        cache.delete(key);
        throw e;
      });
    cache.set(key, asked);
    if (cache.size > MAX_KEPT) cache.delete(cache.keys().next().value);
  }
  return cache.get(key);
}

const SHOWN = new Set(['image/png', 'image/jpeg', 'image/jpg', 'image/gif', 'image/webp']);

/**
 * Whether the server serves a file of this type as a picture: its own rule
 * (`shown_picture_type` in `serve/mail.rs`), parameters cut and case
 * ignored, by what the mailbox calls the file and never by its name. Not
 * SVG. Anything else arrives as inert bytes, which an `<img>` cannot draw.
 */
export function shownPicture(mimeType) {
  return SHOWN.has(String(mimeType ?? '').split(';')[0].trim().toLowerCase());
}

/** The most pictures shown under one message; the rest are counted. */
export const MAX_SHOWN = 12;

const fileUrl = (account, thread, which) => `${FILE_PATH}?${new URLSearchParams({ thread, account, ...which })}`;

/**
 * One message's files as the reader shows them: `pictures` (drawn under
 * the body: the ones inside the message, then attached pictures), `files`
 * (every attachment, as a row that opens or downloads) and `more` (pictures
 * past the limit). `id` is the message's id as `parseThread` read it.
 */
export function messageFiles(listing, id, account, thread) {
  const none = { pictures: [], files: [], more: 0 };
  const all = Array.isArray(listing?.messages) ? listing.messages : [];
  if (typeof id !== 'string' || !id) return none;
  const held = all.flatMap((m, place) => (typeof m?.id === 'string' && m.id.trim() === id ? [place] : []));
  // Two messages under one id: which is meant is not this page's to guess.
  if (held.length !== 1) return none;
  // The message's place in the mailbox's own order, which is how the
  // server is asked for one of its pictures.
  const [place] = held;
  const entry = all[place];
  const shown = [];
  for (const p of Array.isArray(entry.pictures) ? entry.pictures : []) {
    if (!Number.isInteger(p?.picture) || !shownPicture(p.mime_type)) continue;
    shown.push({ name: String(p.name || 'picture'), url: fileUrl(account, thread, { message: place, picture: p.picture }) });
  }
  const files = [];
  for (const a of Array.isArray(entry.attachments) ? entry.attachments : []) {
    if (!Number.isInteger(a?.number)) continue;
    const name = String(a.name || 'file');
    const fetchable = a.kind === 'file' || a.kind === 'message';
    const url = fetchable ? fileUrl(account, thread, { number: a.number }) : null;
    // An attached email is sent as `message/rfc822` whatever type the
    // mailbox listed for it, so it is never a picture (review of #1018).
    const picture = a.kind === 'file' && shownPicture(a.mime_type);
    // A file is a picture by the mailbox's type alone, as the server
    // decides it. One whose name says picture and whose type does not
    // arrives as inert bytes, so it is a download and opens no viewer.
    const byName = fetchable ? viewKind(name) : null;
    const view = picture ? 'image' : byName === 'image' ? null : byName;
    files.push({ number: a.number, name, size: Number.isFinite(a.size) ? a.size : null, kind: a.kind, url, view });
    if (picture) shown.push({ name, url });
  }
  return { pictures: shown.slice(0, MAX_SHOWN), files, more: Math.max(0, shown.length - MAX_SHOWN) };
}

/** How many of the page's pictures are fetched at once. */
export const MAX_LOADING = 2;

let loading = 0;
const waiting = [];

function pump() {
  while (loading < MAX_LOADING && waiting.length) {
    const next = waiting.shift();
    loading++;
    next.state = 'loading';
    next.start();
  }
}

/**
 * A picture's turn to load. Two at a time across the page, the mail
 * queue's rule for thread reads (`mail-queue.svelte.js`) and for its
 * reason: each picture is a mail program started by the server and a read
 * of the mailbox, and a long thread's pictures all asked for at once are
 * that many of both. `start` is called when the turn comes. The function
 * returned ends the turn: call it when the picture has loaded or failed,
 * or when it is no longer wanted, which also takes one still waiting out
 * of the line. Calling it again does nothing.
 */
export function pictureTurn(start) {
  const turn = { start, state: 'waiting' };
  waiting.push(turn);
  pump();
  return () => {
    if (turn.state === 'waiting') {
      waiting.splice(waiting.indexOf(turn), 1);
    } else if (turn.state === 'loading') {
      loading--;
    }
    const was = turn.state;
    turn.state = 'done';
    if (was === 'loading') pump();
  };
}
