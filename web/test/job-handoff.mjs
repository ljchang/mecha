// Behaviour checks for the hand-off buttons' helpers (src/lib/job-handoff.js).
import { offerJobDraft, takeJobDraft, jobDraftFrom, scheduleRequests, scheduleOffered, handedLine, notRunningLine, offerBoardNote, takeBoardNote, handoverOutcome } from '../src/lib/job-handoff.js';
import { WAKE_STEM } from '../src/lib/chat-wake.js';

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

const user = (text, extra = {}) => ({ kind: 'user', text, ...extra });
const said = (text) => ({ kind: 'assistant', text });
const tool = () => ({ kind: 'tool', name: 'kg_search' });
const same = (map, pairs) => map.size === pairs.length && pairs.every(([i, text]) => map.get(i) === text);

// One offer per turn, on its last reply, carrying the request that opened it.
{
  const entries = [user('what is on tomorrow?'), said('Looking.'), tool(), said('Two meetings.'), user('and Friday?'), said('Nothing.')];
  t('a turn offers once, on its last reply', same(scheduleRequests(entries), [[3, 'what is on tomorrow?'], [5, 'and Friday?']]));
}
// A run in flight has no last reply yet; earlier turns still offer.
{
  const entries = [user('one'), said('first'), user('two'), said('so far')];
  t('the turn still running offers nothing', same(scheduleRequests(entries, true), [[1, 'one']]));
  t('and offers once it has ended', same(scheduleRequests(entries, false), [[1, 'one'], [3, 'two']]));
}
// A line typed at the run steers it; the request is what opened the turn.
{
  const entries = [user('summarise the thread'), said('Reading.'), user('shorter', { queued: true, delivery: 'delivered' }), said('Done, briefly.')];
  t('a steer is not the request', same(scheduleRequests(entries), [[3, 'summarise the thread']]));
  t('a request that attached a file offers nothing: it is this chat\'s work', same(scheduleRequests([
    { kind: 'user', text: 'here are some invoices\n\nAttached file at inbox/a.pdf' },
    { kind: 'assistant', text: 'read them' },
    { kind: 'user', text: 'what is on tomorrow?' },
    { kind: 'assistant', text: 'nothing' },
  ]), [[3, 'what is on tomorrow?']]));
}
// The same steer as a reload reads it: the server marks it `steered`, and
// the page-local `queued` is gone (review of #940).
{
  const entries = [user('summarise the thread'), said('Reading.'), tool(), user('shorter', { steered: true }), said('Done, briefly.')];
  t('a steer read back from the transcript is not the request', same(scheduleRequests(entries), [[4, 'summarise the thread']]));
}
// A message still waiting for its own turn opens no turn either.
{
  const entries = [user('first'), said('answer'), user('next', { queued: true, delivery: 'queued' })];
  t('a waiting message does not close or open a turn', same(scheduleRequests(entries), [[1, 'first']]));
}
// The harness's own turn is never a request to schedule.
{
  const wake = `${WAKE_STEM} — "check the reply", proposed 2 days ago)`;
  const entries = [user(wake), said('No reply yet.'), user('thanks'), said('Any time.')];
  t('a follow-up wake offers nothing', same(scheduleRequests(entries), [[3, 'thanks']]));
}
// Nor is any turn the record marks as the harness's, whatever it says.
{
  const entries = [user('Here is a task from the board to talk through.', { harness: true }), said('Understood.'), user('thanks'), said('Any time.')];
  t('a harness-marked turn offers nothing', same(scheduleRequests(entries), [[3, 'thanks']]));
}
// A picture's stand-in is not part of the request, and is not a request.
{
  const entries = [user('what is in this?\n[image]\n[image]'), said('A receipt.'), user('[image]'), said('Another.')];
  t('a picture\'s stand-in is left out of the request', same(scheduleRequests(entries), [[1, 'what is in this?']]));
  t('the words "[image]" inside a sentence are the owner\'s', same(scheduleRequests([user('rename [image] to photo'), said('Done.')]), [[1, 'rename [image] to photo']]));
}
// Nothing asked, nothing to schedule; a reply with no words is not a reply.
{
  t('a reply before any request offers nothing', scheduleRequests([said('hello')]).size === 0);
  t('an empty request offers nothing', scheduleRequests([user('   '), said('?')]).size === 0);
  t('a wordless reply is skipped for the one before it', same(scheduleRequests([user('q'), said('a'), said('  ')]), [[1, 'q']]));
  t('no entries is an empty map', scheduleRequests(null).size === 0 && scheduleRequests([]).size === 0);
}

