// The mail reader's files: what is drawn under a message and what opens.
import assert from 'node:assert/strict';
import { messageFiles, threadFiles, MAX_SHOWN } from '../src/lib/mail-files.js';

let passed = 0;
const test = async (name, fn) => {
  await fn();
  passed++;
};

const listing = {
  account: 'work',
  messages: [
    { attachments: [], pictures: [] },
    {
      attachments: [
        { number: 1, name: 'quote.pdf', mime_type: 'application/pdf', size: 2048, kind: 'file' },
        { number: 2, name: 'scan', mime_type: 'image/jpeg', size: 900, kind: 'file' },
        { number: 3, name: 'Budget.xlsx', mime_type: 'application/x', size: null, kind: 'link' },
        { number: 4, name: 'Fwd.eml', mime_type: 'message/rfc822', size: 300, kind: 'message' },
        { number: 5, name: 'drawing.svg', mime_type: 'image/svg+xml', size: 10, kind: 'file' },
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
  const got = messageFiles(listing, 1, 'work', 'T/1=');
  assert.deepEqual(
    got.pictures.map((p) => p.name),
    ['logo.png', 'scan'],
    'not SVG, and not an entry without a place',
  );
  const q = new URL(got.pictures[0].url, 'http://x').searchParams;
  assert.deepEqual([q.get('thread'), q.get('account'), q.get('message'), q.get('picture'), q.get('number')], ['T/1=', 'work', '1', '0', null]);
  assert.equal(new URL(got.pictures[1].url, 'http://x').searchParams.get('number'), '2');
  assert.equal(got.more, 0);
});

await test('every attachment is a row; only a fetchable one has an address', () => {
  const rows = messageFiles(listing, 1, 'work', 't').files;
  assert.deepEqual(
    rows.map((f) => [f.number, f.view, Boolean(f.url)]),
    [
      [1, 'pdf', true],
      [2, 'image', true], // by the mailbox's type: the name has no extension
      [3, null, false], // a link has no bytes
      [4, null, true], // an email downloads
      [5, null, true], // SVG is markup: a download, never shown
    ],
  );
  assert.equal(rows[2].size, null);
});

await test('a message the listing does not have shows nothing', () => {
  for (const [l, i] of [[listing, 0], [listing, 7], [null, 0], [{}, 0], [{ messages: 'x' }, 0]]) {
    assert.deepEqual(messageFiles(l, i, 'a', 't'), { pictures: [], files: [], more: 0 });
  }
});

await test('pictures past the limit are counted, not drawn', () => {
  const many = { messages: [{ attachments: [], pictures: Array.from({ length: MAX_SHOWN + 3 }, (_, n) => ({ picture: n, name: `p${n}`, mime_type: 'image/png' })) }] };
  const got = messageFiles(many, 0, 'a', 't');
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
    return { ok: false, status: 502 };
  };
  await assert.rejects(threadFiles(bad, 'a', 't2'), /502/);
  await assert.rejects(threadFiles(bad, 'a', 't2'), /502/);
  assert.equal(failures, 2);
});

console.log(`mail-files: ${passed} passed`);
