// The Personas tab's pure logic: where its requests go, and how a streamed
// run folds into the transcript. Kept out of the component so a test can
// import it (`web/test/persona.mjs`), as `library.js` is.
//
// A persona chat has a door of its own on the server (`persona_chat.rs`):
// every URL here is under `/api/personas` or `/api/persona-chat/{key}`, never
// the assistant's `/api/chat/{key}` — a page that mixed them up would be
// reading one conversation's words into the other.

import { changesOf } from './tomlform.js';
import { isDirty as mdDirty } from './mdform.js';
import { stillOut } from './picture.js';
import { thumbUrl } from './library.js';

// A persona chat key, exactly as the server mints one: `p-` and twelve hex.
const KEY = /^p-[0-9a-f]{12}$/;

export function isPersonaKey(key) {
  return typeof key === 'string' && KEY.test(key);
}

// A path with the library's unlock token, when there is one. The token rides
// as a query parameter because `EventSource` cannot send a body or a header.
export function withUnlock(path, token) {
  if (!token) return path;
  const sep = path.includes('?') ? '&' : '?';
  return `${path}${sep}unlock=${encodeURIComponent(token)}`;
}

// The suffixes each builder below accepts, and so every endpoint this page
// can reach. The docs demo's guard (`website/scripts/check-demo.mjs`) cannot
// see through a builder — its scan wants a literal after `fetch(` — so it
// imports `ENDPOINTS` instead, and the builders refuse any suffix not listed
// here: a new endpoint is added to this list or it throws, and the list is
// then what `check-demo` holds the demo's routes to (review of #415).
const PERSONA_SUFFIXES = ['/chats', '/resume', '/files', '/lock', '/frame', '/image-touching', '/image-settings', '/sources', '/sources/remove', '/sources/file', '/sources/text', '/review', '/approve', '/reject', '/memory', '/week', '/routine/cell', '/routine/draft', '/routine/draft/approve', '/life/draft', '/life/draft/approve', '/people', '/people/proposal', '/people/proposal/accept'];
const CHAT_SUFFIXES = ['', '/events', '/send', '/cancel', '/file', '/upload', '/cited', '/save', '/call', '/call-regenerate', '/jobs/order', '/picture/act', '/picture/taps'];

export const ENDPOINTS = [
  '/api/personas',
  '/api/personas/authoring',
  '/api/personas/relationships',
  '/api/personas/groups',
  ...PERSONA_SUFFIXES.map((s) => `/api/personas/X${s}`),
  ...CHAT_SUFFIXES.map((s) => `/api/persona-chat/X${s}`),
  // One person in her network, and the events on her tie to them.
  '/api/personas/X/people/X',
  '/api/personas/X/people/X/events',
  '/api/personas/X/people/X/events/X',
];

// A person's or an event's id: 32 hex characters, as the store mints them.
const NETWORK_ID = /^[0-9a-f]{32}$/;

// The URL of one person in her network, or of an event on her tie to them.
// An id that is not one the store mints is refused here, so the page can
// never address a path the server does not route.
export function personUrl(name, id, event = null, token = null) {
  if (!NETWORK_ID.test(id ?? '')) throw new Error(`not a person's id: ${id}`);
  let path = `/api/personas/${encodeURIComponent(name)}/people/${id}`;
  if (event === '') path += '/events';
  else if (event != null) {
    if (!NETWORK_ID.test(event)) throw new Error(`not an event's id: ${event}`);
    path += `/events/${event}`;
  }
  return withUnlock(path, token);
}

// The picture-settings presets: nothing set — the layer below, the chat's on
// a persona's page and the model's own on the chat's (the owner,
// 2026-10-11) — mecha-a3's guided setting (G3: cfg 3, 30 steps,
// res_multistep/beta, the fixed negative; 2026-10-11), and the turbo model at
// its own defaults. A preset replaces every field, so nothing of the last one
// is left behind; turbo takes none of a standard chat's numbers
// (`sampling::Tuning::over`).
export const IMAGE_PRESETS = {
  default: {},
  guided: { model: 'standard', cfg: 3, steps: 30, sampler: 'res_multistep', scheduler: 'beta', negative: true },
  turbo: { model: 'turbo' },
};

// The body the image-settings routes take: what the owner set, with `patch`
// laid over it. A field patched to null is unset — the layer below — and an
// explicit `standard` or negative `false` is sent as itself, since it
// overrides a chat that chose otherwise.
export function imageSettingsBody(set, patch, token) {
  const next = { ...(set ?? {}), ...patch };
  const field = (k) => (next[k] === null || next[k] === undefined || next[k] === '' ? undefined : next[k]);
  const model = field('model');
  return {
    model: model === 'turbo' || model === 'standard' ? model : undefined,
    cfg: field('cfg') === undefined ? undefined : Number(next.cfg),
    steps: field('steps') === undefined ? undefined : Number(next.steps),
    sampler: field('sampler'),
    scheduler: field('scheduler'),
    negative: next.negative === true || next.negative === false ? next.negative : undefined,
    unlock: token ?? undefined,
  };
}

// A preset's body: every field from the preset alone.
export function presetBody(name, token) {
  return imageSettingsBody({}, IMAGE_PRESETS[name], token);
}

export function listUrl(token) {
  return withUnlock('/api/personas', token);
}

// What a new persona can be made from: templates, groups, characters.
export function authoringUrl(token) {
  return withUnlock('/api/personas/authoring', token);
}

// The portrait a half-made persona keeps when the character list changes
// under it — a relock takes locked characters out of the list, and a choice
// the page can no longer show must not be sent as if it could.
export function keptCharacter(chosen, characters) {
  return chosen && (characters ?? []).includes(chosen) ? chosen : '';
}

// A name as the store will hold it — or null when it cannot be one: the
// server says why on create, this only saves a round trip for the obvious.
export function personaName(typed) {
  const name = (typed ?? '').trim().toLowerCase();
  const reserved = ['files', 'groups', 'relationships', 'voices', 'scenarios', 'removed', 'sessions'];
  return /^[a-z0-9][a-z0-9_-]{0,63}$/.test(name) && !reserved.includes(name) ? name : null;
}

// The three files the page edits, in the order it shows them; Settings is
// always the last tab (`personaTabs`), after the parts that are on.
export const OWNER_FILES = [
  ['identity', 'Who they are'],
  ['motivation', 'What they want'],
  ['settings', 'Settings'],
];

// The persona editor's tabs, in order: its two prose files, then each part
// that is on (`shows`, from the list: memories, the week and the people,
// those two behind the world feature too), then Settings, always last
// (owner, 2026-11-02). A row from a server that says nothing shows them all.
export function personaTabs(shows, world) {
  const on = (k) => shows?.[k] ?? true;
  // The owner files in their own order, Settings held back to close the row,
  // so a file added to OWNER_FILES gets a tab without this changing.
  const files = OWNER_FILES.map(([f]) => f).filter((f) => f !== 'settings');
  return [
    ...files,
    ...(on('memories') ? ['memories'] : []),
    ...(world && on('week') ? ['week'] : []),
    ...(world && on('people') ? ['people'] : []),
    'settings',
  ];
}

