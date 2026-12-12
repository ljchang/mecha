// node test/start-mode.mjs
import assert from 'node:assert/strict';
import { START_MODES, startModeLine } from '../src/lib/start-mode.js';

let n = 0;
function test(name, fn) {
  fn();
  n += 1;
  console.log(`ok   ${name}`);
}

test('the choices are the chip\'s three modes, narrowest first', () => {
  assert.deepEqual(START_MODES.map((m) => m.mode), ['read_only', 'ask', 'allow']);
});

test('the index line names the choice', () => {
  assert.equal(startModeLine({ new_chat_mode: 'ask', error: null }), 'a new chat starts in ask');
  assert.equal(startModeLine({ new_chat_mode: 'read_only', error: null }), 'a new chat starts in read-only');
});

test('unknown is a dash, and unreadable says what it means', () => {
  assert.equal(startModeLine(null), '—');
  assert.equal(startModeLine({ new_chat_mode: null, error: 'new-chat.mode holds "plan"' }), 'unreadable, so a new chat starts read-only');
  assert.equal(startModeLine({ new_chat_mode: 'plan', error: null }), '—');
});

console.log(`${n} passed`);
