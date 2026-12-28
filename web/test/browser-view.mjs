import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  browseOfCall, browsesOfRun, browsesWithoutRow, isBrowse, keyAct, modeLine, placeOn, proposingCalls, siteLine, stepLine, stepsLabel,
} from '../src/lib/browser-view.js';

const rows = [
  { id: 'b', session_id: 's-1', call_id: 'c-2' },
  { id: 'a', session_id: 's-1' },
  { id: 'x', session_id: 's-2', call_id: 'c-1' },
];
assert.deepEqual(browsesOfRun(rows, 's-1').map((r) => r.id), ['b', 'a']);
assert.equal(browseOfCall(rows, 'c-1').id, 'x');
// Unknown matches nothing, and not the browse whose call is unknown too.
assert.equal(browseOfCall(rows, undefined), undefined);
assert.deepEqual(browsesOfRun(rows, null), []);
assert.deepEqual(browsesOfRun(undefined, 's-1'), []);

// A running browse with no row is shown on its own; one with a row, one
// that ended and another chat's are not.
const going = [{ ...rows[0], running: true }, rows[1], { ...rows[2], running: true }];
assert.deepEqual(browsesWithoutRow(going, 's-1', []).map((r) => r.id), ['b']);
assert.deepEqual(browsesWithoutRow(going, 's-1', [{ kind: 'tool', name: 'browse', id: 'c-2' }]), []);
assert.deepEqual(browsesWithoutRow(going, undefined, []), []);

// A proposal waits on its own row until a browse is on record for it.
const asked = [
  { kind: 'tool', name: 'propose_browse', id: 'c-2' }, { kind: 'tool', name: 'propose_browse', id: 'c-9' },
  { kind: 'tool', name: 'propose_browse', id: 'c-8', pending: true }, { kind: 'tool', name: 'propose_browse' },
  { kind: 'tool', name: 'browse', id: 'c-7' },
];
assert.deepEqual(proposingCalls(asked, rows), ['c-9']);

// A site of the owner's has its row and no live picture: its page is the vault's.
assert.ok(isBrowse({ kind: 'tool', name: 'browse_site' }) && siteLine('acme').includes('acme'));
// What is stopped is the method, so a link that acts is said to act, here and beside Accept.
assert.match(siteLine('acme'), /as soon as it is opened/);
assert.match(readFileSync(new URL('../src/lib/Proposals.svelte', import.meta.url), 'utf8'), /as soon as it is opened/);
assert.match(readFileSync(new URL('../src/lib/BrowserView.svelte', import.meta.url), 'utf8'), /live = \$derived\([^;]*!run\.site/);
assert.ok(isBrowse({ kind: 'tool', name: 'browse' }) && isBrowse({ kind: 'tool', name: 'propose_browse' }));
assert.ok(!isBrowse({ kind: 'tool', name: 'http_fetch' }) && !isBrowse({ kind: 'you', name: 'browse' }));

assert.equal(stepLine({ action: 'type', on: 'textbox "Query"', with: 'shoes' }), 'typed into textbox "Query" “shoes”');
assert.equal(stepLine({ action: 'constructor' }), 'constructor');
assert.equal(stepLine({}), 'an unknown step');
assert.equal(stepsLabel({ steps: 1 }), '1 browser step');
assert.equal(stepsLabel({ steps: 3, failed: 1 }), '3 browser steps, 1 did not work');

// The picture is drawn at any size; a place is a fraction of it.
const rect = { left: 10, top: 20, width: 400, height: 200 };
assert.deepEqual(placeOn(rect, 110, 120), { x: 0.25, y: 0.5 });
assert.equal(placeOn(rect, 5, 120), null);
assert.equal(placeOn({ ...rect, width: 0 }, 10, 20), null);

assert.deepEqual(keyAct({ key: 'a' }), { kind: 'text', text: 'a' });
assert.deepEqual(keyAct({ key: 'Enter' }), { kind: 'key', key: 'Enter' });
for (const own of [{ key: 'Tab' }, { key: 'r', metaKey: true }, { key: 'c', ctrlKey: true }, { key: 'Shift' }, {}]) {
  assert.equal(keyAct(own), null, JSON.stringify(own));
}

// Every key and mode this page knows is one the browser's side knows.
const read = (file) => readFileSync(new URL(`../../mecha-core/src/browser/${file}`, import.meta.url), 'utf8');
const rust = read('control.rs');
const acts = read('act.rs');
for (const key of ['Enter', 'Backspace', 'Delete', 'Escape', 'PageUp', 'PageDown', 'Home', 'End', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Tab']) {
  assert.match(acts, new RegExp(`"${key}" => \\d+`), key);
}
const modes = [...rust.match(/pub enum Mode \{([\s\S]*?)\n\}/)[1].matchAll(/^\s*(\w+),/gm)].map(([, v]) => v.toLowerCase());
assert.deepEqual(modes, ['running', 'paused', 'yours']);
for (const mode of modes) assert.notEqual(modeLine(mode), modeLine(undefined));

import { heldProblem, lastPressed, passkeyProblem, passkeyAnswer, passkeyOptions } from '../src/lib/browser-view.js';
assert.equal(lastPressed([{ action: 'click', on: 'button "Save"' }, { action: 'read' }]), JSON.stringify('button "Save"'));
assert.equal(lastPressed([{ action: 'open', on: 'address' }]), '');
assert.equal(lastPressed([{ action: 'type', on: '<tag>', with: 'private' }]), '"<tag>"');
assert.match(heldProblem(408), /time ran out/);
assert.match(heldProblem(410), /site was closed/);
assert.match(passkeyProblem('AbortError'), /cancelled/);
assert.match(passkeyProblem('SecurityError', 'acme.example'), /https:\/\/acme\.example\./);
assert.equal(passkeyProblem('TypeError'), heldProblem());
const bytes = new Uint8Array([251, 255]);
assert.deepEqual(passkeyOptions({ challenge: '-_8', host: 'acme.example' }), {
  challenge: bytes, rpId: 'acme.example', userVerification: 'required',
});
assert.deepEqual(passkeyAnswer('abc', { rawId: bytes, response: {
  clientDataJSON: bytes, authenticatorData: new Uint8Array([0]), signature: new Uint8Array([1]),
} }), { challenge: 'abc', signed: { id: '-_8', client_data: '-_8', authenticator_data: 'AA', signature: 'AQ' } });