// One of a persona's files, by its listed name: to download (`file`) or to
// read as text (`text`). The server finds it in the persona's own listing.
export function sourceFileUrl(name, file, what, token = null) {
  const base = personaUrl(name, what === 'text' ? '/sources/text' : '/sources/file', token);
  return `${base}${base.includes('?') ? '&' : '?'}file=${encodeURIComponent(file)}`;
}

// An earlier chat's line in the list: what it was about, as the memory
// writer summed it up, else the goal it was opened with, else how the owner
// opened it — and `null` when none, for the page to show the day.
export function chatHeadline(h) {
  for (const v of [h?.summary, h?.goal, h?.opener]) {
    const t = (v ?? '').trim();
    if (t) return t;
  }
  return null;
}

export function personaUrl(name, suffix, token) {
  if (!PERSONA_SUFFIXES.includes(suffix)) throw new Error(`not a persona endpoint: ${suffix}`);
  return withUnlock(`/api/personas/${encodeURIComponent(name)}${suffix}`, token);
}

// A chat's URL. A key that is not a persona key is refused here, so this
// page can never address an assistant chat by mistake.
export function chatUrl(key, suffix = '', token = null) {
  if (!isPersonaKey(key)) throw new Error(`not a persona chat key: ${key}`);
  if (!CHAT_SUFFIXES.includes(suffix)) throw new Error(`not a persona chat endpoint: ${suffix}`);
  return withUnlock(`/api/persona-chat/${key}${suffix}`, token);
}

// A picture in the chat's workspace, as an `<img>` asks for it: the tool's
// own workspace-relative path, the chat's own door (`persona_chat::download`).
export function fileUrl(key, path, token = null) {
  return withUnlock(`${chatUrl(key, '/file')}?path=${encodeURIComponent(path)}`, token);
}

// A cited page as the chat read it, the quote marked (`persona_chat::cited`):
// the page the persona says it cited, or — where the quote was found on
// another — that one.
export function citedUrl(key, check, token = null) {
  const page = check.found ?? check.cited;
  const q = new URLSearchParams({ file: check.file, quote: check.quote ?? '' });
  if (page != null) q.set('page', String(page));
  return withUnlock(`${chatUrl(key, '/cited')}?${q}`, token);
}

// A reply cut at its citations: plain text, and each citation with its
// check (§10.4). `checks` is a list of [raw, check] pairs already matched
// to this reply's citations, in order (`citeEntries`).
export function citeSegments(text, matched) {
  const out = [];
  let pos = 0;
  for (const [raw, check] of matched ?? []) {
    const at = text.indexOf(raw, pos);
    if (at === -1) continue;
    if (at > pos) out.push({ text: text.slice(pos, at) });
    out.push({ text: raw, check });
    pos = at + raw.length;
  }
  if (pos < text.length || out.length === 0) out.push({ text: text.slice(pos) });
  return out;
}

// Each answer's citations paired with the check the server made of *that*
// citation (review of #465). The server checks each reply against what the
// chat had read by then, so one quote can be "no such file" before its page
// was read and "quoted" after: keyed by text alone, the last would answer
// for both. Paired from the end, occurrence by occurrence, because the
// server's checks run over everything the chat ever held while a compacted
// chat's page shows only its later answers. Returns, per entry index, the
// [raw, check] pairs `citeSegments` takes.
export function citeEntries(entries, checks) {
  const byRaw = new Map();
  for (const c of checks ?? []) {
    if (!c?.raw) continue;
    if (!byRaw.has(c.raw)) byRaw.set(c.raw, []);
    byRaw.get(c.raw).push(c);
  }
  const out = new Map();
  if (byRaw.size === 0) return out;
  for (let i = entries.length - 1; i >= 0; i--) {
    const e = entries[i];
    if (e?.kind !== 'assistant' || !e.text) continue;
    const found = [];
    for (const raw of byRaw.keys()) {
      for (let at = e.text.indexOf(raw); at !== -1; at = e.text.indexOf(raw, at + raw.length)) {
        found.push({ at, raw });
      }
    }
    found.sort((a, b) => a.at - b.at);
    // Overlapping finds keep the first.
    const kept = [];
    let end = 0;
    for (const f of found) {
      if (f.at < end) continue;
      kept.push(f);
      end = f.at + f.raw.length;
    }
    const pairs = [];
    for (let k = kept.length - 1; k >= 0; k--) {
      const list = byRaw.get(kept[k].raw);
      // More on the page than were checked: the earliest check stands in.
      const check = list.length > 1 ? list.pop() : list[0];
      pairs.unshift([kept[k].raw, check]);
    }
    out.set(i, pairs);
  }
  return out;
}

// What a citation's check says, in a word and in full. A quote that is
// there is quoted — never "verified": a real quote can support the wrong
// claim, and that is not checked (§10.4).
export function citeNote(check) {
  switch (check?.status) {
    case 'quoted':
      return { tone: 'ok', label: 'quoted', title: 'The quote is in the file. Quoted, not checked for support.' };
    case 'other_page':
      return { tone: 'warn', label: `on p. ${check.found}`, title: `The quote is in the file, on page ${check.found}, not the page cited. Quoted, not checked for support.` };
    case 'not_found':
      return { tone: 'bad', label: 'not in the file', title: 'This quote is not in what the chat read of the file.' };
    case 'no_such_file':
      return { tone: 'bad', label: 'no such file', title: 'Not one of the files this chat read.' };
    case 'not_read':
      return { tone: 'muted', label: 'file not read', title: 'One of its files, but this chat had not read it when it quoted it.' };
    case 'cannot_check':
      return { tone: 'muted', label: "can't check", title: 'This file is in a script without spaces between words, which the check cannot compare.' };
    case 'too_short':
      return { tone: 'muted', label: 'too short to check', title: 'Too short to tell a quote from a coincidence.' };
    default:
      return { tone: 'muted', label: 'unchecked', title: 'Not checked.' };
  }
}

// Whether a citation opens a page: only where the quote was found.
export function citeOpens(check) {
  return check?.status === 'quoted' || check?.status === 'other_page';
}

// Where the edit modal's mask goes up: this chat's `inbox/`, never the
// assistant's (`persona_chat::upload`).
export function uploadUrl(key, name, token = null) {
  return withUnlock(`${chatUrl(key, '/upload')}?name=${encodeURIComponent(name)}`, token);
}

// Whether one editor tab holds unsaved changes: its text (the open tab's
// is `text`, another tab's its kept `draft`) or its form draft — what the
// lock switch waits on (review of #491). The open tab's own Save and
// form/text switch read the same two checks split, as `textDirty` and
// `formDirty`.
export function fileUnsaved(v, text = v?.draft) {
  if (!v) return false;
  if (text != null && text !== v.text) return true;
  if (!v.formDraft || !v.form) return false;
  if (v.form.form) return Object.keys(changesOf(v.form.form, v.form.values, v.formDraft)).length > 0;
  return v.form.doc ? mdDirty(v.form.doc, v.formDraft) : false;
}

