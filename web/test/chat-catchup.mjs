// Behaviour checks for the chat's catch-up after a run it did not watch.
//
// `npm test` in web/. Plain node, same rig as `chat-drop.mjs`: the functions
// are read OUT of the component so this exercises the text that ships, and
// `fetch` is a stub whose answers the test releases one at a time — the
// order of arrival is the whole subject.
//
// **Why it needs a test.** The phone lost its chat on this side of the wire:
// a read taken mid-run replaced the transcript, and nothing re-read when the
// run ended. The re-read at `done` replaces the transcript again, so what it
// carries over decides what the owner still sees — drop a card and it is
// gone, carry a delivered message and it is drawn twice — and two reads on
// the wire at once decide which of them the page ends up showing.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { autoFrom } from '../src/lib/chat-auto.js';
import { draftEntry, placeDrafts, supersededBy, unfilled } from '../src/lib/chat-drafts.js';
import { draftCard, discardRequest, editRequest } from '../src/lib/draft-card.js';
import { demotionLine, withNotes } from '../src/lib/outbox-view.js';

const here = path.dirname(fileURLToPath(import.meta.url));
const chat = fs.readFileSync(path.join(here, '..', 'src', 'lib', 'Chat.svelte'), 'utf8');

const review = fs.readFileSync(path.join(here, '..', 'src', 'lib', 'DraftCard.svelte'), 'utf8');

function readOut(marker, end = '\n  }\n', src = chat) {
  const start = src.indexOf(marker);
  if (start < 0) throw new Error(`${src === chat ? 'Chat' : 'DraftCard'}.svelte no longer defines ${marker.trim()}`);
  return src.slice(start, src.indexOf(end, start) + end.length);
}

const lifted = `${readOut('  const pageOnly = ', ';\n')}
  ${readOut('  function catchUp(sessionKey) {')}
  ${readOut('  async function load(')}
  ${readOut('  async function refreshTodo() {')}`;

// The draft card's own reads and its send, lifted the same way. Only a page
// made with `{ drafts: true }` runs them: every other case counts the reads
// on the wire, and these add to it.
const liftedDrafts = `${readOut('  const fillingDrafts = ', ';\n')}
  ${readOut('  function fillDrafts() {')}
  ${readOut('  function draftChanged(updated, note) {')}`;

// The component stays mounted by id while the transcript entry changes.
// Feed its actual verbs the same model as the buttons, holding the requests
// on the page's wire so a read can overtake them.
const makeCard = new Function('fetch', 'onchange', 'id', 'current', 'helpers', `
  const { draftCard, discardRequest, editRequest, demotionLine, withNotes } = helpers;
  let busy = false, failure = null, stale = false, notice = '', mode = 'read', heldStamp = 0;
  let detail, heldNow, send, sendRefusal, canEdit, onhold, rejectReason;
  // What the page was told before each write, and what was on the wire then.
  const writes = [];
  const onwrite = (draft) => writes.push(draft);
  const alive = true, title = 'Plans';
  ${['submit', 'reload', 'act', 'approve', 'reject', 'save'].map((name) =>
    readOut('  async function ' + name + '(', undefined, review)).join('\n')}
  return {
    run(verb, ...args) {
      detail = current().draft;
      ({ send, sendRefusal, canEdit } = draftCard(detail, heldNow));
      return { approve, reject, save }[verb](...args);
    },
    get busy() { return busy; },
    get error() { return failure; },
    get stamp() { return heldStamp; },
    get writes() { return writes; },
    get recipients() { return heldNow; },
    set recipients(value) { heldNow = value; },
    set detail(value) { detail = value; },
    set hold(value) { onhold = value; },
  };`);

