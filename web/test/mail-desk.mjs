// Behaviour checks for the desktop mail triage's logic (src/lib/mail-desk.js).
//
// `npm test` in web/. Plain node, like the other files here; mail-desk.js is a
// plain module, so it is imported rather than sliced out of a component.
//
// **What is worth pinning.** The lanes must read the store the way the TUI
// does, or the desk shows a different backlog than every other surface. Enter
// must never invent an action. And the undo window is the part where being
// wrong is silent: an action that commits early cannot be taken back, and one
// that never commits looks done and is not.
import {
  askIsEmpty,
  askRefusal,
  askKey,
  isTyping,
  laneOf,
  sortRows,
  acceptVerb,
  keyOf,
  sweepGroups,
  ageOf,
  PendingActions,
  tickedGroups,
  splitSender,
  verbWorksOn,
  batchKeyVerb,
} from '../src/lib/mail-desk.js';

let pass = 0;
let fail = 0;
const t = (name, cond) => {
  if (cond) {
    pass += 1;
    console.log('  ok   ', name);
  } else {
    fail += 1;
    console.log('  FAIL ', name);
  }
};

// ---- lanes ----
const owed = { state: 'reply_owed', bucket: 'ignore', proposed: 'archive', reply_owed: { task: 'birch', linked: true } };
t('work first leaves Needs you', laneOf(owed) === 'reply_owed');
t('an overdue reply comes back even when ignored before', laneOf({ ...owed, reply_owed: { task: 'birch', linked: true, returned: 'late' } }) === 'respond');
t('an unfinished graph write stays visible', laneOf({ ...owed, reply_owed: { task: 'birch', linked: false } }) === 'respond');
t('a future close stays visible', laneOf({ ...owed, reply_owed: { ...owed.reply_owed, closing: 'unknown' } }) === 'respond');
t('a missing link stays visible', laneOf({ state: 'reply_owed' }) === 'respond');
t('the old proposal cannot bury a reply', !acceptVerb(owed) && !sweepGroups([owed], 'archive').length);
t('a classified respond thread needs you', laneOf({ state: 'classified', bucket: 'respond' }) === 'respond');
t('a classified notify thread is FYI', laneOf({ state: 'classified', bucket: 'notify' }) === 'notify');
t('an ignored thread is in no lane', laneOf({ state: 'classified', bucket: 'ignore' }) === null);
t('a failed classification needs you', laneOf({ state: 'failed' }) === 'respond');
t('parked and drafted have their own lanes', laneOf({ state: 'parked' }) === 'parked' && laneOf({ state: 'drafted' }) === 'drafted');
t('acted and dismissed are finished', laneOf({ state: 'acted' }) === null && laneOf({ state: 'dismissed' }) === null);
t('a state this page does not know shows up rather than vanishing', laneOf({ state: 'snoozed' }) === 'respond');
t('and so does a bucket it does not know', laneOf({ state: 'classified', bucket: 'later' }) === 'respond');

// ---- order ----
const sorted = sortRows([
  { id: 'a', urgency: 'week', date: '2026-09-20T00:00:00Z' },
  { id: 'b', urgency: '', date: '2026-09-23T00:00:00Z' },
  { id: 'c', urgency: 'today', date: '2026-09-01T00:00:00Z' },
  { id: 'd', urgency: 'week', date: '2026-09-22T00:00:00Z' },
]).map((r) => r.id).join('');
t('urgency first, then newest first', sorted === 'cdab');

// ---- Enter ----
t('Enter accepts a proposed archive', acceptVerb({ proposed: 'archive' }) === 'archive');
t('Enter accepts a proposed reply', acceptVerb({ proposed: 'reply' }) === 'reply');
t('Enter has nothing to accept on none', acceptVerb({ proposed: 'none' }) === null);
t('nor on a forward, which needs a recipient', acceptVerb({ proposed: 'forward' }) === null);
t('nor on an unclassified row', acceptVerb({}) === null);

// ---- identity ----
t('a thread id is scoped by its account', keyOf({ account: 'a', thread_id: 'x' }) !== keyOf({ account: 'b', thread_id: 'x' }));