// Which chats offer it at all.
{
  t('an ordinary chat offers Schedule', scheduleOffered({}) === true && scheduleOffered() === true);
  t('an incognito chat does not', scheduleOffered({ incognito: true }) === false);
  t('a memory session does not', scheduleOffered({ memory: true }) === false);
  t('a task conversation opened from its card does not', scheduleOffered({ task: { id: 't1' } }) === false);
  t('nor one resumed without its record', scheduleOffered({ task: null, taskChat: true }) === false);
}

// The draft: the words as asked, and their first line as the description.
{
  const d = jobDraftFrom('  Check the calendar for tomorrow\nand list anything before 9.  ');
  t('the prompt is the request, trimmed', d.prompt === 'Check the calendar for tomorrow\nand list anything before 9.');
  t('the description is its first line', d.description === 'Check the calendar for tomorrow');
  const long = jobDraftFrom('word '.repeat(40));
  t('a long first line is clipped, visibly', long.description.length <= 80 && long.description.endsWith('…'));
  t('a leading blank line is skipped', jobDraftFrom('\n\n  hello').description === 'hello');
  t('nothing in, nothing out', jobDraftFrom(null).prompt === '' && jobDraftFrom(null).description === '');
}

// The held draft is handed over once.
{
  t('nothing held is null', takeJobDraft() === null);
  offerJobDraft({ prompt: 'p', description: 'd' });
  const first = takeJobDraft();
  t('the draft is handed to the next opening', first?.prompt === 'p' && first?.description === 'd');
  t('and not to the one after', takeJobDraft() === null);
}

// What the board says once the card has left the view.
{
  t('a started run is named', handedLine('Book the room', { started: true }) === '“Book the room” is running in the background.');
  t('an older server that says only ok reads as started', handedLine('Book the room', { ok: true }) === '“Book the room” is running in the background.');
  t('still starting keeps the server\'s words', handedLine('Book the room', { started: false, note: 'still starting — look in Running now' }) === '“Book the room”: still starting — look in Running now');
  t('a nameless task still gets a line', handedLine('', { started: true }) === 'It is running in the background.');
}

// A refusal claims only what is known.
t('a refusal says not running, with the reason', notRunningLine('the model is busy') === 'Not running — the model is busy');

// The line the chat leaves for the board is handed over once.
{
  t('no line left is null', takeBoardNote() === null);
  offerBoardNote({ text: 'x', warn: true });
  t('the line arrives with the navigation', takeBoardNote()?.text === 'x');
  t('and only once', takeBoardNote() === null);
}

// What a hand-over's answer means for the page that asked.
{
  const busy = handoverOutcome('Book the room', false, 'it is working right now — let it finish\n');
  t('a refused release stays, with its reason', busy.stay === 'it is working right now — let it finish' && !busy.go);
  const gone = handoverOutcome('Book the room', false, JSON.stringify({ released: true, error: 'the model is busy with 1 background run(s)' }));
  t('a run refused after the release leaves for the board', gone.go === 'tasks' && !gone.stay);
  t('and carries the reason there, as a warning', gone.note.warn === true && gone.note.text === '“Book the room” was not handed over — the model is busy with 1 background run(s). Its conversation is on its card.');
  t('a reason that ends its own sentence is not given a second full stop', handoverOutcome('x', false, JSON.stringify({ released: true, error: 'try again when one ends.' })).note.text === '“x” was not handed over — try again when one ends. Its conversation is on its card.');
  t('nor is one that ends on a question', handoverOutcome('x', false, JSON.stringify({ released: true, error: 'is the outbox set up?' })).note.text === '“x” was not handed over — is the outbox set up? Its conversation is on its card.');
  const ok = handoverOutcome('Book the room', true, JSON.stringify({ ok: true, started: true, note: 'handed over' }));
  t('a started hand-over goes to the board with nothing to add', ok.go === 'tasks' && ok.note === null);
  const slow = handoverOutcome('Book the room', true, JSON.stringify({ ok: true, started: false, note: 'still starting — look in Autopilot' }));
  t('a still-starting hand-over goes to the board with the server\'s words', slow.go === 'tasks' && slow.note.go === 'autopilot' && slow.note.warn === false && slow.note.text.includes('still starting — look in Autopilot'));
  t('an older bare acknowledgement reads as started', handoverOutcome('x', true, '').go === 'tasks');
  t('an empty refusal still says something', handoverOutcome('x', false, '').stay.length > 0);
}

console.log(`\n${pass} passed, ${fail} failed`);
process.exit(fail ? 1 : 0);
