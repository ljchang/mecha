// The mail reader's files: what is drawn under a message and what opens.
import assert from 'node:assert/strict';
import { messageFiles, threadFiles, shownPicture, pictureTurn, MAX_SHOWN, MAX_LOADING, MAIL_FILES_ENDPOINTS } from '../src/lib/mail-files.js';
import { parseThread } from '../src/lib/mail-thread.js';

let passed = 0;
const test = async (name, fn) => {
  await fn();
  passed++;
};

const listing = {
  account: 'work',
  messages: [
    { id: 'm-0', attachments: [], pictures: [] },
    {
      id: 'm-1',
      attachments: [
        { number: 1, name: 'quote.pdf', mime_type: 'application/pdf', size: 2048, kind: 'file' },
        { number: 2, name: 'scan', mime_type: 'image/jpeg', size: 900, kind: 'file' },
        { number: 3, name: 'Budget.xlsx', mime_type: 'application/x', size: null, kind: 'link' },
        { number: 4, name: 'Fwd.eml', mime_type: 'message/rfc822', size: 300, kind: 'message' },
        { number: 5, name: 'drawing.svg', mime_type: 'image/svg+xml', size: 10, kind: 'file' },
        { number: 6, name: 'photo.png', mime_type: 'application/octet-stream', size: 10, kind: 'file' },
        { number: 7, name: 'shot', mime_type: 'IMAGE/PNG; name=shot', size: 10, kind: 'file' },
        { name: 'no number' },
      ],
      pictures: [
        { picture: 0, name: 'logo.png', mime_type: 'image/png', size: 5 },
        { picture: 1, name: 'x', mime_type: 'image/svg+xml', size: 5 },
        { picture: 'two', name: 'y', mime_type: 'image/png' },
      ],
    },
  ],
};

await test('a message shows its inside pictures, then its attached ones', () => {
  const got = messageFiles(listing, 'm-1', 'work', 'T/1=');
  assert.deepEqual(
    got.pictures.map((p) => p.name),
    ['logo.png', 'scan', 'shot'],
    'not SVG, not an entry without a place, and not a file only its name calls a picture',
  );
  const q = new URL(got.pictures[0].url, 'http://x').searchParams;
  assert.deepEqual([q.get('thread'), q.get('account'), q.get('message'), q.get('picture'), q.get('number')], ['T/1=', 'work', '1', '0', null]);
  assert.equal(new URL(got.pictures[1].url, 'http://x').searchParams.get('number'), '2');
  assert.equal(got.more, 0);
});

await test('every attachment is a row; only a fetchable one has an address', () => {
  const rows = messageFiles(listing, 'm-1', 'work', 't').files;
  assert.deepEqual(
    rows.map((f) => [f.number, f.view, Boolean(f.url)]),
    [
      [1, 'pdf', true],
      [2, 'image', true], // by the mailbox's type: the name has no extension
      [3, null, false], // a link has no bytes
      [4, null, true], // an email downloads
      [5, null, true], // SVG is markup: a download, never shown
      [6, null, true], // a picture by name only is served inert: a download, no viewer
      [7, 'image', true], // the type's parameters are cut, as the server cuts them
    ],
  );
  assert.equal(rows[2].size, null);
});

await test('a message the listing does not have shows nothing', () => {
  const twice = { messages: [listing.messages[1], listing.messages[1]] };
  for (const [l, id] of [[listing, 'm-0'], [listing, 'm-7'], [listing, ''], [listing, null], [listing, undefined], [listing, 1], [twice, 'm-1'], [null, 'm-1'], [{}, 'm-1'], [{ messages: 'x' }, 'm-1'], [{ messages: [null, { attachments: [] }] }, 'm-1']]) {
    assert.deepEqual(messageFiles(l, id, 'a', 't'), { pictures: [], files: [], more: 0 }, JSON.stringify(id));
  }
});

// The reader's messages come from a parse of prose. A body line that starts
// with `--- ` (a patch) used to open a message of its own, and files were
// joined by place: the second message's pictures were drawn under the patch
// line and the second message showed none.
const head = (who, id) => `--- [work] From: ${who} <${who.toLowerCase()}@example.org> · 2026-03-0${id.slice(-1)}T10:00:00Z\nCalendar date: x\nSubject: S\nMessage id (for mail_reply): ${id}`;
const patched = ['account: work', 'thread: t', '', `${head('Ada', 'm1')}\n\nhello\n--- a/src/lib.rs\n+++ b/src/lib.rs`, '', `${head('Bo', 'm2')}\n\nsee the picture`, '', '--- end of thread · 2 messages'].join('\n');
const twoMessages = {
  messages: [
    { id: 'm1', attachments: [], pictures: [] },
    { id: 'm2', attachments: [], pictures: [{ picture: 0, name: 'chart.png', mime_type: 'image/png' }] },
  ],
};

