// What a thread's messages carry, for the mail reader: the pictures shown
// under a message and the attachments that open from it.
//
// The listing is `/api/mail/files` (`mecha-mail files`): one entry per
// message, oldest first, the order `mail-thread.js` renders them in. A
// picture is fetched from the owner's own mailbox by this server, so
// showing one tells the sender nothing; a picture on the web is still
// never fetched (`mail-markdown.js`).

import { viewKind } from './file-view.js';

const cache = new Map();
const MAX_KEPT = 40;

/**
 * The listing for a thread, asked once and shared by every message of it.
 * A failed read is not kept, so opening the thread again asks again.
 */
export function threadFiles(fetcher, account, thread) {
  const key = `${account}\n${thread}`;
  if (!cache.has(key)) {
    const asked = fetcher(`/api/mail/files?${new URLSearchParams({ thread, account })}`)
      .then((res) => (res.ok ? res.json() : Promise.reject(new Error(`the server answered ${res.status}`))))
      .catch((e) => {
        cache.delete(key);
        throw e;
      });
    cache.set(key, asked);
    if (cache.size > MAX_KEPT) cache.delete(cache.keys().next().value);
  }
  return cache.get(key);
}

const PICTURE = /^image\/(?:png|jpe?g|gif|webp)$/i;

/** The most pictures shown under one message; the rest are counted. */
export const MAX_SHOWN = 12;

const fileUrl = (account, thread, which) => `/api/mail/file?${new URLSearchParams({ thread, account, ...which })}`;

/**
 * One message's files as the reader shows them: `pictures` (drawn under
 * the body: the ones inside the message, then attached pictures), `files`
 * (every attachment, as a row that opens or downloads) and `more` (pictures
 * past the limit). `index` is the message's place in the thread.
 */
export function messageFiles(listing, index, account, thread) {
  const entry = listing?.messages?.[index];
  const none = { pictures: [], files: [], more: 0 };
  if (!entry) return none;
  const shown = [];
  for (const p of Array.isArray(entry.pictures) ? entry.pictures : []) {
    if (!Number.isInteger(p?.picture) || !PICTURE.test(p.mime_type || '')) continue;
    shown.push({ name: String(p.name || 'picture'), url: fileUrl(account, thread, { message: index, picture: p.picture }) });
  }
  const files = [];
  for (const a of Array.isArray(entry.attachments) ? entry.attachments : []) {
    if (!Number.isInteger(a?.number)) continue;
    const name = String(a.name || 'file');
    const fetchable = a.kind === 'file' || a.kind === 'message';
    const url = fetchable ? fileUrl(account, thread, { number: a.number }) : null;
    const picture = fetchable && PICTURE.test(a.mime_type || '');
    // An attached picture is viewed as one whatever its name says: the
    // server types it by what the mailbox calls it.
    const view = picture ? 'image' : fetchable ? viewKind(name) : null;
    files.push({ number: a.number, name, size: Number.isFinite(a.size) ? a.size : null, kind: a.kind, url, view });
    if (picture) shown.push({ name, url });
  }
  return { pictures: shown.slice(0, MAX_SHOWN), files, more: Math.max(0, shown.length - MAX_SHOWN) };
}