// ---- sweep ----
const groups = sweepGroups(
  [
    { from: 'news@list.edu', from_name: 'Listserv', proposed: 'archive' },
    { from: 'news@list.edu', from_name: 'Listserv', proposed: 'archive' },
    { from: 'cal@x.com', from_name: '', proposed: 'archive' },
    { from: 'news@list.edu', from_name: 'Listserv', proposed: 'reply' },
    { from: 'spoof@evil.com', from_name: 'Listserv', proposed: 'archive' },
  ],
  'archive',
);
t('groups only the chosen proposal', groups.reduce((n, g) => n + g.rows.length, 0) === 4);
t('largest group first', groups[0].key === 'news@list.edu' && groups[0].rows.length === 2);
t('groups by address, not the attacker-chosen name', groups.filter((g) => g.name === 'Listserv').length === 2);
t('a nameless sender shows its address', groups.find((g) => g.key === 'cal@x.com').name === 'cal@x.com');

// ---- which sweep groups are ticked ----
{
  const g = (key) => ({ key, rows: [] });
  const marks = new Set(['b']);
  t('an archive sweep ticks every group but the marked', tickedGroups([g('a'), g('b')], 'archive', marks).map((x) => x.key).join() === 'a');
  t('a drafting sweep ticks only the marked', tickedGroups([g('a'), g('b')], 'reply', marks).map((x) => x.key).join() === 'b');
  // The regression: a group arriving after the tab opened (the minute's
  // reload, a new sender) must not be ticked for a drafting verb.
  t('a group that appears later is not ticked for a draft', tickedGroups([g('a'), g('b'), g('new')], 'reply', marks).every((x) => x.key !== 'new'));
  t('an archive with no record of what was shown ticks every group', tickedGroups([g('a'), g('new')], 'archive', new Set()).some((x) => x.key === 'new'));
  // Archive has no inverse past its hold: a group the owner never saw on the
  // screen they acted from must not ride along with the ones they did.
  const shown = new Set(['a']);
  t('an archive sweep does not tick a group that arrived after it opened', tickedGroups([g('a'), g('new')], 'archive', new Set(), shown).map((x) => x.key).join() === 'a');
  t('but marking that group ticks it', tickedGroups([g('a'), g('new')], 'archive', new Set(['new']), shown).map((x) => x.key).join() === 'a,new');
  t('and marking a shown group unticks it', tickedGroups([g('a'), g('new')], 'archive', new Set(['a']), shown).length === 0);
}

// ---- verbs on a thread the store has never seen ----
{
  const known = { account: 'a', thread_id: 'known' };
  const stranger = { account: 'a', thread_id: 'new' };
  const store = new Set([keyOf(known)]);
  t('archive works on a thread the store has never seen', verbWorksOn('archive', stranger, store));
  t('so does spam', verbWorksOn('spam', stranger, store));
  t('and trash, the third lenient verb', verbWorksOn('trash', stranger, store));
  t('task, dismiss, park and the drafts do not', ['task', 'dismiss', 'needs-info', 'reply', 'schedule', 'forward'].every((v) => !verbWorksOn(v, stranger, store)));
  t('every verb works on a thread the store holds', ['task', 'dismiss', 'reply'].every((v) => verbWorksOn(v, known, store)));
}

// ---- senders ----
t('a Name <address> sender splits', JSON.stringify(splitSender('Tomas Lindqvist <editor@jac.example.org>')) === JSON.stringify({ name: 'Tomas Lindqvist', address: 'editor@jac.example.org' }));
t('a quoted name splits too', splitSender('"Barnett, Hollis" <hb@x.edu>').name === 'Barnett, Hollis');
t('a bare address is only an address', JSON.stringify(splitSender('it@x.edu')) === JSON.stringify({ name: '', address: 'it@x.edu' }));

// ---- age ----
const now = Date.parse('2026-09-23T12:00:00Z');
t('minutes', ageOf('2026-09-23T11:55:00Z', now) === '5m');
t('hours', ageOf('2026-09-23T09:00:00Z', now) === '3h');
t('days', ageOf('2026-09-20T12:00:00Z', now) === '3d');
t('an unreadable date is blank, not NaN', ageOf('soon', now) === '');

// ---- the undo window ----
// A fake clock: timers fire only when the test says so.
function fakeTimers() {
  let id = 0;
  const due = new Map();
  return {
    setTimeout: (fn) => (due.set(++id, fn), id),
    clearTimeout: (i) => due.delete(i),
    fireAll: () => {
      const fns = [...due.values()];
      due.clear();
      fns.forEach((f) => f());
    },
    pending: () => due.size,
  };
}
const settle = () => new Promise((r) => setTimeout(r, 0));
const row = (id) => ({ account: 'acct', thread_id: id });