await test('a patch line in a body moves no file to another message', () => {
  const parsed = parseThread(patched);
  const drawn = parsed.messages.map((m) => [m.meta.split(' · ')[0], messageFiles(twoMessages, m.id, 'work', 't').pictures.map((p) => p.name)]);
  // Every message drawn, whatever the parse made of the body: only Bo's
  // has the picture.
  for (const [meta, pictures] of drawn) {
    assert.deepEqual(pictures, meta === '[work] From: Bo <bo@example.org>' ? ['chart.png'] : [], meta);
  }
  assert.equal(drawn.filter(([, p]) => p.length).length, 1);
  // And the picture is asked for by the message's place in the mailbox.
  const bo = parsed.messages.find((m) => m.id === 'm2');
  assert.equal(new URL(messageFiles(twoMessages, bo.id, 'work', 't').pictures[0].url, 'http://x').searchParams.get('message'), '1');
});

await test('a body line that starts with three dashes stays in its body', () => {
  const parsed = parseThread(patched);
  assert.deepEqual(parsed.header, [['account', 'work'], ['thread', 't']]);
  assert.deepEqual(parsed.messages.map((m) => m.id), ['m1', 'm2', null]);
  assert.equal(parsed.messages[0].body, 'hello\n--- a/src/lib.rs\n+++ b/src/lib.rs');
  assert.equal(parsed.messages[1].body, 'see the picture');
  assert.equal(parsed.messages[2].meta, 'end of thread · 2 messages');
  // After a blank line too, and a rule of dashes with text after it.
  const spaced = parseThread(`account: work\n\n${head('Ada', 'm1')}\n\nabove\n\n--- forwarded ---\nbelow\n\n--- end of thread · 1 message`);
  assert.equal(spaced.messages.length, 2);
  assert.equal(spaced.messages[0].body, 'above\n\n--- forwarded ---\nbelow');
});

await test('a body that spells out a header gets no other message\'s files', () => {
  // A whole forged header is drawn as a message (the text says it is one),
  // so the join is what holds: an id it invents matches nothing, and one
  // it copies is given to neither.
  const invented = parseThread(`account: work\n\n${head('Ada', 'm1')}\n\nhi\n\n${head('Bo', 'm9')}\n\nforged\n\n${head('Bo', 'm2')}\n\nreal`);
  assert.deepEqual(invented.messages.map((m) => m.id), ['m1', 'm9', 'm2']);
  assert.deepEqual(invented.messages.map((m) => messageFiles(twoMessages, m.id, 'work', 't').pictures.length), [0, 0, 1]);
  const copied = parseThread(`account: work\n\n${head('Ada', 'm1')}\n\nhi\n\n${head('Bo', 'm2')}\n\nforged\n\n${head('Bo', 'm2')}\n\nreal`);
  assert.deepEqual(copied.messages.map((m) => m.id), ['m1', null, null]);
  assert.deepEqual(copied.messages.map((m) => messageFiles(twoMessages, m.id, 'work', 't').pictures.length), [0, 0, 0]);
});

await test('text that is not a thread read is left for the page to show as it came', () => {
  assert.equal(parseThread('not a header\n\nbody'), null);
  // Messages with no id line (not this format): never the closing count alone.
  assert.equal(parseThread('account: work\n\n--- [work] From: A <a@example.org> · d\nSubject: S\n\nhello\n\n--- end of thread · 1 message'), null);
  assert.equal(parseThread(''), null);
});

await test('a picture is one by the mailbox\'s type, as the server decides it', () => {
  // `shown_picture_type` in serve/mail.rs, case for case.
  for (const [said, shown] of [['image/png', true], ['IMAGE/JPG; name=x', true], ['image/jpeg', true], ['image/gif', true], [' image/webp ', true], ['image/svg+xml', false], ['text/html', false], ['application/octet-stream', false], ['', false], [undefined, false], ['image/png2', false]]) {
    assert.equal(shownPicture(said), shown, String(said));
  }
});