// One page: the component's state as plain variables, and the reads it
// makes held until the test answers them.
function page({ drafts = false } = {}) {
  const wire = [];
  const fetch = (url, opts) =>
    new Promise((resolve, reject) => wire.push({ url, opts, resolve, reject }));
  const p = new Function(
    'fetch',
    'autoFrom',
    'placeDrafts',
    'supersededBy',
    'unfilled',
    'draftEntry',
    `let entries = [], running = false, partialRun = false, liveFrom = 0, doneSeq = 0;
     let task, incognito, todo, taint, model, mode, auto, usage, error = null;
     let gone = false, key = 'k', viewSignal = null, loadGen = 0, todoGen = 0;
     let queue = [], queueSeq = 0;
     let memoryNeedsResume = false, memoryIntent = false, memorySession = null, memory = null, memoryRevision = 0, memoryConnected = false;
     const memorySessions = new Map();
     function closeIncognito(why) { gone = why; entries = []; }
     function scrollDown() {}
     ${drafts ? liftedDrafts : 'function fillDrafts() {}'}
     ${lifted}
     return {
       load, catchUp, refreshTodo,
       onchange: typeof draftChanged === 'function' ? draftChanged : null,
       get entries() { return entries; },
       get todo() { return todo; },
       push(e) { entries.push(e); },
       get partialRun() { return partialRun; },
       get gone() { return gone; },
       done() { doneSeq += 1; },
     };`
  )(fetch, autoFrom, placeDrafts, supersededBy, unfilled, draftEntry);
  const cards = new Map();
  p.card = (id) => {
    const current = () => p.entries.find((e) => e.kind === 'draft' && e.id === id);
    if (!cards.has(id)) cards.set(id, makeCard(fetch, p.onchange, id, current, {
      draftCard, discardRequest, editRequest, demotionLine, withNotes,
    }));
    return cards.get(id);
  };
  p.release = (id) => p.card(id).run('approve');
  p.wire = wire;
  return p;
}

const reply = (status, data = {}) => ({
  status,
  ok: status >= 200 && status < 300,
  json: async () => data,
  text: async () => 'nope',
});
const transcript = (texts, held = false) => ({
  entries: texts.map((text) => ({ kind: 'user', text })),
  running: held,
  held_by_run: held,
});
const texts = (p) => p.entries.map((e) => e.text ?? e.kind);
const settle = () => new Promise((r) => setTimeout(r, 0));

let passed = 0;
let failed = 0;
function is(actual, expected, what) {
  const a = JSON.stringify(actual);
  const b = JSON.stringify(expected);
  if (a === b) {
    passed++;
    console.log(`  ok    ${what}`);
  } else {
    failed++;
    console.log(`  FAIL  ${what}\n        got  ${a}\n        want ${b}`);
  }
}

// The wait lives on the stream only. A missed end must not leave its
// status over the answer, a stopped run or the next turn.
{
  const page = new Function(`
    let key = 'k', gone = false, running = true, checking = false, streaming = '';
    let entries = [], doneSeq = 0, partialRun = false, taint;
    class EventSource {}
    function scrollDown() {}
    async function fetch() {}
    ${readOut('  function flushStreaming() {')}
    ${readOut('  function subscribe(sessionKey) {')}
    ${readOut('  async function cancel() {')}
    const stream = subscribe(key);
    return {
      send: ev => stream.onmessage({ data: JSON.stringify(ev) }),
      cancel, checking: () => checking, entries: () => entries,
    };`)();
  for (const end of ['control_end', 'delta', 'cancel', 'done']) {
    page.send({ type: 'control_start' });
    is(page.checking(), true, 'a control wait opens the status');
    if (end === 'cancel') await page.cancel();
    else page.send({ type: end, text: 'reply', ok: true });
    is(page.checking(), false, end + ' clears the status');
  }
  is(page.entries(), [{ kind: 'assistant', text: 'reply' }], 'only the answer enters the transcript');
}

// ---- what a re-read carries ----
{
  const pageOnly = new Function(`${readOut('  const pageOnly = ', ';\n')} return pageOnly;`)();
  is(pageOnly({ kind: 'draft', id: 'd1' }), true, 'a draft card is carried');
  is(pageOnly({ kind: 'notice', text: 'arrived too late — send again' }), true, 'a notice is carried');
  is(
    pageOnly({ kind: 'user', text: 'and blue', queued: true, delivery: 'discarded' }),
    true,
    'words the run never took are carried, beside the notice about them'
  );
  is(
    pageOnly({ kind: 'user', text: 'and blue', queued: true, delivery: 'queued' }),
    true,
    'a queued message not yet settled is carried'
  );
  is(
    pageOnly({ kind: 'user', text: 'and blue', queued: true, delivery: 'delivered' }),
    false,
    'a delivered message is in the transcript, so it is not carried twice'
  );
  for (const kind of ['user', 'assistant', 'tool', 'question']) {
    is(pageOnly({ kind }), false, `a ${kind} entry comes back from the read, not the carry`);
  }
}