{
  const timers = fakeTimers();
  const sent = [];
  const p = new PendingActions({ commit: async (it) => sent.push(it.row.thread_id), timers });
  p.add([{ row: row('1'), verb: 'archive' }], 'one');
  t('a held action hides its row', p.hiddenKeys().has(keyOf(row('1'))));
  t('and has not been sent', sent.length === 0);
  const undone = p.undo();
  t('undo returns what it took back', undone?.label === 'one');
  t('an undone action is never sent', (timers.fireAll(), await settle(), sent.length === 0));
  t('and its row is no longer hidden', !p.hiddenKeys().has(keyOf(row('1'))));
}

{
  const timers = fakeTimers();
  const sent = [];
  const p = new PendingActions({ commit: async (it) => sent.push(it.row.thread_id), timers });
  p.add([{ row: row('1'), verb: 'archive' }], 'first');
  p.add([{ row: row('2'), verb: 'archive' }, { row: row('3'), verb: 'archive' }], 'batch');
  const undone = p.undo();
  t('undo takes back the newest keystroke whole', undone.label === 'batch' && undone.items.length === 2);
  timers.fireAll();
  await settle();
  t('the older one still commits when its window ends', sent.join() === '1');
  t('nothing is left to undo once it has gone', p.undo() === null);
}

{
  const timers = fakeTimers();
  let inFlight = 0;
  let peak = 0;
  const release = [];
  const p = new PendingActions({
    concurrency: 3,
    timers,
    commit: () => {
      inFlight++;
      peak = Math.max(peak, inFlight);
      return new Promise((r) => release.push(() => (inFlight--, r())));
    },
  });
  p.add(Array.from({ length: 10 }, (_, i) => ({ row: row(String(i)), verb: 'archive' })), 'sweep');
  timers.fireAll();
  await settle();
  t('a sweep commits at most three at a time', peak === 3 && p.committingCount === 10);
  t('a row stays hidden while its commit is in flight', ['0', '1', '2'].every((id) => p.hiddenKeys().has(keyOf(row(id)))));
  while (release.length) {
    release.shift()();
    await settle();
    await settle();
  }
  t('and every item eventually commits', p.committingCount === 0 && peak === 3);
}

{
  const timers = fakeTimers();
  const sent = [];
  const p = new PendingActions({ commit: async (it) => sent.push(it.row.thread_id), timers });
  p.add([{ row: row('1'), verb: 'archive' }], 'a');
  p.add([{ row: row('2'), verb: 'archive' }], 'b');
  p.flush();
  await settle();
  t('flush commits every held action without waiting', sent.sort().join() === '1,2' && timers.pending() === 0);
}

{
  // pagehide: everything starts at once, but only for that drain — a page
  // restored from the back/forward cache keeps its bound.
  const timers = fakeTimers();
  let inFlight = 0;
  let peak = 0;
  const release = [];
  const p = new PendingActions({
    concurrency: 3,
    timers,
    commit: () => {
      inFlight++;
      peak = Math.max(peak, inFlight);
      return new Promise((r) => release.push(() => (inFlight--, r())));
    },
  });
  p.add(Array.from({ length: 6 }, (_, i) => ({ row: row(`a${i}`), verb: 'archive' })), 'before');
  p.flush({ now: true });
  await settle();
  t('flush on pagehide starts everything at once', peak === 6);
  while (release.length) {
    release.shift()();
    await settle();
    await settle();
  }
  peak = 0;
  p.add(Array.from({ length: 6 }, (_, i) => ({ row: row(`b${i}`), verb: 'archive' })), 'after');
  timers.fireAll();
  await settle();
  t('and the bound is back for the next batch', peak === 3);
  while (release.length) {
    release.shift()();
    await settle();
    await settle();
  }
}

{
  const timers = fakeTimers();
  const failures = [];
  const p = new PendingActions({
    timers,
    commit: async () => {
      throw new Error('provider said no');
    },
    onFail: (item, err) => failures.push(`${item.row.thread_id}: ${err.message}`),
  });
  p.add([{ row: row('9'), verb: 'archive' }], 'x');
  timers.fireAll();
  await settle();
  await settle();
  t('a refused commit is reported with its reason', failures.join() === '9: provider said no');
  t('and its row is no longer hidden as if it went', !p.hiddenKeys().has(keyOf(row('9'))));
}