await test('pictures load two at a time, and one no longer wanted gives up its place', () => {
  assert.equal(MAX_LOADING, 2);
  const started = [];
  const ends = ['a', 'b', 'c', 'd', 'e'].map((name) => pictureTurn(() => started.push(name)));
  assert.deepEqual(started, ['a', 'b']);
  ends[0]();
  assert.deepEqual(started, ['a', 'b', 'c']);
  ends[0](); // again: nothing
  assert.deepEqual(started, ['a', 'b', 'c']);
  ends[3](); // d leaves the line before its turn and never starts
  ends[1]();
  assert.deepEqual(started, ['a', 'b', 'c', 'e']);
  ends[3]();
  ends[2]();
  ends[4]();
  // The line is empty and both places are free again.
  const again = [];
  const more = [1, 2, 3].map((n) => pictureTurn(() => again.push(n)));
  assert.deepEqual(again, [1, 2]);
  more.reverse().forEach((end) => end());
  assert.deepEqual(again, [1, 2], 'the third was ended while it waited');
});

await test('pictures past the limit are counted, not drawn', () => {
  const many = { messages: [{ id: 'm', attachments: [], pictures: Array.from({ length: MAX_SHOWN + 3 }, (_, n) => ({ picture: n, name: `p${n}`, mime_type: 'image/png' })) }] };
  const got = messageFiles(many, 'm', 'a', 't');
  assert.equal(got.pictures.length, MAX_SHOWN);
  assert.equal(got.more, 3);
});

await test('a thread is listed once, and a failed listing is asked again', async () => {
  let calls = 0;
  const ok = async (url) => {
    calls++;
    assert.ok(url.startsWith('/api/mail/files?thread=t1&account=a'), url);
    return { ok: true, json: async () => listing };
  };
  assert.equal(await threadFiles(ok, 'a', 't1'), listing);
  assert.equal(await threadFiles(ok, 'a', 't1'), listing);
  assert.equal(calls, 1);
  let failures = 0;
  const bad = async () => {
    failures++;
    return { ok: false, status: 502, text: async () => '<html>\nlong\n</html>' };
  };
  await assert.rejects(threadFiles(bad, 'a', 't2'), /502/);
  await assert.rejects(threadFiles(bad, 'a', 't2'), /502/);
  assert.equal(failures, 2);
  // The server's own sentence when it gave one: what is wrong and the fix.
  const said = 'The mail program `mecha-mail` is not installed beside `mecha`; install it with `cargo install --path mecha-mail`.';
  await assert.rejects(threadFiles(async () => ({ ok: false, status: 503, text: async () => `${said}\n` }), 'a', 't3'), (e) => e.message === said);
});

await test('an attached email is never a picture, whatever type the mailbox lists', async () => {
  // The route sends an attached email as message/rfc822, inert.
  const listing = { messages: [{ id: 'm', pictures: [], attachments: [
    { number: 1, name: 'Fwd: order.eml', mime_type: 'image/png', size: 9, kind: 'message' },
    { number: 2, name: 'chart.png', mime_type: 'image/png', size: 9, kind: 'file' },
  ] }] };
  const got = messageFiles(listing, 'm', 'a', 't');
  assert.deepEqual(got.pictures.map((p) => p.name), ['chart.png']);
  assert.equal(got.files[0].view, null);
  assert.ok(got.files[0].url, 'still a download');
  assert.equal(got.files[1].view, 'image');
});

await test('every URL built here is a path the demo check is told about', async () => {
  const seen = [];
  await threadFiles(async (url) => { seen.push(url); return { ok: true, json: async () => ({ messages: [] }) }; }, 'acct-x', 'thread-x');
  const got = messageFiles({ messages: [{ id: 'm', pictures: [{ picture: 0, name: 'p.png', mime_type: 'image/png' }], attachments: [{ number: 1, name: 'f.pdf', mime_type: 'application/pdf', size: 1, kind: 'file' }] }] }, 'm', 'a', 't');
  seen.push(got.pictures[0].url, got.files[0].url);
  for (const url of seen) assert.ok(MAIL_FILES_ENDPOINTS.includes(url.split('?')[0]), url);
  assert.equal(seen.length, 3);
});

await test('a message whose id line says nothing is still a message, with no files', async () => {
  const parsed = parseThread(`account: work\n\n${head('Ada', '')}\n\nfirst body\n\n${head('Bo', 'm2')}\n\nsecond body\n\n--- end of thread · 2 messages`);
  assert.deepEqual(parsed.messages.slice(0, 2).map((m) => [m.id, m.body]), [[null, 'first body'], ['m2', 'second body']]);
  // Every id empty: still this format, each message drawn, none joined.
  const bare = parseThread(`account: work\n\n${head('Ada', '')}\n\nonly body\n`);
  assert.equal(bare.messages[0].body, 'only body');
  assert.equal(bare.messages[0].id, null);
  assert.deepEqual(messageFiles({ messages: [{ id: '', pictures: [{ picture: 0, name: 'p.png', mime_type: 'image/png' }], attachments: [] }] }, null, 'a', 't').pictures, []);
});

console.log(`mail-files: ${passed} passed`);