// The tabs of an open editor with unsaved changes, in the editor's order.
export function unsavedFiles(editing) {
  if (!editing?.files) return [];
  return OWNER_FILES.map(([f]) => f).filter((f) =>
    fileUnsaved(editing.files[f], f === editing.file ? editing.text : editing.files[f]?.draft),
  );
}

// Whether locking must wait: without the library's unlock, locking hides
// the persona at once and the page goes back to the list — the editor and
// its drafts with it. Unlocking, or locking with the unlock in hand, hides
// nothing (review of #491).
export function lockWaits({ chosen, token, editing }) {
  return Boolean(chosen && !chosen.locked && !token && unsavedFiles(editing).length);
}

// What an editor save must carry across its reload, per file: the mode each
// tab was in, and for every file but the one just saved, its unsaved text
// draft and its unsaved form draft. The reload replaces every file's entry,
// so anything not named here is dropped — which is how form drafts went
// missing on the first cut (review of #430), as text drafts had (#420).
export function keptEdits(files, saved) {
  const out = {};
  for (const [f, v] of Object.entries(files ?? {})) {
    const keep = { asText: v.asText };
    if (f !== saved) {
      if (v.draft != null && v.draft !== v.text) keep.draft = v.draft;
      if (v.formDraft) keep.formDraft = v.formDraft;
    }
    out[f] = keep;
  }
  return out;
}

// The list, split as the page shows it: personas a chat proposed and the
// owner has not yet read (the Waiting section, ruled 2026-10-01), and the
// rest. An owner's own unapproved persona is not "waiting" — nobody proposed
// it — and stays in the list with its badge.
export function splitWaiting(personas) {
  const waiting = [];
  const rest = [];
  for (const p of personas ?? []) (isProposal(p) ? waiting : rest).push(p);
  return { waiting, rest };
}

// One rule for the list, the review card and the hidden start box: a
// persona a chat proposed, still waiting (the server sends `waiting` only
// for those; the owner check is the page's second guard).
export function isProposal(p) {
  return !!p?.waiting && p.origin !== 'owner';
}

// Where a proposal came from, as the library says it of a candidate: one
// proposed in a conversation that had read outside content is read with that
// in mind. Anything this page does not know reads as the cautious one.
export function proposalOrigin(origin) {
  if (origin === 'model_clean') return 'proposed in a chat';
  return 'proposed in a chat that had read outside content — read it before approving';
}

export function relationshipLabel(p) {
  const r = p?.relationship ?? [];
  return r.length ? r.join(' · ').replaceAll('_', ' ') : '';
}

// The state a streamed run folds into: the transcript so far, the answer
// still arriving, and whether a run is live.
// What a tool row says. A call the tool refused with instructions and the
// persona then made again reads as retried, not failed — "failed" twice
// before a picture arrived read as broken to the owner (2026-09-30).
export function toolStatus(entries, i) {
  const e = entries[i];
  if (e.is_error == null) return 'running';
  if (!e.is_error) return 'done';
  // Within the same turn only: the owner's next message ends the search, or
  // a failure reads "retried" because the tool ran again days later
  // (review of #431).
  const after = entries.slice(i + 1);
  const turnEnd = after.findIndex((x) => x.kind === 'user');
  const sameTurn = turnEnd === -1 ? after : after.slice(0, turnEnd);
  const again = sameTurn.some((x) => x.kind === 'tool' && x.name === e.name);
  return again ? 'retried' : 'failed';
}

const DOING = {
  image_generate: 'drawing a picture',
  video_generate: 'making a clip',
  video_prompt_guide: 'reading the video guide',
  image_view: 'looking at an image',
  web_search: 'searching the web',
  fs_read: 'reading a file',
};

export const toolPhrase = name => Object.hasOwn(DOING, name) ? DOING[name] : null;

export const clockOf = (ms) => {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
};

// The line under a run that has not answered yet, so a slow local model
// never looks broken (owner, 2026-09-30): the tool it is waiting on and for
// how long, else that the persona is typing. Nothing once text streams, and
// nothing when no run is live.
export function waitingLine(run, display, now) {
  if (!run?.running || run.streaming) return null;
  const pending = [...(run.entries ?? [])].reverse().find((e) => e.kind === 'tool' && e.is_error == null);
  if (pending) {
    const doing = toolPhrase(pending.name) ?? `using ${pending.name}`;
    return pending.started ? `${doing}… ${clockOf(now - pending.started)}` : `${doing}…`;
  }
  return `${display} is typing`;
}

// The transcript a page re-reads mid-run has every finished tool call, not
// the one still running; the server names that one (`working`), and it is
// put back as a pending row with its real start, so a reload during a long
// render still reads "drawing a picture… 1:24" (review of #431).
// `now` is this page's clock. The server says how long the tool has run
// (`elapsed_ms`), not when it began by its clock, so a phone whose clock is
// off still counts from the right moment (review of #431).
export function withWorking(entries, working, now = Date.now()) {
  if (!working?.id || entries.some((e) => e.kind === 'tool' && e.id === working.id)) return entries;
  const elapsed = Number(working.elapsed_ms);
  const started = Number.isFinite(elapsed) ? now - elapsed : undefined;
  return [...entries, { kind: 'tool', id: working.id, name: working.name, is_error: null, started }];
}

// A picture drawn past its turn (§5.4) is no longer `working` — the turn
// handed it off — so the server names it apart (`job`), with how long it has
// run, and the row still being drawn takes its start from that: a reload
// mid-render still reads "drawing a picture… 1:24". Only the row the job
// answers, and only while it is still out.
export function withJob(entries, job, now = Date.now()) {
  const elapsed = Number(job?.elapsed_ms);
  if (!job?.id || !Number.isFinite(elapsed)) return entries;
  return entries.map((e) => (e.kind === 'tool' && e.id === job.id && stillOut(e) ? { ...e, started: now - elapsed } : e));
}

export function emptyRun(entries = [], taint = null, citations = []) {
  // `crisisSeq` carries on past the entries it numbered, so ids never repeat
  // within a page's life of the chat.
  const seq = entries.filter((e) => e.kind === 'crisis').length;
  return { entries, streaming: null, running: false, taint, crisisSeq: seq, citations };
}

// Move text still streaming into the transcript as the answer it became.
function flush(state) {
  if (state.streaming == null || state.streaming === '') return { ...state, streaming: null };
  return {
    ...state,
    entries: [...state.entries, { kind: 'assistant', text: state.streaming }],
    streaming: null,
  };
}

// What only the page holds: the server's transcript has users, answers and
// tools, and nothing of a notice or a steer that never reached the run.
function pageOnly(e) {
  return e.kind === 'notice' || e.kind === 'crisis' || (e.queued && e.delivery === 'discarded');
}

// A message no run has read yet, waiting for a turn of its own.
function stillWaiting(e) {
  return e.queued && e.delivery == null;
}

