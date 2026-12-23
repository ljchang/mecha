import assert from 'node:assert/strict';
import { vaultLine, vaultPage } from '../src/lib/vault.js';

const here = 'https://host.example.ts.net';
const page = `${here}:8445`;
assert.equal(vaultPage({ installed: true, page }, here), page);
for (const not of [
  undefined,
  null,
  {},
  { page: null },
  { page: 'javascript:alert(1)' },
  { page: 'http://host.example.ts.net:8445' },
  // This app's own origin is not the vault's page.
  { page: here },
]) {
  assert.equal(vaultPage(not, here), null, JSON.stringify(not));
}
assert.equal(vaultPage({ page }, page), null);

// Unknown is a dash, trouble is said, and no page is not trouble.
assert.deepEqual(vaultLine(null), { text: '—' });
assert.equal(vaultLine({ installed: true, error: 'it did not answer' }).bad, true);
assert.equal(vaultLine({ installed: true, page: null }).bad, undefined);
assert.match(vaultLine({ installed: true, page }).text, /passkey/);
console.log('vault: ok');
