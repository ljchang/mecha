// Behaviour checks for the shared triage keymap (src/lib/keymap.js).
//
// `npm test` in web/. What is worth pinning: the letters mean the same verb
// everywhere, a modifier makes a key someone else's, and a held acting key
// never repeats — a held `a` once sent every draft in the Outbox.
import { VERBS, verbOf, ACTS, isHeldRepeat, KEY_HELP } from '../src/lib/keymap.js';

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

t('Enter is the primary verb', verbOf({ key: 'Enter' }) === 'primary');
t('a is done, not send', verbOf({ key: 'a' }) === 'done');
t('Delete and Backspace both remove', verbOf({ key: 'Delete' }) === 'remove' && verbOf({ key: 'Backspace' }) === 'remove');
t('e is edit', verbOf({ key: 'e' }) === 'edit');
t('z is undo', verbOf({ key: 'z' }) === 'undo');
t('j/k and arrows move', verbOf({ key: 'j' }) === 'next' && verbOf({ key: 'ArrowUp' }) === 'prev');
t('⇧A is not a (select-all on the desk)', verbOf({ key: 'A', shiftKey: true }) === null);
t('⌘A, Ctrl-E and Alt-a are not verbs', [{ key: 'a', metaKey: true }, { key: 'e', ctrlKey: true }, { key: 'a', altKey: true }].every((e) => verbOf(e) === null));
t('an unbound key is no verb', verbOf({ key: 'q' }) === null && verbOf({ key: 'toString' }) === null);
t('a held a, Enter or Delete is swallowed', ['a', 'Enter', 'Delete', 'e'].every((key) => isHeldRepeat({ key, repeat: true })));
t('a held j still scrolls', !isHeldRepeat({ key: 'j', repeat: true }));
t('a first press is not a repeat', !isHeldRepeat({ key: 'Enter', repeat: false }));
t('undo is not an acting verb', !ACTS.has('undo'));
t('every help row names a verb the table has', KEY_HELP.every(([, v]) => Object.values(VERBS).includes(v)));
t('no letter means two verbs', Object.keys(VERBS).length === new Set(Object.keys(VERBS)).size);

console.log(`\n${pass} passed, ${fail} failed`);
if (fail) process.exit(1);