// ---- the phone's case: a read mid-run, then the re-read at done ----
{
  const p = page();
  const first = p.load('k');
  p.wire.shift().resolve(reply(200, transcript(['earlier', 'make it blue'], true)));
  is(await first, true, 'a mid-run read replaces the transcript');
  is(texts(p), ['earlier', 'make it blue'], 'and it is the history, not nothing');
  is(p.partialRun, true, 'and the page knows it missed part of the run');

  p.push({ kind: 'draft', id: 'd1' });
  const again = p.catchUp('k');
  // Pushed while the re-read is on the wire: taken at replacement, so kept.
  p.push({ kind: 'notice', text: 'late notice' });
  p.wire.shift().resolve(reply(200, transcript(['earlier', 'make it blue', 'image: images/a.png'])));
  is(await again, true, 'the re-read at done replaces it again');
  is(
    texts(p),
    ['earlier', 'make it blue', 'image: images/a.png', 'draft', 'late notice'],
    'the whole run, then the cards — including one pushed during the read'
  );
  is(p.partialRun, false, 'and nothing is left to catch up');

  const third = p.catchUp('k');
  p.wire.shift().resolve(reply(200, transcript(['earlier', 'make it blue', 'image: images/a.png'])));
  await third;
  is(texts(p).filter((t) => t === 'draft').length, 1, 'carried cards stay page-only for the next re-read, once');
}

// ---- a draft the store accounts for is drawn from the store, once ----
{
  const p = page();
  const first = p.load('k');
  p.wire.shift().resolve(reply(200, transcript(['earlier'], true)));
  await first;
  // The live offer's card, then the re-read at done, whose list has it.
  p.push({ kind: 'draft', id: 'd1', draft: { headline: 'Re: Plans' }, later: true });
  p.push({ kind: 'draft', id: 'd-elsewhere' });
  const again = p.catchUp('k');
  p.wire.shift().resolve(
    reply(200, {
      entries: [
        { kind: 'user', text: 'earlier' },
        { kind: 'tool', id: 'call-1', name: 'mail__mail_reply' },
        { kind: 'assistant', text: 'staged' },
      ],
      drafts: [{ id: 'd1', call_id: 'call-1', status: 'pending', label: 'Reply', headline: 'Re: Plans' }],
      running: false,
      held_by_run: false,
    })
  );
  await again;
  is(
    p.entries.map((e) => `${e.kind}:${e.id ?? e.text}`),
    ['user:earlier', 'tool:call-1', 'draft:d1', 'assistant:staged', 'draft:d-elsewhere'],
    'the card sits under the call that staged it, and is not also carried'
  );
  const card = p.entries.find((e) => e.id === 'd1');
  is([card.draft.headline, card.later], ['Re: Plans', true], 'and it keeps the fetched draft and Later');

  // Released from anywhere: the next read says so in the same place.
  const later = p.catchUp('k');
  p.wire.shift().resolve(
    reply(200, {
      entries: [
        { kind: 'user', text: 'earlier' },
        { kind: 'tool', id: 'call-1', name: 'mail__mail_reply' },
        { kind: 'assistant', text: 'staged' },
      ],
      drafts: [
        { id: 'd1', call_id: 'call-1', status: 'sent', resolved_at: '2026-01-02T00:01:00Z', label: 'Reply', headline: 'Re: Plans' },
      ],
    })
  );
  await later;
  is(
    p.entries.map((e) => `${e.kind}:${e.state ?? e.id ?? e.text}`),
    ['user:earlier', 'tool:call-1', 'drafted:sent', 'assistant:staged', 'draft:d-elsewhere'],
    'a released draft reads as sent where its card was'
  );
}

