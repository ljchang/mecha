// The two Mail readers share the list, its join and the card itself.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { compile, compileModule } from 'svelte/compiler';
import { derived, effect_root, flush, get } from 'svelte/internal/client';
import { ROUTES } from '../src/demo/index.js';
import { acceptVerb, keyOf, sortRows } from '../src/lib/mail-desk.js';
import { parseThread } from '../src/lib/mail-thread.js';
import { placeDrafts, threadDrafts, AFTER_THREAD } from '../src/lib/thread-drafts.js';
import { draftCard } from '../src/lib/draft-card.js';
import { liveThread } from '../src/lib/outbox-view.js';

let passed = 0;
async function check(name, test) {
  await test();
  console.log('  ok    ' + name);
  passed++;
}

const thread = { thread_id: 't', account: 'work' };
const reply = {
  ...thread, id: 'd', status: 'pending', tool: 'mail__mail_reply',
  created_at: '2026-12-01T08:00:00Z', message_id: null,
};
const detail = ({ thread_id, message_id, account, ...row }) => ({
  ...row, args: { thread_id, message_id, account },
});
const messages = [{ id: 'm1' }, { id: 'm2' }];

await check('only pending drafts for this thread and account', () => {
  const pending = [
    reply,
    { ...reply, id: 'implicit', account: null },
    { ...reply, account: 'home' },
    { ...reply, thread_id: 'other' },
    { ...reply, account: null, thread_id: 'other' },
    { ...reply, status: 'sent' },
    { ...reply, status: 'rejected' },
    { ...reply, tool: 'mail_send' },
    { ...reply, kind: 'publish' },
  ];
  assert.deepEqual(threadDrafts({ pending }, thread).rows.map((r) => r.id), ['d', 'implicit']);
});

await check('pinned replies and forwards follow their message in staging order', () => {
  const early = { ...reply, message_id: 'm1' };
  const later = { ...early, id: 'f', tool: 'mail__mail_forward', created_at: '2026-12-01T09:00:00Z' };
  const { rows } = threadDrafts({ pending: [later, early] }, thread);
  const placed = placeDrafts(rows.map(detail), thread, messages);
  assert.deepEqual(placed.get(0), [detail(early), detail(later)]);
  assert.equal(placed.size, 1);
});

await check('an unpinned reply follows the newest message, and a named message that is gone follows none', () => {
  const parsed = parseThread([
    'account: work', '', '--- first', 'Message id (for mail_reply): m1', '', 'hello',
    '--- second', 'Message id (for mail_reply): ', '', 'again', '--- end of thread · 2 messages',
  ].join('\n'));
  const unpinned = detail(reply);
  const gone = detail({ ...reply, id: 'missing', message_id: 'gone' });
  const placed = placeDrafts([unpinned, gone], thread, parsed.messages);
  assert.deepEqual([placed.get(1), placed.get(AFTER_THREAD)], [[unpinned], [gone]]);
  assert.deepEqual(placeDrafts([unpinned, gone], thread, []).get(AFTER_THREAD), [unpinned, gone]);
});

// Review of #1115: an unpinned forward was placed by the reply's rule, under
// the newest message, while its own card named the message its files come
// from. The place asks what the card asks (`forwardedMessage`).
await check('an unpinned forward follows the message its files come from, or no message at all', () => {
  const listing = (n, name) => `Attachments (fetch one by its number with mail_attachment_get, or forward it with mail_forward):\n  [${n}] ${name} · application/pdf · 86 KB`;
  const msg = (who, id, body) => `--- [work] From: ${who} <${id}@example.com> · 2026-09-21T10:00:00Z\nCalendar date: x\nSubject: S\nMessage id (for mail_reply): ${id}\n\n${body}`;
  const read = (bodies) => [...bodies.map((b, i) => msg('Priya', `m${i + 1}`, b)), `--- end of thread · ${bodies.length} messages`].join('\n\n');
  const forward = (text, args) => ({
    id: 'f', status: 'pending', tool: 'mail__mail_forward', created_at: '2026-12-01T09:00:00Z',
    args: { thread_id: 't', account: 'work', ...args },
    sources: [{ tool: 'mail__mail_get_thread', text }],
  });
  const page = [{ id: 'm1' }, { id: 'm2' }, { id: 'm3' }, { footer: true }];
  const files = { attachments: [{ number: 1, name: 'Quote.pdf' }] };
  const told = forward(read([`Quote attached.\n\n${listing(1, 'Quote.pdf')}`, 'Thanks.', 'Any news?']), files);
  assert.deepEqual([...placeDrafts([told], thread, page).keys()], [0], 'under the message that carries the file, not the newest');
  // Two messages list the file, or none does: the card says it cannot
  // tell, and the place says nothing either.
  const twice = forward(read([listing(1, 'Quote.pdf'), listing(1, 'Quote.pdf'), 'Any news?']), files);
  const none = forward(read(['Hello.', 'Thanks.', 'Any news?']), files);
  const unread = { ...told, sources: [] };
  for (const draft of [twice, none, unread]) {
    assert.deepEqual([...placeDrafts([draft], thread, page).keys()], [AFTER_THREAD]);
  }
});