console.log('batch keys with the selecting modifier still held');
// Reported: a range built with ⇧-click, or a toggle with ⌘-click, then e with
// the modifier still down — ⇧E was bound to nothing, and ⌘E was dropped whole.
t('⇧E archives', batchKeyVerb('E', { shift: true }, 3) === 'archive');
t('⇧D dismisses, ⇧T makes tasks', batchKeyVerb('D', { shift: true }) === 'dismiss' && batchKeyVerb('T', { shift: true }) === 'task');
t('⇧S, ⇧A, ⇧J, ⇧K keep their own meanings', ['S', 'A', 'J', 'K'].every((k) => batchKeyVerb(k, { shift: true }, 3) === null));
t('⌘E archives a multi-selection', batchKeyVerb('e', { meta: true }, 2) === 'archive');
t('Ctrl-D dismisses a multi-selection', batchKeyVerb('d', { ctrl: true }, 5) === 'dismiss');
t('⌘E with one or no thread selected stays the browser\'s', batchKeyVerb('e', { meta: true }, 1) === null && batchKeyVerb('e', { meta: true }, 0) === null);
t('⌘T is never claimed', batchKeyVerb('t', { meta: true }, 5) === null);
t('⌘⇧E and ⌥ combinations are left alone', batchKeyVerb('E', { meta: true, shift: true }, 5) === null && batchKeyVerb('e', { alt: true }, 5) === null);
t('plain e is not a batch key (it is no desk verb at all now)', batchKeyVerb('e', {}, 5) === null);

// The reply/park bar. Left open on one thread while the cursor sat on
// another, it swallowed every triage key (owner, 2026-12-11): an empty bar
// must give way, and one with words in it must say how to leave.
t('a bar nobody typed in is empty; whitespace does not count', askIsEmpty('', '') && askIsEmpty('  ', undefined) && !askIsEmpty('x', '') && !askIsEmpty('', 'a@b.c'));
t('a key outside an empty bar releases it, so the key acts', askKey('a', true) === 'release' && askKey('Backspace', true) === 'release' && askKey('j', true) === 'release');
t('a key outside a bar with words is refused out loud, never acted on', askKey('a', false) === 'refuse' && askKey('Backspace', false) === 'ignore');
t('a modifier going down releases an empty bar too, so ⇧E and ⌘E find none open', askKey('Shift', true) === 'release' && askKey('Meta', true) === 'release' && askKey('E', true) === 'release' && askKey('Shift', false) === 'ignore');
t('Esc cancels and Enter returns to the bar, whatever it holds', askKey('Escape', true) === 'cancel' && askKey('Escape', false) === 'cancel' && askKey('Enter', true) === 'focus' && askKey('Enter', false) === 'focus');
t('an empty park says why it will not go', /waiting for/.test(askRefusal({ required: true }, ' ', '')) && askRefusal({ required: true }, 'their dates', '') === null);
t('a forward with no recipient says so', /recipient/.test(askRefusal({ wantTo: true }, 'fyi', '')) && askRefusal({ wantTo: true }, '', 'a@b.c') === null);
t('an optional steer submits empty', askRefusal({ verb: 'reply' }, '', '') === null);

// A key belongs to what has focus when that is a text field, or anything
// inside a panel that takes its own keys.
const inPanel = { tagName: 'BUTTON', closest: (sel) => (sel === '[data-own-keys]' ? {} : null) };
const inReader = { tagName: 'BUTTON', closest: () => null };
t('a key in a text field is the field\'s', isTyping({ tagName: 'INPUT' }) && isTyping({ tagName: 'TEXTAREA' }) && isTyping({ tagName: 'SELECT' }) && isTyping({ tagName: 'DIV', isContentEditable: true }));
t('a key on a button inside a panel that takes its own keys is the panel\'s', isTyping(inPanel) === true);
t('a key on any other button, or with nothing focused, is the desk\'s', isTyping(inReader) === false && isTyping({ tagName: 'BODY' }) === false && isTyping(null) === false && isTyping(undefined) === false);

console.log(`\n${pass} passed, ${fail} failed`);
process.exit(fail === 0 ? 0 : 1);