// ---- the card's own reads and its send, across a re-read that replaces the card ----
{
  const tick = () => new Promise((r) => setTimeout(r));
  // The next request on the wire to `what`, taken off it.
  const take = (p, what) => {
    const at = p.wire.findIndex((w) => w.url.includes(what));
    if (at < 0) throw new Error(`nothing on the wire for ${what}: ${p.wire.map((w) => w.url).join(', ')}`);
    return p.wire.splice(at, 1)[0];
  };
  const waiting = (p, what) => p.wire.filter((w) => w.url.includes(what)).length;
  const withDraft = {
    entries: [
      { kind: 'user', text: 'earlier' },
      { kind: 'tool', id: 'call-1', name: 'mail__mail_reply' },
    ],
    drafts: [{ id: 'd1', call_id: 'call-1', status: 'pending', label: 'Reply', headline: 'Re: Plans' }],
  };
  const object = { id: 'd1', status: 'pending', tool: 'mail__mail_send', body: 'Plans', label: 'Reply', headline: 'Re: Plans', headers: [], other: [] };
  const card = (p) => p.entries.find((e) => e.id === 'd1');
  const opened = async () => {
    const p = page({ drafts: true });
    const first = p.load('k');
    take(p, '/api/chat/').resolve(reply(200, withDraft));
    await first;
    return p;
  };
  const reread = async (p) => {
    const again = p.catchUp('k');
    take(p, '/api/chat/').resolve(reply(200, withDraft));
    await again;
  };

  // A card placed from the list is read once, and the answer lands on the
  // card that is on the page when it arrives.
  {
    const p = await opened();
    is(waiting(p, '/api/outbox/d1'), 1, 'a card placed from the list is read from the outbox');
    const before = card(p);
    await reread(p);
    is(card(p) === before, false, 'a re-read replaces the card');
    is(waiting(p, '/api/outbox/d1'), 1, 'and does not read it a second time while the first is on the wire');
    take(p, '/api/outbox/d1').resolve(reply(200, object));
    await tick();
    is(card(p).draft?.headline, 'Re: Plans', 'the answer lands on the card that is there now');
  }

  // A send that fails after a re-read replaced the card: the card on the
  // page says so and can be sent again. It used to sit at "sending…".
  {
    const p = await opened();
    take(p, '/api/outbox/d1').resolve(reply(200, object));
    await tick();
    const sending = p.release('d1');
    is(p.card('d1').busy, true, 'Send now marks the card busy');
    // A page that keeps a copy of the draft drops it before the answer:
    // a write that landed and a reload that failed must not leave it one
    // from before the write (review of #1114).
    is(p.card('d1').writes, ['d1'], 'and the page is told a write is going out');
    await reread(p);
    is(p.card('d1').busy, true, 'which a re-read carries onto the new card');
    take(p, '/api/outbox/d1/approve').resolve(reply(500));
    await tick();
    take(p, '/api/outbox/d1').resolve(reply(200, { ...object, error: 'the mailbox refused it' }));
    await sending;
    is([p.card('d1').busy, p.card('d1').error], [false, 'nope'], 'a failed send frees the card on the page and says why');
    is(p.card('d1').stamp, 1, 'the failed send asks for a new read of the recipients');
    is(card(p).draft.error, 'the mailbox refused it', 'and the card is read again, for what the store now says');
  }

  // A reply is sent with the recipients its card read, so the release is
  // held to them. One whose recipients were not read is not sent at all:
  // nothing goes on the wire, the card says why.
  {
    const held = { ...object, tool: 'mail__mail_reply', args: { thread_id: 't1', body_markdown: 'hi' } };
    const p = await opened();
    take(p, '/api/outbox/d1').resolve(reply(200, held));
    await tick();
    const unread = p.release('d1');
    await unread;
    is(waiting(p, '/approve'), 0, 'a reply whose recipients were not read is not sent');
    is(
      [p.card('d1').busy, p.card('d1').error, p.card('d1').stamp],
      [false, 'Who this reply goes to has not been read yet, so it cannot be sent.', 0],
      'the card says why without sending'
    );

    p.card('d1').recipients = { status: 'ok', to: ['priya@example.edu'], cc: [] };
    const sending = p.release('d1');
    const sent = take(p, '/api/outbox/d1/approve');
    is(
      [sent.opts.method, JSON.parse(sent.opts.body)],
      ['POST', { recipients: { to: ['priya@example.edu'], cc: [] } }],
      'with them read, the release carries the list the card showed'
    );
    // A re-read rebuilds the card. The list it read is kept with it: the
    // draft on screen has not changed, so nothing would read one again.
    await reread(p);
    is(p.card('d1').recipients?.to, ['priya@example.edu'], 'a re-read keeps the recipients the card read');
    is(p.card('d1').stamp, 0, 'and its count of reads asked for');
    sent.resolve(reply(200));
    await sending;
    is(p.entries.at(-1).state, 'sent', 'and the card becomes the sent line');
  }

  // A page can delay a send but cannot change what the press approved.
  {
    const p = await opened();
    const draft = { ...object, tool: 'mail__mail_reply', args: { thread_id: 't1' } };
    take(p, '/api/outbox/d1').resolve(reply(200, draft));
    await tick();
    let held;
    const review = p.card('d1');
    review.recipients = { status: 'ok', to: ['lee@example.edu'], cc: [] };
    review.hold = (action) => (held = action);
    await p.release('d1');
    is(waiting(p, '/approve'), 0, 'a held send waits for the page');
    review.recipients.to[0] = 'alex@example.com';
    const sending = held.send();
    const sent = take(p, '/api/outbox/d1/approve');
    is(JSON.parse(sent.opts.body).recipients.to, ['lee@example.edu'], 'the hold keeps the recipients shown at the press');
    sent.resolve(reply(200));
    await sending;
  }

  // Save & send and Discard must also settle the current entry.
  {
    const p = await opened();
    take(p, '/api/outbox/d1').resolve(reply(200, object));
    await tick();
    const saving = p.card('d1').run('save', 'Updated plans', true);
    const edit = take(p, '/api/outbox/d1/edit');
    is(waiting(p, '/approve'), 0, 'Save & send waits for the edit');
    await reread(p);
    edit.resolve(reply(200));
    await tick();
    take(p, '/api/outbox/d1/approve').resolve(reply(200));
    await saving;
    is(card(p).state, 'sent', 'Save & send settles the current entry');
  }
  {
    const p = await opened();
    take(p, '/api/outbox/d1').resolve(reply(200, object));
    await tick();
    const discarding = p.card('d1').run('reject', 'Already handled');
    await reread(p);
    // The same callbacks serve the outbox pane. Its selection can
    // change even while a Discard is on the wire.
    const other = { ...object, id: 'd2' };
    p.push({ kind: 'draft', id: other.id, draft: other });
    p.card('d1').detail = other;
    take(p, '/api/outbox/d1/reject').resolve(reply(200));
    await discarding;
    is(card(p).state, 'rejected', 'Discard settles the current entry');
    is(p.entries.at(-1).kind, 'draft', 'a late Discard leaves the next draft alone');
  }

  // Anything that is not a reply goes as it did, with nothing to read first.
  {
    const p = await opened();
    take(p, '/api/outbox/d1').resolve(reply(200, { ...object, tool: 'mail__mail_send', args: { to: 'priya@example.edu' } }));
    await tick();
    const sending = p.release('d1');
    const sent = take(p, '/api/outbox/d1/approve');
    is([sent.opts.method, sent.opts.body], ['POST', undefined], 'a new mail is released as before');
    sent.resolve(reply(200));
    await sending;
  }

  // The same race, and the send works: the card on the page becomes the line.
  {
    const p = await opened();
    take(p, '/api/outbox/d1').resolve(reply(200, object));
    await tick();
    const sending = p.release('d1');
    await reread(p);
    take(p, '/api/outbox/d1/approve').resolve(reply(200));
    await sending;
    is(
      p.entries.map((e) => `${e.kind}:${e.state ?? e.id ?? e.text}`),
      ['user:earlier', 'tool:call-1', 'drafted:sent'],
      'a send that lands after a re-read still turns the card into "sent"'
    );
  }
}

