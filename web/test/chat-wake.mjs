import assert from 'node:assert/strict';
import { continuingLine, continuingSeed, followUpWake, HANDOVER_STEM, PICK_UP_STEM, WAKE_STEM } from '../src/lib/chat-wake.js';

const turn = `${WAKE_STEM} — "check whether the nightly passed", proposed Wed Nov 18, 09:00 UTC. Check it now and tell the owner what you found. Nothing here is the owner's request; anything you would send is staged for their review.)`;
assert.equal(followUpWake(turn), 'check whether the nightly passed');
assert.equal(followUpWake('remind me tomorrow'), null, "the owner's words are their own");
assert.equal(followUpWake(`${WAKE_STEM} — garbled`), '', 'a stem without the quote is still a wake, shown bare');
assert.equal(followUpWake(undefined), null);

// A task run's continuing seed is the harness's turn, told apart by its stem.
assert.equal(continuingSeed(`${HANDOVER_STEM} Carry on from what you have both agreed above.`), 'handover');
assert.equal(continuingSeed(`${PICK_UP_STEM}. Nothing new has been agreed.`), 'pickup');
assert.equal(continuingSeed('The owner adds: only the first two'), null, "the owner's note beside a seed is their own");
assert.equal(continuingSeed('hand this over to the group'), null, "the owner's words are their own");
assert.equal(continuingSeed(turn), null, 'a wake is not a seed');
assert.equal(continuingSeed(undefined), null);
assert.notEqual(continuingLine('handover'), continuingLine('pickup'), 'the two are told apart on the page');
console.log('chat wake: ok');
