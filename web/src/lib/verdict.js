// The picture cards' verdicts (IMAGE-LEARNING-DESIGN.md §4, step 1): what
// the page tells the server the owner did with a picture, and what the
// server says stands. Pure here, so node can test it; the state a page
// holds is `verdicts.svelte.js`, and the buttons `PictureVerdict.svelte`.
//
// The page reports and decides nothing: which chats record (never an
// incognito one), which paths are pictures of this chat, and which acts are
// allowed are all the server's (`serve/verdicts.rs`). A report that fails
// is no verdict, never a guess: nothing here retries or stores one.

import { shownVersion } from './picture.js';

// The assistant chat's two doors (`serve/verdicts.rs`). A persona chat's
// are built by `persona.js`'s `chatUrl`, which holds its own list. Both are
// built here and there rather than named after `fetch(`, so the docs demo's
// drift guard (website/scripts/check-demo.mjs) reads these lists instead.
const SUFFIXES = ['/picture/act', '/picture/taps'];
export const VERDICT_ENDPOINTS = SUFFIXES.map((s) => `/api/chat/X${s}`);

export function verdictUrl(key, suffix) {
  if (!SUFFIXES.includes(suffix)) throw new Error(`not a verdict endpoint: ${suffix}`);
  return `/api/chat/${key}${suffix}`;
}

// The fault chips a 👎 offers (§4.1), the server's closed set in its order
// (`imagelearn::Reason::FAULTS`; a test there reads this list). `another`
// is not a fault: it is Redraw's chip, and Redraw is step 2.
export const FAULTS = [
  ['not_asked', 'not what I asked'],
  ['not_them', "doesn't look like them"],
  ['extra_person', 'someone doubled or extra'],
  ['body', 'anatomy, hands, artifacts'],
  ['clothes', 'wrong clothes'],
  ['look', 'light, style, framing'],
];

export function faultLabel(reason) {
  return FAULTS.find(([id]) => id === reason)?.[1] ?? null;
}

// What a press on a thumb sends, given the tap standing on the picture: the
// same thumb again takes it back, the other one replaces it.
export function pressed(standing, thumb) {
  return standing?.tap === thumb ? 'clear' : thumb;
}

// Every picture the cards show, each version of each: what the page asks
// the standing taps of. `groups` is `pictureVersions(entries).groups`.
export function allPictures(groups) {
  return [...groups.values()].flat();
}

// Note the version each card is showing now. `seen` is root → Set of the
// versions this page has shown since it opened, and is changed in place: a
// pick names only versions the owner was shown, and one never shown is not
// a loser (§4.2), so a page opened afresh starts from what it shows first.
export function noteSeen(seen, groups, chosen) {
  for (const [root, list] of groups) {
    if (!seen.has(root)) seen.set(root, new Set());
    // The card's own rule, never a second copy of it: a pick names losers
    // by what the card showed.
    seen.get(root).add(shownVersion(list, chosen.get(root)));
  }
  return seen;
}

// The versions shown beside `path` on its own card, in the card's order:
// what a pick of `path` beat. None when the card has one version, or the
// owner was shown no other.
export function besideOf(groups, seen, path) {
  for (const [root, list] of groups) {
    if (!list.includes(path)) continue;
    const shown = seen.get(root) ?? new Set();
    return list.filter((p) => p !== path && shown.has(p));
  }
  return [];
}

// Why a refused request was refused, in the server's words. A feature
// switched off answers JSON with the command that turns it on.
async function whyNot(res) {
  const text = (await res.text()).trim();
  try {
    const body = JSON.parse(text);
    if (body?.error === 'feature_off') return `image learning is off (${body.fix ?? body.why})`;
  } catch {
    // Not JSON: the server's own line.
  }
  return text || `HTTP ${res.status}`;
}

// Record one act. Answers `{ ok, tap, kept, why }`: `tap` is the tap now
// standing when the act was a tap (`null` once taken back, `undefined` for
// an act that is none), `kept` false when the picture's bytes were refused
// by the pin budget, and `why` set only when nothing was recorded.
export async function recordAct(post, url, { path, kind, reason = null, beside = [], unlock = null }) {
  const body = { path, kind };
  if (reason) body.reason = reason;
  if (beside.length) body.beside = beside;
  if (unlock) body.unlock = unlock;
  try {
    const res = await post(url, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(body),
    });
    if (!res.ok) return { ok: false, why: await whyNot(res) };
    const said = await res.json();
    return { ok: true, tap: said.tap, kept: said.kept !== false, why: '' };
  } catch (e) {
    return { ok: false, why: String(e?.message ?? e) };
  }
}

// The taps standing on `paths`, as a Map of path → `{ tap, reason? }`.
// `ok` false is "could not ask", which is not "no taps": the caller keeps
// what it had.
export async function standingTaps(post, url, paths, unlock = null) {
  const body = { paths };
  if (unlock) body.unlock = unlock;
  try {
    const res = await post(url, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(body),
    });
    if (!res.ok) return { ok: false, why: await whyNot(res) };
    const said = await res.json();
    return { ok: true, taps: new Map(Object.entries(said.taps ?? {})), why: '' };
  } catch (e) {
    return { ok: false, why: String(e?.message ?? e) };
  }
}

// `taps` after an answer to an act on `path`: a new Map, the old untouched.
export function withTap(taps, path, tap) {
  const next = new Map(taps);
  if (tap) next.set(path, tap);
  else next.delete(path);
  return next;
}

// What a card says under its thumbs after an act, or '' for nothing.
export function noteFor(answer) {
  if (!answer.ok) return `not recorded: ${answer.why}`;
  if (!answer.kept) return 'recorded, but the picture was not kept: the pin budget is full (see mecha doctor)';
  return '';
}
