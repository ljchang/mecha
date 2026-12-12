// What the in-page viewer shows of a file, and at what size a page is painted.
import assert from 'node:assert/strict';
import { viewKind, pageScale, MAX_PAGES } from '../src/lib/file-view.js';

let passed = 0;
const test = (name, fn) => {
  fn();
  passed++;
};

test('a picture, a PDF and text are shown; anything else is a download', () => {
  for (const name of ['a.png', 'B.JPG', 'c.jpeg', 'd.gif', 'e.webp', 'attachments/x.y.png']) assert.equal(viewKind(name), 'image', name);
  for (const name of ['r.pdf', 'Receipt.PDF']) assert.equal(viewKind(name), 'pdf', name);
  for (const name of ['n.txt', 't.csv', 't.tsv', 'r.md', 'o.log', 'd.json']) assert.equal(viewKind(name), 'text', name);
  // Markup and anything a browser would run or lay out is never shown.
  for (const name of ['p.svg', 'p.html', 'p.htm', 'p.xml', 's.js', 'm.eml', 'w.docx', 's.xlsx', 'z.zip', 'pdf', 'x.pdf.exe', '', null, undefined, 7]) {
    assert.equal(viewKind(name), null, String(name));
  }
});

test('a page is painted to fit the column at the screen density', () => {
  // US Letter at 72 dpi into an 800 px column on a 2x screen.
  assert.equal(pageScale(612, 792, 800, 2), (800 / 612) * 2);
  assert.equal(pageScale(612, 792, 800, undefined), 800 / 612);
  // Density is held between 1 and 3.
  assert.equal(pageScale(612, 792, 612, 9), 3);
  assert.equal(pageScale(612, 792, 612, 0.5), 1);
});

test('a huge page is scaled down to a canvas a phone can hold', () => {
  const scale = pageScale(5000, 5000, 5000, 3);
  assert.ok(5000 * 5000 * scale * scale <= 12_000_000 + 1, String(scale));
  for (const bad of [[0, 792, 800, 2], [612, NaN, 800, 2], [612, 792, 0, 2]]) assert.equal(pageScale(...bad), 1);
});

test('the page limit is a positive number', () => assert.ok(MAX_PAGES > 0));

console.log(`file-view: ${passed} passed`);
