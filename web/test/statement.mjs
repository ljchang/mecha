// Marking a statement: what the page asks the server and what it draws.
import assert from 'node:assert/strict';
import { STATEMENT_ENDPOINTS, isMonth, monthOf, monthName, readStatement, markStatement, unmarkStatement, monthMarks, markOf, describe, markedLine, takenBackLine, wouldBeLine, addsLine } from '../src/lib/statement.js';

let passed = 0;
const test = async (name, fn) => {
  await fn();
  passed++;
};

// A server that records what it was asked and answers from a table.
const server = (answers) => {
  const asked = [];
  const fetcher = async (url, init = {}) => {
    asked.push({ url, method: init.method ?? 'GET', body: init.body ? JSON.parse(init.body) : null, headers: init.headers ?? {} });
    const answer = answers[url.split('?')[0]];
    if (answer instanceof Error) return { ok: false, status: 502, text: async () => answer.message, json: async () => ({}) };
    return { ok: true, status: 200, text: async () => JSON.stringify(answer), json: async () => answer };
  };
  return { asked, fetcher };
};

const shown = {
  month: '2026-12',
  account: 'work',
  thread: 't-1',
  message: '<m1@example.org>',
  from: 'lab@example.org',
  subject: 'Card charges',
  received: '2026-12-07T09:00:00Z',
  sha256: 'a'.repeat(64),
  vendors: [
    { vendor: 'acme-cloud', name: 'Acme Cloud', in_month: 2, undated: 0 },
    { vendor: 'other-co', name: '', in_month: 0, undated: 1 },
  ],
  rows: 9,
  unmatched_in_month: 1,
  other_months: 3,
  not_approved: ['quiet-co'],
  unreadable: 0,
  marked: { marks: 1, need: ['acme-cloud'] },
  need_after: ['acme-cloud', 'other-co'],
};

await test('a month is read off a date, named, and checked as the server checks it', () => {
  assert.equal(monthOf('2026-12-15T12:00:00Z'), '2026-12');
  assert.equal(monthOf('not a date'), '');
  assert.equal(monthOf(''), '');
  assert.equal(monthOf(undefined), '');
  assert.equal(monthName('2026-12'), 'December 2026');
  assert.equal(monthName('2026-01'), 'January 2026');
  assert.equal(monthName('soon'), 'soon');
  assert.equal(monthName(undefined), '');
  for (const ok of ['2026-12', '2026-01']) assert.ok(isMonth(ok), ok);
  for (const not of ['2026-13', '2026-00', '26-12', '2026-1', 'December', '', null, undefined, '2026-12-01']) assert.ok(!isMonth(not), String(not));
});

await test('a read names the message and the month, and nothing else', async () => {
  const { asked, fetcher } = server({ '/api/invoices/statement/read': shown });
  const got = await readStatement(fetcher, { account: 'work', thread: 't-1', message: '<m1@example.org>', month: '2026-12', extra: 'x' });
  assert.equal(got, shown);
  assert.deepEqual(asked[0].body, { account: 'work', thread: 't-1', message: '<m1@example.org>', month: '2026-12' });
  assert.equal(asked[0].method, 'POST');
  // No id for the message: it is left out, and the server says if the
  // thread has more than one.
  await readStatement(fetcher, { account: 'work', thread: 't-1', message: null, month: '2026-12' });
  assert.deepEqual(asked[1].body, { account: 'work', thread: 't-1', month: '2026-12' });
});

await test('a mark carries what the read answered: the message, the hash and the list', async () => {
  const { asked, fetcher } = server({ '/api/invoices/statement/mark': { ok: true, need: ['acme-cloud', 'other-co'] } });
  // The read answered another message id than the page asked with: the
  // mark names the one the server read.
  await markStatement(fetcher, { ...shown, message: '<the-one-read@example.org>', vendors: 'never sent' });
  assert.deepEqual(asked[0].body, {
    account: 'work',
    thread: 't-1',
    message: '<the-one-read@example.org>',
    month: '2026-12',
    sha256: 'a'.repeat(64),
    need: ['acme-cloud', 'other-co'],
    unreadable: 0,
  });
  // What the vault said of its own files goes back as it was shown.
  await markStatement(fetcher, { ...shown, unreadable: 2, need_after: undefined });
  assert.deepEqual([asked[1].body.need, asked[1].body.unreadable], [[], 2]);
});

await test("a refusal is the server's own sentence, and a long or many-lined one is not shown", async () => {
  const said = 'The message is not the one that was shown: its body changed, or another message was named. Read it again before marking it.';
  const refusing = server({ '/api/invoices/statement/mark': new Error(`${said}\n`) });
  await assert.rejects(markStatement(refusing.fetcher, shown), (e) => e.message === said);
  const long = server({ '/api/invoices/statement/read': new Error('x'.repeat(500)) });
  await assert.rejects(readStatement(long.fetcher, shown), /the server answered 502/);
  const lines = server({ '/api/invoices/statement': new Error('a page\nof markup') });
  await assert.rejects(monthMarks(lines.fetcher, '2026-12'), /the server answered 502/);
});

await test('a mark is taken back by its own message, and a month is asked by name', async () => {
  const { asked, fetcher } = server({
    '/api/invoices/statement/unmark': { ok: true, vault: 'kept' },
    '/api/invoices/statement': { month: '2026-12', need: [], marks: [] },
  });
  await unmarkStatement(fetcher, { account: 'work', thread: 't-1', message: '<m1@example.org>', sha256: 'x', vendors: [] }, '2026-12');
  assert.deepEqual(asked[0].body, { account: 'work', thread: 't-1', message: '<m1@example.org>', month: '2026-12' });
  await monthMarks(fetcher, '2026-12');
  assert.equal(asked[1].url, '/api/invoices/statement?month=2026-12');
  assert.equal(asked[1].method, 'GET');
  // Every path built here is one the docs demo is checked against.
  for (const { url } of asked) assert.ok(STATEMENT_ENDPOINTS.includes(url.split('?')[0]), url);
});