// The transcript after a finished run: the server's, which has the whole
// answer — the part that streamed before a late subscriber arrived too —
// with what only the page held carried across, in the order it arrived.
// Re-reading without this deleted the failure notice and the "not
// delivered" receipt one round trip after drawing them (review of #415).
// Then the messages still waiting, last, in the order they will be sent:
// the server's list when the read has one (a reloaded page has nothing of
// its own), else the page's.
export function settle(serverEntries, local, waiting = null) {
  const queued = waiting
    ? waiting.map((w) => ({ kind: 'user', text: w.text, queued: true, request_id: w.request_id ?? null, delivery: null }))
    : local.entries.filter(stillWaiting);
  return [...(serverEntries ?? []), ...local.entries.filter(pageOnly), ...queued];
}

function markDelivery(state, ids, delivery) {
  const wanted = new Set(ids);
  return {
    ...state,
    entries: state.entries.map((e) => (e.queued && wanted.has(e.request_id) ? { ...e, delivery } : e)),
  };
}

// Fold one server-sent event into the run. Unknown events change nothing:
// the server may grow a kind this page does not draw yet.
export function applyEvent(state, ev) {
  switch (ev?.type) {
    // A waiting message's turn starting takes its bubble out of the queue:
    // the same words, now the turn's (matched by receipt).
    case 'user': {
      const s = flush(state);
      const entries = ev.request_id ? s.entries.filter((e) => !(e.queued && e.request_id === ev.request_id)) : s.entries;
      return { ...s, running: true, entries: [...entries, { kind: 'user', text: ev.text, request_id: ev.request_id ?? null }] };
    }
    // Once per receipt: a message that raced into a run and back to the
    // line is announced twice, and is one bubble.
    case 'queued':
      if (ev.request_id && state.entries.some((e) => e.queued && e.request_id === ev.request_id)) return state;
      return {
        ...state,
        entries: [...state.entries, { kind: 'user', text: ev.text, queued: true, request_id: ev.request_id ?? null, delivery: null }],
      };
    // A steer's receipt: taken into the run, or arrived too late for it.
    // Without these a steered bubble reads "queued" forever (review of #415).
    case 'queued_delivered':
      return markDelivery(state, [ev.request_id], 'delivered');
    case 'queued_discarded':
      return markDelivery(state, ev.request_ids ?? [], 'discarded');
    case 'delta':
      return { ...state, running: true, streaming: (state.streaming ?? '') + ev.text };
    case 'tool': {
      const s = flush(state);
      // `started` is the page's clock, for the "drawing a picture… 1:24"
      // line: a local model can take minutes on an image. (A re-read takes
      // it from the server's `working.since` instead — `withWorking`.)
      // `version_of`: the harness's Regenerate says live which picture this
      // one is a version of, as the transcript does (IMAGE-DESIGN.md §5.4).
      const entry = { kind: 'tool', id: ev.id, name: ev.name, is_error: null, started: Date.now() };
      if (ev.version_of) entry.version_of = ev.version_of;
      return { ...s, entries: [...s.entries, entry] };
    }
    // The preview is kept: its first line names the picture a finished
    // `image_generate` drew, which the page shows under the row (`picture.js`).
    // The server's `deferred` mark rides along: it is what makes another
    // deferring tool's row still out, and its clip playable
    // (BACKGROUND-JOBS-DESIGN.md §9).
    case 'tool_result':
      return {
        ...state,
        entries: state.entries.map((e) =>
          e.kind === 'tool' && e.id === ev.id
            ? { ...e, is_error: ev.is_error, preview: ev.preview, ...(ev.deferred ? { deferred: true } : {}) }
            : e,
        ),
      };
    // The crisis sensor fired and the persona paused: the plain voice's
    // message, drawn as its own card — not the persona's words (§12.2).
    // Each card has its own id, so closing one survives a re-read that moves
    // it (review of #418: keyed by position, a closed card re-opened).
    case 'crisis': {
      const s = flush(state);
      const seq = (s.crisisSeq ?? 0) + 1;
      return { ...s, crisisSeq: seq, entries: [...s.entries, { kind: 'crisis', text: ev.text, id: `crisis-${seq}` }] };
    }
    // A call refused before it ran: the row says so, with the reason.
    // A refused call gets no result: its pending row is closed as failed, or
    // the waiting line would count it for the rest of the run (review of #431).
    case 'denied': {
      const at = state.entries.findLastIndex((e) => e.kind === 'tool' && e.name === ev.name && e.is_error == null);
      const entries = at === -1 ? state.entries : state.entries.map((e, i) => (i === at ? { ...e, is_error: true } : e));
      return { ...state, entries: [...entries, { kind: 'notice', text: `${ev.name} refused: ${ev.reason}` }] };
    }
    case 'notice':
      return { ...state, entries: [...state.entries, { kind: 'notice', text: ev.text }] };
    // Every citation in the chat, checked: the server sends them all, so
    // they replace what the page had (§10.4).
    case 'citations':
      return { ...state, citations: ev.checks ?? [] };
    case 'done': {
      const s = flush(state);
      const entries = ev.ok ? s.entries : [...s.entries, { kind: 'notice', text: ev.error || 'the turn failed' }];
      // What the run touched, as the transcript's chip reads it.
      const taint = { private: !!ev.taint_private, untrusted: !!ev.taint_untrusted };
      return { ...s, entries, running: false, taint };
    }
    default:
      return state;
  }
}

// The chip's words for what a conversation has touched, or '' for nothing.
export function taintLabel(taint) {
  if (!taint) return '';
  return [taint.private && 'private', taint.untrusted && 'untrusted'].filter(Boolean).join(' + ');
}

