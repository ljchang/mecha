// Behaviour checks for the recipient field's logic (src/lib/recipients.js).
//
// `npm test` in web/. What is worth pinning: a pick replaces only the piece
// being typed, the field never gains a display name (the Outlook path splits
// on commas and sends each piece as an address), and an address already in
// the field is not offered again.
import { tokenAt, wantsLookup, addressesIn, pick, freshSuggestions, recipientLine, addressList } from '../src/lib/recipients.js';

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

// ---- the token at the caret ----
t('one token is the whole field', tokenAt('nad').text === 'nad');
t('the last token after a comma', tokenAt('a@x.org, nad').text === 'nad');
const mid = 'a@x.org, nad, c@y.org';
t('a token in the middle, by caret', tokenAt(mid, mid.indexOf('nad') + 2).text === 'nad');
t('a caret past the end is clamped', tokenAt('ab', 99).text === 'ab');
t('an empty field has an empty token', tokenAt('').text === '');

// ---- when to ask ----
t('one character does not ask', !wantsLookup('n'));
t('two characters ask', wantsLookup('na'));
t('a pasted paragraph does not ask', !wantsLookup('x'.repeat(200)));

// ---- picking ----
{
  const r = pick('nad', 3, 'nadia@example.edu');
  t('a pick replaces the token and leaves room for the next', r.value === 'nadia@example.edu, ' && r.caret === r.value.length);
}
{
  const r = pick('a@x.org, nad', 12, 'nadia@example.edu');
  t('a pick keeps the earlier addresses', r.value === 'a@x.org, nadia@example.edu, ');
}
{
  const v = 'a@x.org, nad, c@y.org';
  const r = pick(v, v.indexOf('nad') + 3, 'nadia@example.edu');
  t('a pick in the middle keeps what follows', r.value === 'a@x.org, nadia@example.edu, c@y.org');
  t('the caret lands after the picked address', r.value.slice(0, r.caret) === 'a@x.org, nadia@example.edu, ');
}
t('a pick never writes a display name', !pick('nad', 3, 'nadia@example.edu').value.includes('<'));

// ---- suggestions ----
{
  const rows = [
    { name: 'Nadia Petrova', email: 'nadia@example.edu' },
    { name: 'Nadia Petrova', email: 'NADIA@example.edu' },
    { name: 'Nate Ruiz', email: 'nate@example.org' },
  ];
  const got = freshSuggestions(rows, 'nate@example.org, na');
  t('an address already in the field is not offered', got.length === 1 && got[0].email === 'nadia@example.edu');
  t('the same address twice is offered once', freshSuggestions(rows, '').length === 2);
  t('a non-array answer is no suggestions', freshSuggestions({ error: 'x' }, '').length === 0);
}
t('addressesIn lowercases and skips the partial token', addressesIn('A@X.org, nad').size === 1 && addressesIn('A@X.org, nad').has('a@x.org'));

// ---- the list on the wire ----
t('a pick\'s trailing separator never reaches the wire', addressList(pick('nad', 3, 'nadia@example.edu').value) === 'nadia@example.edu');
t('empty pieces and stray spaces go', addressList(' a@x.org ,, b@y.org , ') === 'a@x.org, b@y.org');
t('nothing is nothing', addressList('  , ') === '');

// ---- the write prompt's recipient line ----
{
  const names = new Map([['nadia@example.edu', 'Nadia Petrova']]);
  t('a picked address carries its name', recipientLine('nadia@example.edu, b@x.org', names) === 'Nadia Petrova <nadia@example.edu>, b@x.org');
  t('no names, bare addresses', recipientLine('b@x.org', new Map()) === 'b@x.org');
}

console.log(`\n${pass} passed, ${fail} failed`);
if (fail) process.exit(1);