await test("a message's mark is found by its id, and a message with no id has none", () => {
  const marks = [
    { account: 'work', thread: 't-1', message: '<m1@example.org>' },
    { account: 'work', thread: 't-1', message: '<m2@example.org>' },
    { account: 'work', thread: 't-2', message: '<m9@example.org>' },
    { account: 'home', thread: 't-1', message: '<m1@example.org>' },
  ];
  const marked = { marks };
  assert.equal(markOf(marked, { account: 'work', thread: 't-1', message: '<m2@example.org>' }), marks[1]);
  assert.equal(markOf(marked, { account: 'work', thread: 't-1', message: '<m3@example.org>' }), null);
  // No id, no mark: not even a thread's only one.
  assert.equal(markOf(marked, { account: 'work', thread: 't-2', message: null }), null);
  assert.equal(markOf(marked, { account: 'work', thread: 't-2', message: '' }), null);
  assert.equal(markOf(marked, { account: 'work', thread: 't-2', message: '<m9@example.org>' }), marks[2]);
  assert.equal(markOf(marked, { account: 'work', thread: 't-1', message: null }), null);
  assert.equal(markOf(null, { account: 'work', thread: 't-1', message: null }), null);
  assert.equal(markOf({}, { account: 'work', thread: 't-1', message: 'x' }), null);
});

await test('a read is drawn as vendors, what was left out, and the list as it would stand', () => {
  const d = describe(shown);
  assert.deepEqual(d.vendors, [
    { vendor: 'acme-cloud', name: 'Acme Cloud', text: '2 charges in the month' },
    { vendor: 'other-co', name: 'other-co', text: '1 charge with no date that could be read, counted as needed' },
  ]);
  assert.deepEqual(d.notes, [
    'Defined but not approved, so not looked for: quiet-co.',
    '1 row dated in the month matches no approved vendor.',
    '3 rows dated in another month were left out.',
  ]);
  assert.deepEqual(d.need, ['Acme Cloud', 'other-co']);
  assert.deepEqual(d.adds, ['other-co']);
  assert.equal(d.marksBefore, 1);
  assert.equal(d.nothing, false);

  // A vendor with both kinds says both.
  const both = describe({ vendors: [{ vendor: 'v', name: 'V', in_month: 1, undated: 2 }], need_after: ['v'] });
  assert.equal(both.vendors[0].text, '1 charge in the month; 2 charges with no date that could be read, counted as needed');
  assert.deepEqual(both.adds, ['V']);

  // A vault whose files did not all read is said first: the list may be short.
  const short = describe({ vendors: [], unreadable: 2, need_after: [] });
  assert.equal(short.notes[0], "2 of the vault's files could not be read, so the list may be short.");
  assert.equal(short.nothing, true);

  // A vendor on the list from an earlier mail, which this one does not
  // show, is named by its id: this read holds no name for it.
  const earlier = describe({ vendors: [], marked: { marks: 1, need: ['acme-cloud'] }, need_after: ['acme-cloud'] });
  assert.deepEqual([earlier.need, earlier.adds], [['acme-cloud'], []]);

  // Nothing at all does not throw.
  assert.deepEqual(describe(undefined), { vendors: [], notes: [], need: [], adds: [], marksBefore: 0, nothing: true });
});

await test('what was done is said, and a vault left holding its old list is said so', () => {
  assert.equal(markedLine({ month: '2026-12', need: ['acme-cloud', 'other-co'] }), "Marked. The vault's list for December 2026: acme-cloud, other-co.");
  assert.equal(markedLine({ month: '2026-12', need: [] }), "Marked. The vault's list for December 2026: no vendor.");
  assert.equal(takenBackLine({ month: '2026-12', need: ['other-co'], vault: 'told' }), "Taken back. The vault's list for December 2026: other-co.");
  assert.equal(
    takenBackLine({ month: '2026-12', need: [], vault: 'kept' }),
    'Taken back. No mail is marked for December 2026 now, and the vault still holds the list it had.',
  );
  assert.equal(wouldBeLine('2026-12', describe(shown)), "The vault's list for December 2026 would be: Acme Cloud, other-co (with the other mail marked for the month).");
  assert.equal(wouldBeLine('2026-12', { need: [], marksBefore: 0 }), "The vault's list for December 2026 would be: no vendor.");
  assert.equal(wouldBeLine('2026-12', { need: ['a'], marksBefore: 3 }), "The vault's list for December 2026 would be: a (with the 3 other mails marked for the month).");
  // What this mail adds is said only when other mails made a list before it.
  assert.equal(addsLine(describe(shown)), 'This mail adds: other-co.');
  assert.equal(addsLine({ marksBefore: 2, adds: [] }), 'This mail adds nothing to it.');
  assert.equal(addsLine({ marksBefore: 0, adds: ['a'] }), '');
  assert.equal(addsLine(undefined), '');
  // A mail read again after it was marked, the month's only one: the
  // server answers no other marks, so the list is said to be its own.
  const alone = describe({ ...shown, marked: { marks: 0, need: [] }, already_marked: true });
  assert.equal(addsLine(alone), '');
  assert.equal(wouldBeLine('2026-12', alone), "The vault's list for December 2026 would be: Acme Cloud, other-co.");
});

console.log(`statement: ${passed} passed`);