// The dose meters, in a line; '' when they are off.
// Seconds on calls, as the meters say them: minutes, an hour and minutes past
// the hour, and "under a minute" rather than a zero that reads as no call.
export function callTime(secs) {
  if (secs <= 0) return '0 min';
  if (secs < 60) return 'under a minute';
  const m = Math.round(secs / 60);
  return m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

// What a call's hang-up reports (§11), or null when there is nothing to: its
// seconds since the line first carried it, and the binding serve named. A
// call the worker took that never got past connecting still reports, with
// zero seconds, so serve lets its binding go (review of #483).
export function hangUpReport({ since, callId, now }) {
  if (since == null && callId == null) return null;
  const seconds = since == null ? 0 : Math.max(0, Math.round((now - since) / 1000));
  return { seconds, call: callId ?? undefined };
}

export function doseLine(dose) {
  if (!dose) return '';
  // A store that could not be read is not zero turns (review of #418).
  if (dose.unread) return 'usage meters unreadable';
  const parts = [`${dose.turns_today} today`, `${dose.turns_7d} this week`];
  if (dose.late_night_7d) parts.push(`${dose.late_night_7d} late at night`);
  // Call time, beside the turns rather than in them (§11: voice raises
  // attachment, so the meters count minutes on calls too).
  if (dose.call_secs_7d) parts.push(`calls ${callTime(dose.call_secs_today ?? 0)} today, ${callTime(dose.call_secs_7d)} this week`);
  if (dose.skipped) parts.push(`${dose.skipped} unreadable record${dose.skipped === 1 ? '' : 's'} not counted`);
  return parts.join(' · ');
}

// A file in a persona's reach, as its row says it (§10): whether a chat can
// read it without waiting, and how big it is. Shared files say where from —
// `@kelp/…` is a group's, `@all/…` everyone's.
export function sourceLine(s) {
  const size = s.bytes >= 1048576 ? `${(s.bytes / 1048576).toFixed(1)} MB` : `${Math.max(1, Math.round(s.bytes / 1024))} KB`;
  // `@group:all/` is a group literally called `all` (files.rs `roots`).
  const group = s.name.slice(1, s.name.indexOf('/')).replace(/^group:/, '');
  const from = !s.shared ? '' : s.name.startsWith('@all/') ? ' · every persona' : ` · group ${group}`;
  return `${size} · ${sourceState(s)}${from}`;
}

// The read state alone, for a file's tile; the tile's title carries the
// whole `sourceLine`. `unreadable` is why it never will be read (the
// reader's own words); it outranks a queued read.
export function sourceState(s) {
  return s.unreadable
    ? 'not readable'
    : s.processing
      ? 'reading…'
      : s.ready
        ? 'ready'
        : s.on_request
          ? 'read when asked'
          : 'not read yet';
}

// A file's kind as its tile badges it, from the name's extension — the
// same set the add control accepts. Anything else says its own extension.
export function fileKind(name) {
  const ext = /\.([^./]+)$/.exec(name)?.[1]?.toLowerCase() ?? '';
  if (['png', 'jpg', 'jpeg', 'webp', 'gif'].includes(ext)) return 'IMG';
  if (['md', 'markdown'].includes(ext)) return 'MD';
  return ext ? ext.slice(0, 4).toUpperCase() : 'FILE';
}

// ─── The avatar's framing ────────────────────────────────────────────────
// A portrait drawn into the round avatar with `object-fit: cover`. The frame
// (`State::frame`, set by the owner) is `object-position` — `x` and `y` say
// how far across what is hidden the picture has slid, 0 its left or top
// edge, 1 its right or bottom, so it never leaves a gap — and how far in,
// scaled about that same point, which stays put as it zooms.
// Unplaced, it leans to the top: portraits are people, and a tall one
// cropped at its middle shows a chest (owner report, 2026-10-01).
export const DEFAULT_FRAME = Object.freeze({ x: 0.5, y: 0.2, zoom: 1 });
export const MAX_FRAME_ZOOM = 4; // `persona::MAX_FRAME_ZOOM`

const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));

// A frame the server sent, held to what it accepts; anything else is the
// default rather than a broken picture. Always a fresh object: the editor
// binds its zoom slider into what this returns, and a write into the frozen
// default threw (review of #473).
export function frameOf(frame) {
  const ok = (v) => typeof v === 'number' && Number.isFinite(v);
  if (!frame || !ok(frame.x) || !ok(frame.y) || !ok(frame.zoom)) return { ...DEFAULT_FRAME };
  return { x: clamp(frame.x, 0, 1), y: clamp(frame.y, 0, 1), zoom: clamp(frame.zoom, 1, MAX_FRAME_ZOOM) };
}

// The picture an avatar `size` CSS pixels wide loads: the library's small
// JPEG unless the frame zooms it past what that holds at a phone's three
// device pixels. An avatar is filled by the picture's short side, which in a
// thumbnail 512 px long is 341 for a 2:3 portrait and 288 for 9:16, so 96 CSS
// pixels (288 device) is the most it holds for every portrait (review of
// #736).
export const THUMB_AVATAR = 96;
export function avatarSrc(portrait, frame, size) {
  return size * frameOf(frame).zoom > THUMB_AVATAR ? portrait : thumbUrl(portrait);
}

// The `<img>`'s style for a frame.
export function frameStyle(frame) {
  const f = frameOf(frame);
  const at = `${+(f.x * 100).toFixed(2)}% ${+(f.y * 100).toFixed(2)}%`;
  return `object-position:${at};transform-origin:${at};transform:scale(${+f.zoom.toFixed(3)})`;
}

// A drag of `dx`, `dy` pixels across an avatar `size` pixels wide, over a
// picture `aspect` (width / height) wide. The picture follows the finger.
//
// Along one axis, with the picture `cover`-fitted to `R` pixels in a box of
// `S` and scaled by `z` about the same point `object-position` picks, the
// picture's point `u` lands at `X = z·u + p·(S − z·R)` — so a drag of `dX`
// moves `p` by `−dX / (z·R − S)`, and an axis with nothing hidden to pan to
// (`z·R = S`: a square at zoom 1, or a tall picture's width) does not move
// at all, rather than changing a frame the circle cannot show (review of
// #473).
export function dragFrame(frame, dx, dy, size, aspect = 1) {
  const f = frameOf(frame);
  const S = Math.max(1, size);
  const a = Number.isFinite(aspect) && aspect > 0 ? aspect : 1;
  const pan = (p, d, R) => {
    const room = f.zoom * R - S;
    return room > 0.5 ? clamp(p - d / room, 0, 1) : p;
  };
  return { ...f, x: pan(f.x, dx, S * Math.max(1, a)), y: pan(f.y, dy, S * Math.max(1, 1 / a)) };
}

// The owner's words in their own bubble: a chat opened with a goal sends it
// ahead of the first message, as "(What I want from this conversation: …)",
// so the model reads it — but it is the harness's framing, not something
// the owner typed (the owner's ask, 2026-10-01).
const GOAL_PREAMBLE = /^\(What I want from this conversation: [^\n]*\)\n\n/;
export function ownWords(text) {
  return (text ?? '').replace(GOAL_PREAMBLE, '');
}

// Consecutive calls to the same tool, drawn as one row ("file_read ×6"):
// `first` says whether entry `i` starts a run (the rest are not drawn), and
// `count` how long it is. A call `plain` says no to — one that drew a
// picture, which is the answer and not a detail — stands alone, as does a
// failed one, which the row reports.
export function toolRun(entries, i, plain = () => true, failed = () => false) {
  const e = entries[i];
  const joins = (x) => x?.kind === 'tool' && x.name === e.name && plain(x) && !failed(x);
  if (!joins(e)) return { first: true, count: 1 };
  if (i > 0 && joins(entries[i - 1])) {
    return { first: false, count: 0 };
  }
  let count = 1;
  while (joins(entries[i + count])) count++;
  return { first: true, count };
}