await check('a settled or retargeted detail cannot mount on the old thread', () => {
  for (const change of [{ status: 'sent' }, { account: 'home' }, { thread_id: 'new' }]) {
    assert.equal(placeDrafts([detail({ ...reply, ...change })], thread, messages).size, 0);
  }
});

await check('an unreadable list is different from an empty one', () => {
  for (const list of [null, {}, { pending: 'error' }]) {
    const result = threadDrafts(list, thread);
    assert.ok(result.error);
    assert.equal(result.rows, undefined);
  }
  assert.deepEqual(threadDrafts({ pending: [] }, thread), { rows: [] });
});

await check('both Mail pages mount the same keyed review', () => {
  const source = (file) => readFileSync(new URL('../src/lib/' + file, import.meta.url), 'utf8');
  for (const page of ['Mail.svelte', 'MailDesk.svelte']) {
    assert.match(source(page), /{#key keyOf\(cur\)}\s*<ThreadDrafts/);
    assert.match(source(page), /<ReplyAfter row={cur} reload={q.load}/);
    assert.match(source(page), /onSent={q.load}/);
    assert.match(source(page), /session={q\.draftSession\(cur\)}/);
    assert.doesNotMatch(source(page), /<DraftCard|<ReplyRecipients/);
  }
  const reader = source('ThreadDrafts.svelte');
  assert.match(reader, /as detail \(detail.id\)}/);
  assert.match(reader, /<DraftCard {detail} {live} onchange=/);
  assert.doesNotMatch(reader, /setInterval|setTimeout/);
});

// Run the reader's real fetch effect without the DOM or the card's own reads.
function clientModule(filename) {
  const file = new URL('../src/lib/' + filename, import.meta.url);
  const source = readFileSync(file, 'utf8');
  const options = { filename, generate: 'client' };
  const compiled = filename.endsWith('.svelte')
    ? compile(source.split('</script>')[0].replace(/import DraftCard .*?;/, '') + '</script>', { ...options, discloseVersion: false })
    : compileModule(source, options);
  // Node's server build makes SvelteMap a plain Map, so removing a
  // committed key would never update the visible rows in this test.
  const code = compiled.js.code.replace(/from (["'])([^"']+)\1/g, (_, quote, id) => {
    const url = id.startsWith('.') ? new URL(id, file) : import.meta.resolve(id).replace('/index-server.js', '/index-client.js');
    return `from '${url}'`;
  });
  return import(`data:text/javascript;base64,${Buffer.from(code).toString('base64')}`);
}

const { MailQueue } = await clientModule('mail-queue.svelte.js');
const { default: ThreadDrafts } = await clientModule('ThreadDrafts.svelte');

await check('a reply or forward hides the open row and advances, and Undo brings it back', async () => {
  const rows = structuredClone(demo('/api/mail'));
  const current = () => sortRows(q.laneRows('respond'))[0];
  let toast;
  const q = new MailQueue({
    say: (text, undo, note) => { toast = { undo, note }; },
    keepKey: () => current() ? keyOf(current()) : null,
  });
  const original = globalThis.fetch;
  let starts = 0;
  globalThis.fetch = async (url) => {
    if (url === '/api/mail') return Response.json(rows);
    assert.equal(url, '/api/mail/act');
    starts++;
    return Response.json({ detached: true });
  };
  try {
    await q.load();
    const [first, next] = sortRows(q.laneRows('respond'));
    assert.equal(acceptVerb(first), 'reply');
    for (const verb of ['reply', 'forward']) {
      assert.ok(q.hold([{ verb, row: first }], verb));
      assert.ok(q.hidden.has(keyOf(first)));
      assert.equal(keyOf(current()), keyOf(next));
      assert.notEqual(current().subject || current().summary, first.subject || first.summary);
      assert.ok(toast.undo);
      assert.match(toast.note, /in Drafts or on its thread under “Drafted”/);
      assert.ok(q.undo());
      assert.equal(keyOf(current()), keyOf(first));
    }
    assert.equal(starts, 0);
    assert.ok(q.hold([{ verb: 'reply', row: first }], 'Reply'));
    q.pending.flush();
    await new Promise(setImmediate);
    await q.load();
    assert.equal(starts, 1);
    assert.ok(q.hidden.has(keyOf(first)));
    rows.find((r) => keyOf(r) === keyOf(first)).state = 'drafted';
    await q.load();
    assert.equal(keyOf(current()), keyOf(next));
    assert.ok(q.laneRows('drafted').some((r) => keyOf(r) === keyOf(first)));
  } finally {
    q.pending.undo();
    globalThis.fetch = original;
  }
});

await check('only the displayed successful read acknowledges the matching arrival', async () => {
  const q = new MailQueue({ say: () => {} });
  const record = { ...thread, reply_owed: { task: 'birch', latest: 'today', new_message: true } };
  q.rows = [record];
  const calls = [];
  const original = globalThis.fetch;
  globalThis.fetch = async (url, opts) => {
    if (url.startsWith('/api/mail/read?')) return new Response('thread');
    calls.push(JSON.parse(opts.body));
    return new Response('');
  };
  try {
    q.readAround(record, []);
    await new Promise(setImmediate);
    await q.seen(record, { status: 'error', arrival: 'today' });
    await q.seen(record, { status: 'ok', arrival: 'yesterday' });
    assert.equal(calls.length, 0);
    await q.seen(record, q.reads.get(keyOf(record)));
    assert.deepEqual(calls, [{ verb: 'reply-seen', task: 'birch', latest: 'today', account: record.account, thread: record.thread_id }]);
    assert.equal(q.rows[0].reply_owed.new_message, false);
  } finally { globalThis.fetch = original; }
});

await check('new mail invalidates the cached read without ending Reply owed', async () => {
  const q = new MailQueue({ say: () => {} });
  const record = { ...thread, state: 'reply_owed', reply_owed: { task: 'birch', linked: true, latest: 'today' } };
  const original = globalThis.fetch;
  globalThis.fetch = async () => Response.json([record]);
  try {
    q.reads.set(keyOf(record), { status: 'ok', text: 'old', arrival: 'yesterday' });
    await q.load();
    assert.equal(q.reads.has(keyOf(record)), false);
    assert.equal(q.laneRows('reply_owed').length, 1);
    q.inbox = [{ ...thread, fromInbox: true }];
    assert.equal(q.inboxRows[0].reply_owed.task, 'birch');
    assert.equal(q.hold([{ row: record, verb: 'archive' }], 'Archive'), false);
    record.reply_owed.returned = 'draft';
    record.draft_session = 'new';
    await q.load();
    assert.equal(q.draftSession(q.laneRows('respond')[0]), 'new');
  } finally {
    globalThis.fetch = original;
  }
});

await check('a reopened thread reads the outbox again when its drafting session changes', async () => {
  const q = new MailQueue({ say: () => {} });
  const record = { ...thread, state: 'drafted', draft_session: 'one' };
  const original = globalThis.fetch;
  const reads = [];
  globalThis.fetch = async (url) => {
    if (url === '/api/mail') return Response.json([record]);
    reads.push(url);
    if (url === '/api/outbox') return Response.json({ pending: record.draft_session === 'two' ? [reply] : [] });
    return Response.json(detail(reply));
  };
  let dispose;
  try {
    await q.load();
    const reopened = q.laneRows('drafted')[0];
    dispose = effect_root(() => {
      const session = derived(() => q.draftSession(reopened));
      ThreadDrafts(null, {
        thread: reopened, messages, read: { status: 'ok', text: '' }, live: q.draftThreads,
        get session() { return get(session); },
      });
    });
    flush();
    assert.deepEqual(reads, ['/api/outbox']);
    await q.load();
    flush();
    assert.deepEqual(reads, ['/api/outbox']);
    record.draft_session = 'two';
    await q.load();
    flush();
    await new Promise(setImmediate);
    assert.equal(q.draftSession({ ...thread, account: 'home' }), undefined);
    assert.deepEqual(reads, ['/api/outbox', '/api/outbox', '/api/outbox/d']);
  } finally {
    dispose?.();
    globalThis.fetch = original;
  }
});

function demo(path) {
  const url = new URL(path, 'https://example.com');
  for (const [method, pattern, handler] of ROUTES) {
    const match = pattern.exec(url.pathname);
    if (match && method === 'GET') return handler(url, match.slice(1));
  }
  assert.fail(path);
}

const open = demo('/api/mail').find((row) => row.thread_id === 'thr-8812');
const text = await demo('/api/mail/read?thread=thr-8812&account=work').text();
await check('the demo thread carries ob-4417 under the newest sender', () => {
  const list = threadDrafts(demo('/api/outbox'), open);
  assert.deepEqual(list.rows.map((r) => r.id), ['ob-4417']);
  const drafts = list.rows.map((r) => demo('/api/outbox/' + r.id));
  const parsed = parseThread(text);
  assert.deepEqual(placeDrafts(drafts, open, parsed.messages).get(2), drafts);
  assert.equal(parsed.messages[2].id, demo('/api/outbox/ob-4417/recipients').answers.id);
  assert.ok(liveThread(text, open.account).verified);
  assert.ok(draftCard(drafts[0]).readThread.verified);
});

console.log(`\n${passed} passed, 0 failed`);
