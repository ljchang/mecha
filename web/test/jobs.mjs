// Behaviour checks for Tasks → Jobs' helpers (src/lib/jobs.js).
import { verdictStatus } from '../src/lib/results.js';
import { presetOf, cronOf, scheduleWords, slugFrom, validName, readoutLine, nextWords, atIn, proposedWords, proposedChip, OUTSIDE_WORDS, STARTERS, KINDS } from '../src/lib/jobs.js';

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

// Every shape round-trips: a schedule read into the form and saved back
// untouched must be the line it was.
for (const line of ['0 7 * * *', '30 6 * * 1-5', '0 15 * * 5', '15 * * * *', '0 7 1 * *', '*/10 * * * *', '@daily', '0 7 * * 1,3']) {
  t(`"${line}" round-trips through the form`, cronOf(presetOf(line)) === line);
}
t('a daily line is the daily shape', presetOf('0 7 * * *').kind === 'daily' && presetOf('0 7 * * *').time === '07:00');
t('weekdays', presetOf('30 6 * * 1-5').kind === 'weekdays');
t('a single weekday is weekly on that day', presetOf('0 15 * * 5').kind === 'weekly' && presetOf('0 15 * * 5').day === 5);
t('hourly', presetOf('15 * * * *').kind === 'hourly' && presetOf('15 * * * *').minute === 15);
t('a day-of-month line is custom, never flattened to daily', presetOf('0 7 1 * *').kind === 'custom');
t('a list of days is custom', presetOf('0 7 * * 1,3').kind === 'custom');
t('an out-of-range hour is custom', presetOf('0 24 * * *').kind === 'custom');
t('an incomplete time is no line', cronOf({ kind: 'daily', time: '7' }) === null);
t('an empty custom line is no line', cronOf({ kind: 'custom', cron: '  ' }) === null);
t('a cleared minute is no line, never :00', cronOf({ kind: 'hourly', minute: null }) === null && cronOf({ kind: 'hourly', minute: '' }) === null);
t('every kind has a label', KINDS.every(([k, l]) => k && l));

t('words: daily', scheduleWords('0 7 * * *') === 'every day at 07:00');
t('words: weekly', scheduleWords('0 15 * * 5') === 'Fridays at 15:00');
t('words: hourly', scheduleWords('5 * * * *') === 'every hour at :05');
t('words: what it cannot say is shown as written', scheduleWords('0 7 1 * *') === 'cron 0 7 1 * *');

t('a slug from a description', slugFrom('Draft replies — overnight!') === 'draft-replies-overnight');
t('a slug is the first few words', slugFrom('Weekly look at what is overdue on the board') === 'weekly-look-at-what');
t('a slug of one long word is still a valid name', validName(slugFrom('x'.repeat(90))));
t('names: upper case and paths refused', !validName('Brief') && !validName('../x') && !validName(''));

t('no runs is no readout line', readoutLine({ useful: 0, not_useful: 0, dismissed: 0, superseded: 0, unknown: 0, unjudged: 0 }, 30) === null);
t(
  'the readout says each count and the total',
  readoutLine({ useful: 3, not_useful: 1, dismissed: 0, superseded: 4, unknown: 0, unjudged: 1 }, 30) ===
    'last 30 days, 9 runs: 3 useful · 1 not useful · 4 set aside unread · 1 not judged',
);
const historical = ['dismissed', 'superseded', 'unknown', null].map(verdictStatus);
t('the card and the schedule keep historical words separate from missing verdicts',
  historical.join(', ') === 'dismissed, set aside unread, judged by a newer version, not judged' &&
  readoutLine({ dismissed: 1, superseded: 2, unknown: 3, unjudged: 4 }, 30) ===
    'last 30 days, 10 runs: ' + historical.map((label, i) => `${i + 1} ${label}`).join(' · '));
t('a paused job says so before any time', nextWords({ enabled: false, next: '2026-12-04T12:00:00Z' }).startsWith('paused'));
t('a job with no next run says it never runs', nextWords({ enabled: true, next: null }) === 'this schedule never runs');
t('a time is read in the job’s zone', atIn('2026-12-04T12:00:00Z', 'America/New_York') === 'Fri 4 Dec 07:00');
t('a bad zone still says a time', atIn('2026-12-04T12:00:00Z', 'Nowhere/Here').includes('UTC'));
t('a job the owner wrote has no proposed chip', proposedWords(null) === null && proposedWords(undefined) === null);
t('an auto-accepted job says nobody tapped accept', /accepted automatically/.test(proposedWords('auto')));
t('an accepted job says who accepted', /accepted by you/.test(proposedWords('owner')));
t('an unknown acceptance is said, not guessed', /not recorded/.test(proposedWords('unknown')) && /not recorded/.test(proposedWords('a_later_rule')));
t('every proposed chip says whose words the prompt was', ['auto', 'owner', 'unknown'].every((b) => /conversation's words/.test(proposedWords(b))));
t('a prompt nobody read says what every run pays for it', proposedWords('auto', true).endsWith(OUTSIDE_WORDS) && /cannot send to an address a model chooses/.test(OUTSIDE_WORDS));
t('a job without the mark says nothing of outside content', !/outside content/.test(proposedWords('auto')) && !/outside content/.test(proposedWords('auto', false)));
t('the chip names the mark', proposedChip('auto', true) === 'proposed · auto · read outside content' && proposedChip('auto') === 'proposed · auto' && proposedChip('owner') === 'proposed' && proposedChip(null, true) === null);
t('every starter is complete and valid', STARTERS.every((s) => validName(s.name) && cronOf(s.preset) && s.prompt.length > 40));

console.log(`\n${pass} passed, ${fail} failed`);
if (fail) process.exit(1);
