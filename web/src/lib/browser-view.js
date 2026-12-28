// The browser on a run card and on a chat's `browse` row
// (docs/BROWSER-DESIGN.md §7): which browse belongs where, what each step
// says, and how a hand on the picture becomes a hand on the page.

/// The calls a browse answers: `browse` itself, or the proposal that was
/// released, whose browse is recorded at the call that proposed it.
const BROWSING = new Set(['browse', 'browse_site', 'propose_browse']);
export const isBrowse = (entry) => entry?.kind === 'tool' && BROWSING.has(entry.name);

/// A run card's browses, newest first.
export const browsesOfRun = (rows, session) =>
  session ? (rows ?? []).filter((r) => r.session_id === session) : [];

/// A chat row's browse. No id on either side is no match, never any match.
export const browseOfCall = (rows, id) => (id ? (rows ?? []).find((r) => r.call_id === id) : undefined);

/// The calls that proposed a browse nobody has released: no browse is on
/// record for them. One that was declined is among them until its answer lands.
export const proposingCalls = (entries, rows) =>
  entries.filter((e) => e?.kind === 'tool' && e.name === 'propose_browse' && e.id && !e.pending && !browseOfCall(rows, e.id)).map((e) => e.id);

/// A chat's running browses that no row of it names: a chat opened while a
/// run is under way is not told of the run's own calls until it ends.
export const browsesWithoutRow = (rows, session, entries) =>
  browsesOfRun(rows, session).filter((r) => r.running && !entries.some((e) => isBrowse(e) && e.id === r.call_id));

const DID = {
  start: 'started the browser',
  open: 'opened', read: 'read the page', click: 'clicked', type: 'typed into', choose: 'chose in',
  back: 'went back', 'handed back': 'you handed the browser back',
};

/// One step in words. A page's own words are quoted in it, so the caller
/// shows it as text.
export function stepLine(step) {
  const did = Object.hasOwn(DID, step.action) ? DID[step.action] : step.action || 'an unknown step';
  return [did, step.on, step.with && `“${step.with}”`].filter(Boolean).join(' ');
}

export function stepsLabel(run) {
  const n = run.steps ?? 0;
  const failed = run.failed ? `, ${run.failed} did not work` : '';
  return `${n} browser ${n === 1 ? 'step' : 'steps'}${failed}`;
}

/// What a running read of the owner's own site says. Its page is the vault's
/// to show, so there is no picture of it here and nothing to take over.
export const siteLine = (site) =>
  `The assistant is reading ${site}, signed in as you. It can open pages, follow links and search. Writes need your passkey unless you allowed their kind. A link that acts as soon as it is opened would still act. Opening the site yourself on the vault’s page stops it.`;

export function modeLine(mode) {
  if (mode === 'running') return 'The assistant is using this browser.';
  if (mode === 'paused') return 'Paused. The assistant waits up to 30 minutes for you, or until the run reaches its own time limit.';
  if (mode === 'yours') return 'You have the controls. The assistant waits for you to hand them back, within the run’s own time limit.';
  return 'Connecting to the browser…';
}

/// Where on the picture, as fractions of it. `null` outside it.
export function placeOn(rect, clientX, clientY) {
  if (!(rect.width > 0 && rect.height > 0)) return null;
  const x = (clientX - rect.left) / rect.width;
  const y = (clientY - rect.top) / rect.height;
  return x >= 0 && x <= 1 && y >= 0 && y <= 1 ? { x, y } : null;
}

// Tab is not here: from the picture it moves on through this page, so a
// keyboard is never caught in it. The Tab button sends one.
const KEYS = new Set([
  'Enter', 'Backspace', 'Delete', 'Escape', 'PageUp', 'PageDown', 'Home', 'End',
  'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown',
]);

/// A key press as an act, or `null` for one that stays this page's own.
export function keyAct(e) {
  if (e.ctrlKey || e.metaKey || e.altKey || e.isComposing) return null;
  if (KEYS.has(e.key)) return { kind: 'key', key: e.key };
  return [...(e.key ?? '')].length === 1 ? { kind: 'text', text: e.key } : null;
}

// The control as the step record names it, shown as text. The request itself comes only
// from the vault, including the words that describe a standing permission.
export function lastPressed(steps) {
  const step = steps?.findLast((s) => ['click', 'choose', 'type'].includes(s.action) && s.on);
  return step ? step.on : '';
}

export function heldProblem(status) {
  if (status === 408) return 'The time ran out. Review the request again.';
  if (status === 410 || status === 404) return 'The site was closed or the question ended.';
  return 'The vault could not confirm this request. Check the site before trying again.';
}

export function passkeyProblem(name, host) {
  if (name === 'NotAllowedError' || name === 'AbortError') return 'The passkey was cancelled.';
  // The passkey belongs to the vault's host, and only a page there may use it.
  if (name === 'SecurityError') return `Your passkey works only when mecha is open at https://${host}.`;
  return heldProblem();
}

const encode = (bytes) => btoa(String.fromCharCode(...new Uint8Array(bytes)))
  .replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/, '');

export function passkeyOptions({ challenge, host }) {
  const text = atob(challenge.replaceAll('-', '+').replaceAll('_', '/'));
  return { challenge: Uint8Array.from(text, (c) => c.charCodeAt(0)), rpId: host, userVerification: 'required' };
}

export function passkeyAnswer(challenge, { rawId, response }) {
  return { challenge, signed: {
    id: encode(rawId), client_data: encode(response.clientDataJSON),
    authenticator_data: encode(response.authenticatorData), signature: encode(response.signature),
  } };
}