// ---- a re-read that fails or finds the chat gone carries nothing ----
{
  const p = page();
  const first = p.load('k');
  p.wire.shift().resolve(reply(200, transcript(['earlier'])));
  await first;
  p.push({ kind: 'draft', id: 'd1' });

  const broken = p.catchUp('k');
  p.wire.shift().resolve(reply(500));
  is(await broken, false, 'a failed read says it replaced nothing');
  is(texts(p), ['earlier', 'draft'], 'and the draft is not drawn twice');

  const ended = p.catchUp('k');
  p.wire.shift().resolve(reply(410));
  is(await ended, false, 'a read that finds the chat gone replaces nothing');
  is([p.gone, p.entries.length], ['closed', 0], 'and the ended chat stays empty in memory');
}

// ---- two reads on the wire: the older answer never wins ----
{
  const p = page();
  const older = p.load('k');
  const newer = p.catchUp('k');
  const [a, b] = p.wire.splice(0);
  b.resolve(reply(200, transcript(['earlier', 'reply'])));
  a.resolve(reply(200, transcript(['earlier'], true)));
  is([await older, await newer], [false, true], 'the read that started last is the one kept');
  is([texts(p), p.partialRun], [['earlier', 'reply'], false], 'the run it saw end stays ended');
}

// ---- a done that overtakes the read ----
{
  const p = page();
  const read = p.load('k');
  p.done();
  p.wire.shift().resolve(reply(200, transcript(['earlier'], true)));
  await read;
  await settle();
  is(p.wire.length, 1, 'a read that saw a run the page already heard end reads again');
  p.wire.shift().resolve(reply(200, transcript(['earlier', 'reply'])));
  await settle();
  is([texts(p), p.partialRun], [['earlier', 'reply'], false], 'and lands on the finished run');
}

// ---- the plan: a slow transcript read never puts back an older plan ----
{
  const p = page();
  const slow = p.load('k'); // mid-run: the read that carries the history
  const fresh = p.refreshTodo(); // the run revised its plan meanwhile
  const [t, plan] = p.wire.splice(0);
  plan.resolve(reply(200, { todo: [{ content: 'revised step' }] }));
  await fresh;
  t.resolve(reply(200, { ...transcript(['earlier'], true), todo: [{ content: 'old step' }] }));
  await slow;
  is(p.todo.map((s) => s.content), ['revised step'], 'the plan read that started last is the plan shown');
  is(texts(p), ['earlier'], 'and the slow read still delivers its history');
}

console.log(`\n${passed} passed, ${failed} failed`);
if (failed) process.exit(1);