// A reply's checked citations swapped for placeholders before its Markdown
// is parsed, and drawn back from them after (`ChatProse`): a citation
// holding a backtick, a `*` pair or a bare URL would otherwise be split
// across the parser's nodes and lose its badge silently (review of #479).
// The placeholders are private-use characters a reply does not contain.
const MARK_OPEN = '\uE000';
const MARK_CLOSE = '\uE001';
//
// One check per citation text in a reply: `citeEntries` pairs occurrence by
// occurrence across replies, but two occurrences inside one reply were
// checked against the same received state, so they cannot differ — the
// collapse here is known and safe (review of #479).
export function citeMark(text, cites) {
  const byRaw = new Map((cites ?? []).map(([r, c]) => [r, c]).reverse());
  const marks = [];
  // The placeholder characters themselves are dropped from the reply first:
  // a reply relaying a paper could hold them, and one would then show raw
  // or replay another citation's badge (review of #479).
  let out = (text ?? '').replace(/[\uE000\uE001]/g, '');
  for (const [r, check] of byRaw) {
    if (!r || !out.includes(r)) continue;
    out = out.split(r).join(`${MARK_OPEN}${marks.length}${MARK_CLOSE}`);
    marks.push({ text: r, check });
  }
  return { text: out, marks };
}

// A parsed text node cut at the placeholders it holds, each drawn back as
// its citation.
export function citeUnmark(v, marks) {
  if (!marks?.length || !v.includes(MARK_OPEN)) return [{ text: v }];
  const out = [];
  const re = new RegExp(`${MARK_OPEN}(\\d+)${MARK_CLOSE}`, 'g');
  let pos = 0;
  for (const m of v.matchAll(re)) {
    if (m.index > pos) out.push({ text: v.slice(pos, m.index) });
    const mark = marks[Number(m[1])];
    out.push(mark ? { text: mark.text, check: mark.check } : { text: m[0] });
    pos = m.index + m[0].length;
  }
  if (pos < v.length) out.push({ text: v.slice(pos) });
  return out;
}

// What a persona remembers, as its curation page shows it (§9.8): what is
// waiting on the owner first, across every kind, then each kind's kept
// records. `data` is `GET /api/personas/{name}/memory`; a missing list is
// an empty one, so an older server never breaks the page.
export const MEMORY_KINDS = [
  ['episodes', 'Conversations'],
  ['persona', 'About itself'],
  ['user', 'About you'],
  ['inferred', 'Its guesses about you'],
];

export function memorySections(data) {
  const lists = {
    episodes: data?.episodes ?? [],
    persona: data?.facts?.persona ?? [],
    user: data?.facts?.user ?? [],
    inferred: data?.facts?.inferred ?? [],
  };
  const waiting = [];
  const kept = {};
  for (const [kind] of MEMORY_KINDS) {
    kept[kind] = [];
    for (const r of lists[kind]) {
      // `section`, not `kind`: the server's `kind` is stated/observed/inferred.
      (r.status === 'candidate' ? waiting : kept[kind]).push({ ...r, section: kind });
    }
  }
  return { waiting, kept, empty: !waiting.length && MEMORY_KINDS.every(([k]) => !kept[k].length) };
}

// A record's line of text, whichever kind it is.
export function memoryText(r) {
  return r.section === 'episodes' ? r.summary : r.text;
}

// Only outside-origin records still in use can receive the owner's clean
// vouch. Active is included for records approved before clean approval existed.
export function canApproveMemoryClean(r) {
  return r?.origin === 'model_untrusted' && (r.status === 'candidate' || r.status === 'active');
}

export function memoryVouchLabel(r) {
  return r?.vouched_at ? 'approved as clean' : '';
}

const MEMORY_ACTIONS = ['approve', 'approve_clean', 'pin', 'unpin', 'correct', 'forget', 'share', 'unshare'];

// The body of one curation act. An action the server does not take is
// refused here, so the page can never send one.
export function memoryActBody(action, id, extra = {}, token = null) {
  if (!MEMORY_ACTIONS.includes(action)) throw new Error(`not a memory action: ${action}`);
  return { action, id, ...extra, unlock: token ?? undefined };
}

// Her week (PERSONA-LIFE-DESIGN.md §15), as `GET /api/personas/{name}/week`
// answers it. Her day runs 4am to 4am, as a time-use diary does, so a
// minute past 1439 is the next morning.
const DAY_START = 240;
const DAY_MINUTES = 1440;
// Midnight, in a day's own minutes.
const MIDNIGHT = 24 * 60;

// Why she has no days, said with its fix; the server's `why` is the CLI's.
export const WEEK_ABSENT = {
  off: 'Their days are off for this persona. Turn on Their days in the Life section of their Settings.',
  no_routine: 'They have no routine yet. Pick their kind of week below and their days are drawn from it.',
  no_cell: 'Their routine names no kind of week yet. Pick one below and their days are drawn from it.',
};

// Activities in a few groups the week view colours by.
export const ACTIVITY_GROUP = {
  sleep: 'rest', personal_care: 'rest', relaxing: 'rest',
  work: 'work', class: 'work', studying: 'work', volunteering: 'work',
  eating: 'home', cooking: 'home', housework: 'home', shopping: 'home', errands: 'home', caring: 'home',
  commute: 'move', travel: 'move', exercise: 'move', outing: 'move', sports_event: 'move',
  socializing: 'social', religion: 'social',
  tv: 'leisure', music: 'leisure', games: 'leisure', computer: 'leisure', hobbies: 'leisure', reading: 'leisure',
};

// Her kind of week (the routine's `cell`), as the picker offers it.
export const WEEK_CELLS = [
  ['student', 'Student'],
  ['full_time', 'Works full time'],
  ['full_time_parent', 'Works full time, a child under 13 at home'],
  ['part_time', 'Works part time'],
  ['at_home', 'Not working, under 65'],
  ['retired', 'Retired'],
];

// The owner-written constraints on the sampled filler, in one read-only
// line under the kind-of-week picker. A missing file gets its command in
// the component, where the persona's name is available.
export function lifeLine(life) {
  if (!life) return '';
  if (life.error) return `life.toml does not load: ${life.error}`;
  if (life.alone == null && life.household == null && life.sleep == null && life.never == null) return '';
  const parts = [];
  if (life.alone) parts.push('Lives alone');
  else if (life.household?.length) {
    parts.push(`Lives with ${life.household.map((h) => `${h.person} (${h.relation})`).join(', ')}`);
  } else parts.push('Household not named');
  if (life.sleep) parts.push(`usually sleeps ${life.sleep.bed}–${life.sleep.wake}`);
  if (life.never?.length) parts.push(`never ${life.never.map((a) => a.replace(/_/g, ' ')).join(', ')}`);
  return parts.join(' · ');
}

// The body of the owner's cell pick: the cell, the routine's digest as the
// page was shown it, and the week on screen. A cell the server does not
// draw is refused here, so the page can never send one.
export function cellBody(cell, data, date, token = null) {
  if (!WEEK_CELLS.some(([id]) => id === cell)) throw new Error(`not a kind of week: ${cell}`);
  return { cell, base: data?.routine?.digest ?? '', date: date ?? undefined, unlock: token ?? undefined };
}

// The body of the owner's doors to a waiting draft: the draft's digest as
// the page was shown it (approve, edit), the owner's text (edit), and the
// week on screen.
export function draftBody(data, date, token = null, text = undefined, notes = undefined) {
  return {
    digest: data?.routine?.draft?.digest ?? '',
    text,
    notes,
    date: date ?? undefined,
    unlock: token ?? undefined,
  };
}

