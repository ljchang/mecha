// Files the owner picks on a compose form: read in the browser and sent with
// the draft, where the server pins them into the outbox (`mecha mail compose
// --attach`). Pure but for `read`, so the rules are testable under node.

import { sizeLabel } from './outbox-view.js';

/** What one message may carry: the mail server's and Gmail's own cap. */
export const MAX_TOTAL_BYTES = 25 * 1024 * 1024;
export const MAX_FILES = 20;

/**
 * Why `picked` cannot join `have`, or null. Names are compared without case:
 * a recipient tells files apart by name, and the server refuses two alike.
 */
export function pickRefusal(have, picked) {
  const all = [...have, ...picked];
  if (all.length > MAX_FILES) return `One message carries at most ${MAX_FILES} files`;
  const total = all.reduce((n, f) => n + f.size, 0);
  if (total > MAX_TOTAL_BYTES) return `These come to ${sizeLabel(total)}; one message carries at most ${sizeLabel(MAX_TOTAL_BYTES)}`;
  // Compared as the server will name them (`tame_filename`: anything but
  // letters, digits, `.`, `_` and `-` becomes `_`, leading dots go), so two
  // names that collide there are refused here, before the upload.
  const sent = (name) => name.replace(/[^A-Za-z0-9._-]/g, '_').replace(/^\.+/, '').toLowerCase();
  const seen = new Set();
  for (const f of all) {
    const k = sent(f.name);
    if (seen.has(k)) return `Two files are named ${f.name} — rename one first`;
    seen.add(k);
  }
  return null;
}

/** `ArrayBuffer` to base64, in chunks so a large file does not overflow the call stack. */
export function base64Of(buffer) {
  const bytes = new Uint8Array(buffer);
  let s = '';
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(s);
}

/** A picked `File` as the form holds it: its name, size and bytes. */
export async function read(file) {
  return { name: file.name, size: file.size, data: base64Of(await file.arrayBuffer()) };
}

/** What the compose request sends for each file. */
export const forRequest = (files) => files.map(({ name, data }) => ({ name, data }));