// The life-draft doors have the same wire body, but their digest lives under
// `life`: keeping that choice here prevents a page from approving one draft
// with the other draft's digest.
export function lifeDraftBody(data, date, token = null, text = undefined) {
  return {
    digest: data?.life?.draft?.digest ?? '',
    text,
    date: date ?? undefined,
    unlock: token ?? undefined,
  };
}

const MONTH_NAMES = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

// The months a seasonal anchor runs in (1 = January), said shortly: '' for
// all year or none given, a span for a run of months (one that wraps the new
// year too, Nov–Feb), and a list otherwise.
export function monthsLine(months) {
  const set = new Set((months ?? []).filter((m) => m >= 1 && m <= 12));
  if (set.size === 0 || set.size === 12) return '';
  // Start the run just after a month it leaves out, so a span across the
  // new year reads in order.
  let first = 1;
  while (!(set.has(first) && !set.has(first === 1 ? 12 : first - 1))) first += 1;
  const order = Array.from({ length: 12 }, (_, i) => ((first - 1 + i) % 12) + 1).filter((m) => set.has(m));
  const span = order.every((m, i) => i === 0 || m === (order[i - 1] % 12) + 1);
  if (span && order.length > 2) return `${MONTH_NAMES[order[0] - 1]}–${MONTH_NAMES[order.at(-1) - 1]}`;
  return order.map((m) => MONTH_NAMES[m - 1]).join(', ');
}

const DAY_NAMES = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];

// A drafted anchor said in a line, as the owner reviews it: its days, its
// hours, its name, its activity, and how often it really happens.
export function anchorLine(a) {
  const days = a.days ?? [];
  const mask = days.reduce((m, d) => m | (1 << d), 0);
  const when =
    mask === 0b1111111 ? 'Daily'
    : mask === 0b0011111 ? 'Weekdays'
    : mask === 0b1100000 ? 'Weekends'
    : days.map((d) => DAY_NAMES[d] ?? '?').join(', ');
  const end = a.start_minute + a.minutes;
  const nextDay = end > 1440 ? '+1' : '';
  const activity = String(a.activity ?? '').replace(/_/g, ' ');
  const name = a.what && a.what !== a.activity ? `${a.what} (${activity})` : activity;
  const often = a.chance >= 1 ? 'always' : `${Math.round(a.chance * 100)}% of weeks`;
  const season = monthsLine(a.months);
  return `${when} ${dayClock(a.start_minute)}–${dayClock(end)}${nextDay} · ${name} · ${often}${season ? ` · ${season}` : ''}`;
}

// Her people (PERSONA-LIFE-DESIGN §6, §15). The closed sets the page offers,
// held to `network::Tie::ALL` and `EventKind::ALL` by the server's key test.
export const PEOPLE_TIES = [
  ['kin', 'kin'],
  ['romantic', 'partner'],
  ['ex', 'ex'],
  ['friend', 'friend'],
  ['colleague', 'colleague'],
  ['mentor', 'mentor'],
  ['neighbour', 'neighbour'],
  ['acquaintance', 'acquaintance'],
  ['rival', 'rival'],
];

export const PEOPLE_EVENTS = [
  ['met', 'met'],
  ['formed', 'became close'],
  ['strengthened', 'grew closer'],
  ['conflict', 'fell out'],
  ['reconciled', 'made up'],
  ['paused', 'lost touch'],
  ['ended', 'ended'],
  ['renewed', 'back in touch'],
];

// The Dunbar layers, innermost first.
export const PEOPLE_LAYERS = [5, 15, 50, 150];

export const PEOPLE_ABSENT = {
  off: 'Their people are off for this persona. Turn on Their people in the Life section of their Settings.',
};

// Each ring's radius on a 200-unit board, her at the centre: the four
// layers, then one ring for those not placed, then the outer band where
// ended ties are greyed (§15).
export const RINGS = { 5: 31, 15: 47, 50: 63, 150: 78, none: 88, ended: 96 };
// The rings innermost first.
export const RING_ORDER = [...PEOPLE_LAYERS, 'none', 'ended'];

// Her network's read, as it is or as it was on a day (§15's time slider).
export function peopleUrl(name, asOf = null, token = null) {
  let url = personaUrl(name, '/people', token);
  if (asOf) {
    if (!/^\d{4}-\d{2}-\d{2}$/.test(asOf)) throw new Error(`not a date: ${asOf}`);
    url += `${url.includes('?') ? '&' : '?'}as_of=${asOf}`;
  }
  return url;
}

// What accepting a proposal did, in a line.
export function acceptedLine(a) {
  if (!a) return '';
  const parts = [];
  if (a.added?.length) parts.push(`Added ${a.added.join(', ')}.`);
  if (a.already?.length) parts.push(`${a.already.join(', ')} ${a.already.length === 1 ? 'was' : 'were'} already in their network.`);
  if (a.waiting) parts.push(`${a.waiting} more still ${a.waiting === 1 ? 'waits' : 'wait'} below.`);
  return parts.join(' ') || 'Nothing to add.';
}

// Where each person sits: on their layer's ring, or the unplaced ring, or
// the ended band, spread evenly round it in name order from the top, so the
// same network lays out the same way every time.
export function ringLayout(people) {
  const rings = new Map();
  for (const p of people ?? []) {
    const e = p.edge ?? {};
    const ring = e.status === 'ended' ? 'ended' : (PEOPLE_LAYERS.includes(e.layer) ? e.layer : 'none');
    if (!rings.has(ring)) rings.set(ring, []);
    rings.get(ring).push(p);
  }
  const out = [];
  // Rings in a fixed order, innermost first, so the output is the same
  // whatever order the people came in.
  for (const ring of RING_ORDER) {
    const members = rings.get(ring);
    if (!members) continue;
    members.sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()) || a.id.localeCompare(b.id));
    const r = RINGS[ring];
    // Rings offset a little from one another so two rings' first members
    // never line up on the same spoke; by the rings' own order, said here
    // rather than left to how object keys happen to iterate (review of #803).
    const offset = (RING_ORDER.indexOf(ring) * Math.PI) / 7;
    members.forEach((p, i) => {
      const a = -Math.PI / 2 + offset + (2 * Math.PI * i) / members.length;
      out.push({
        id: p.id,
        name: p.name,
        ring,
        x: Math.round(r * Math.cos(a) * 100) / 100,
        y: Math.round(r * Math.sin(a) * 100) / 100,
        portrait: p.portrait ?? null,
        valence: p.edge?.valence ?? null,
        status: p.edge?.status ?? 'active',
        unvouched: Boolean(p.edge?.unreadable || p.edge?.unclean),
      });
    });
  }
  return out;
}

// Initials for a node without a portrait.
export function initials(name) {
  const words = String(name ?? '').trim().split(/\s+/).filter(Boolean);
  return (words.length > 1 ? words[0][0] + words[words.length - 1][0] : (words[0] ?? '?').slice(0, 2)).toUpperCase();
}

// One event on a timeline: when (as precisely as it was said), what, the
// tie and layer it names, and what it was about.
export function eventLine(e) {
  const what = PEOPLE_EVENTS.find(([k]) => k === e.event)?.[1] ?? 'an event this version cannot read';
  const parts = [what];
  const tie = e.label ?? PEOPLE_TIES.find(([k]) => k === e.tie)?.[1];
  if (tie) parts.push(tie);
  if (e.layer) parts.push(`closest ${e.layer}`);
  let line = `${e.when?.said ?? 'undated'} · ${parts.join(', ')}`;
  if (e.context) line += ` · ${e.context}`;
  return line;
}

// The body of the People tab's doors: the fields given, and the unlock.
export function personBody(fields, token = null) {
  const out = {};
  for (const [k, v] of Object.entries(fields ?? {})) if (v !== undefined) out[k] = v;
  if (token) out.unlock = token;
  return out;
}

export const WEEK_GROUPS = [
  ['rest', 'sleep and rest'],
  ['work', 'work and study'],
  ['home', 'home and errands'],
  ['move', 'out and about'],
  ['social', 'with people'],
  ['leisure', 'free time'],
  ['unknown', 'not named here'],
];

// A minute of her day as a clock time.
export function dayClock(m) {
  const h = Math.floor(m / 60) % 24;
  return `${String(h).padStart(2, '0')}:${String(m % 60).padStart(2, '0')}`;
}

// Hours and minutes, as 8h05.
export function hoursOf(m) {
  return `${Math.floor(m / 60)}h${String(m % 60).padStart(2, '0')}`;
}

// One stretch said in a line: when, what, the routine's name, and company.
export function stretchLine(s) {
  // A stretch across midnight says its end is the next day's, as
  // `mecha persona day` does.
  const nextDay = s.start_minute < MIDNIGHT && s.end_minute > MIDNIGHT ? '+1' : '';
  let line = `${dayClock(s.start_minute)}–${dayClock(s.end_minute)}${nextDay} ${s.activity.replace(/_/g, ' ')}`;
  if (s.anchor && s.anchor !== s.activity) line += ` (${s.anchor})`;
  const who = s.company ?? [];
  if (who.length === 1 && who[0] === 'alone') line += ', alone';
  else if (who.length) line += `, with ${who.join(', ')}`;
  return line;
}

// Her story on one day of the week view (PERSONA-LIFE-DESIGN.md §4.3): the
// weather, the levels that ended the day away from normal, and the events,
// as the server shows them. `null` when the week carries no story.
export const STORY_SKY = { clear: 'clear', cloudy: 'cloudy', fog: 'fog', drizzle: 'drizzle', rain: 'rain', snow: 'snow', storm: 'storm' };
// What the week says about their story as a whole: whether any day was
// drawn, why the rest was not, and why who was there is not named — a
// separate fault, so it is never shown as the story stopping. All can hold,
// so none hides another.
export function storyNotes(data) {
  return {
    drawn: (data?.story ?? []).length > 0,
    why: data?.story_error ?? null,
    names: data?.story_names_error ?? null,
  };
}

// The owner-facing place line and refresh error. The geocoder's label is
// display data only; no prompt reads it.
export function weatherPlace(data) {
  if (!data || data.absent === 'off') return null;
  const label = typeof data?.place?.label === 'string' ? data.place.label.trim() : '';
  return label ? `Weather for ${label}` : 'Set Where they live in Settings to add local weather.';
}

export function weatherError(data) {
  if (!data || data.absent === 'off') return null;
  const error = typeof data?.weather_error === 'string' ? data.weather_error.trim() : '';
  return error || null;
}

export function storyDay(data, date) {
  const d = (data?.story ?? []).find((s) => s.date === date);
  // A past day the store does not keep was drawn for this view alone: not
  // her history, so not shown as it (the day row says "not kept").
  if (!d || (d.kept === false && data?.today && date <= data.today)) return null;
  const w = d.weather;
  const weather = w ? `${STORY_SKY[w.sky] ?? 'unknown sky'} ${w.high_c}°/${w.low_c}°C` : null;
  const levels = ['energy', 'stress', 'mood']
    .filter((k) => d.evening?.[k] && d.evening[k] !== 'normal')
    .map((k) => `${k} ${d.evening[k]}`)
    .join(' · ');
  const events = (d.events ?? []).map((e) => ({ text: e.shown ?? e.title, major: e.size !== 'minor' }));
  // Nothing to show is no row, never an empty one.
  if (!weather && !levels && !events.length) return null;
  return { weather, levels, events };
}

// The week's rows: one a day, Monday first, each stretch placed on a 4am to
// 4am bar as percentages. A folded day has no bars. A stretch whose source
// is not the sampler's or the owner's is marked, since unknown is never
// clean.
export function weekDays(data) {
  return (data?.week?.days ?? []).map((d) => {
    const date = new Date(`${d.date}T12:00:00`);
    const stretches = d.day?.stretches ?? [];
    return {
      date: d.date,
      weekday: date.toLocaleDateString(undefined, { weekday: 'short' }),
      dayOfMonth: date.getDate(),
      when: d.when,
      folded: d.when === 'folded',
      // Neither kept nor folded: her routine could not draw it
      // (`week.unavailable` says why).
      undrawn: !d.day && d.when !== 'folded',
      bars: stretches.map((s, i) => ({
        ...s,
        // An activity this bundle does not know is said as unknown, never
        // coloured as one it does (a stale build beside a newer binary).
        group: ACTIVITY_GROUP[s.activity] ?? 'unknown',
        left: ((s.start_minute - DAY_START) / DAY_MINUTES) * 100,
        width: ((s.end_minute - s.start_minute) / DAY_MINUTES) * 100,
        unclean: !['sampler', 'owner'].includes(d.sources?.[i]),
        line: stretchLine(s),
      })),
    };
  });
}

// Why the days not drawn wait, when the week still shows kept ones.
export function weekUnavailable(data) {
  return data?.week?.unavailable ?? null;
}

// What the week's folded days left: hours by activity, most first.
export function foldedHours(data) {
  const f = data?.week?.folded;
  if (!f) return null;
  const rows = [...(f.minutes ?? [])].sort((a, b) => b.minutes - a.minutes || a.activity.localeCompare(b.activity));
  return { days: f.days, rows: rows.map((r) => ({ activity: r.activity.replace(/_/g, ' '), hours: hoursOf(r.minutes) })), unreadable: f.unreadable ? hoursOf(f.unreadable) : null };
}

// The Monday a week away from `monday` (YYYY-MM-DD), by whole days.
export function shiftWeek(monday, weeks) {
  const [y, m, d] = monday.split('-').map(Number);
  const t = new Date(Date.UTC(y, m - 1, d + 7 * weeks));
  return t.toISOString().slice(0, 10);
}

// The week view's URL: this week, or the one holding `date`.
export function weekUrl(name, date, token) {
  const url = personaUrl(name, '/week', token);
  if (!date) return url;
  return `${url}${url.includes('?') ? '&' : '?'}date=${encodeURIComponent(date)}`;
}
