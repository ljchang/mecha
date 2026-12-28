// Behaviour checks for Tasks → Jobs' helpers (src/lib/jobs.js).
import { jobRequest, presetOf, cronOf, scheduleWords, slugFrom, validName, nextWords, atIn, proposedWords, proposedChip, OUTSIDE_WORDS, STARTERS, KINDS } from '../src/lib/jobs.js';

import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { compile } from 'svelte/compiler';
import { render } from 'svelte/server';
import { watchDecision } from '../src/lib/watch-proposal.js';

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
t('words: a step that divides the hour', scheduleWords('*/15 * * * *') === 'every 15 minutes' && scheduleWords('* * * * *') === 'every minute');
t('words: a step that divides the day', scheduleWords('0 */6 * * *') === 'every 6 hours at :00');
t('words: an uneven step is shown as written', ['*/7 * * * *', '0 */5 * * *', '*/60 * * * *', '*/15 9 * * *', '*/15 * * * 1'].every((c) => scheduleWords(c) === `cron ${c}`));
t('words: what it cannot say is shown as written', scheduleWords('0 7 1 * *') === 'cron 0 7 1 * *');

t('a slug from a description', slugFrom('Draft replies — overnight!') === 'draft-replies-overnight');
t('a slug is the first few words', slugFrom('Weekly look at what is overdue on the board') === 'weekly-look-at-what');
t('a slug of one long word is still a valid name', validName(slugFrom('x'.repeat(90))));
t('names: upper case and paths refused', !validName('Brief') && !validName('../x') && !validName(''));

t('a paused job says so before any time', nextWords({ enabled: false, next: '2026-12-04T12:00:00Z' }).startsWith('paused'));
t('a global pause hides the time even for an enabled job', nextWords({ paused: true, enabled: true, next: null }) === 'paused');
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

const source = file => readFileSync(new URL('../src/lib/' + file, import.meta.url), 'utf8');
const watch = { id: 'work-a', pending: true, armed: true, reading: '14 items',
  edit: { name: 'cart', description: 'Cart', watching: 'cart count', schedule: '0 * * * *', timezone: 'UTC',
    prompt: 'Report', tools: ['mail_search'], program: 'mail_search()' } };
const accept = watchDecision(watch, structuredClone(watch.edit), true);
t('one tap accepts the stored watch by id', accept.url === '/api/proposals/proposedjobs/work-a/accept' &&
  JSON.stringify(accept.body) === '{"read":true}');
const edited = { ...watch.edit, program: "'new'" };
const save = watchDecision(watch, edited, true);
t('an edit sends the whole definition without the sample', JSON.stringify(save.body.edit) === JSON.stringify(edited) && !JSON.stringify(save.body).includes('14 items'));
const two = { ...watch, edit: { ...watch.edit, tools: ['a', 'b'] } };
t('reticking a read is not an edit', !watchDecision(two, { ...two.edit, tools: ['b', 'a'] }, true).body.edit);
t('dropping a read is an edit', watchDecision(two, { ...two.edit, tools: ['b'] }, true).body.edit.tools.join() === 'b');
t('reject needs no reason and sends no edits', JSON.stringify(watchDecision(watch, edited, false).body) === '{"read":true,"reason":""}');
const reject = watchDecision(watch, edited, false, '  stop  ');
t('reject sends only a reason and read flag', reject.body.reason === 'stop' && !reject.body.edit);
t('both views share the card and chat fetches the proposal', ['Chat.svelte','Proposals.svelte'].every(file => source(file).includes('<WatchProposal')) &&
  source('Chat.svelte').includes("case 'proposed_jobs'") && source('Chat.svelte').includes('/api/proposals/proposedjobs/'));
registerHooks({
  load(url, context, next) {
    if (!url.endsWith('.svelte')) return next(url, context);
    const component = compile(readFileSync(new URL(url), 'utf8'), { filename: url, generate: 'server' });
    return { format: 'module', shortCircuit: true, source: component.js.code };
  },
});
const { default: JobForm } = await import('../src/lib/JobForm.svelte');
const project = { node_id: 'p1', status: 'active', name: 'Kites' };
const job = { name: 'brief', project_id: 'p1' };
const edit = (job, projects) => render(JobForm, { props: { job, projects } }).body;
const changed = jobRequest(job, { prompt: 'Count', project: 'p1' });
t('editing the prompt keeps the saved project', edit(job, [project]).includes('Kites') &&
  changed.prompt === 'Count' && !('project' in changed));
t('assigning and clearing a project send the id or an empty string',
  jobRequest(null, { project: 'p1' }).project === 'p1' && jobRequest(job, { project: '' }).project === '');
t('an archived project is not shown by name', edit(job, [{ ...project, status: 'archived' }]).includes('Project unavailable'));
t('a draft from chat cannot set a project', render(JobForm, { props: { draft: job, projects: [project] } }).body.includes('No project'));
const checkbox = job => render(JobForm, { props: { job } }).body.match(/<input[^>]+>\s*<span[^>]*>Add what is waiting on me/)?.[0];
t('a new schedule offers the list with the tick off', !!checkbox(null) && !checkbox(null).includes('checked'));
t('editing keeps the saved tick', checkbox({ name: 'baskets', list_asks: true })?.includes('checked'));
const { default: Card } = await import('../src/lib/WatchProposal.svelte');
const draw = card => render(Card, { props: { card } }).body;
const html = draw({ ...watch, reads: 'The check and job can read your mail.' });
const positions = ['conversation read outside content', 'cart count', 'every hour', 'Report', '14 items',
  '<details>', 'Show the check', 'mail_search()', '</details>', 'read your mail', 'mail_search</p>', 'Accept', 'Edit']
  .map(part => html.indexOf(part));
t('warning, review order, collapsed program and allowed reads precede the decision',
  positions.every((p, i) => p >= 0 && (!i || positions[i - 1] < p)));
const outside = draw({ ...watch, armed: false, outside: true, reading: '<script>bad</script>' });
t('outside reading is quoted separately from the authorship warning',
  !outside.includes('conversation read outside content') && outside.includes('outside content') &&
  outside.includes('&lt;script') && !outside.includes('<script>'));
t('a stale offer cannot be accepted', !draw({ ...watch, pending: false }).includes('Accept'));
t('the owner can narrow reads', source('WatchProposal.svelte').includes('bind:group={fields.tools}'));

const address = 'https://status.example.org/' + 'a'.repeat(412) + '?region=west';
const untried = { ...watch, reading: null, edit: { ...watch.edit, address } };
const page = draw(untried);
t('the whole page follows the watch before its time, with a distinct host and query warning',
  page.indexOf('cart count') < page.indexOf('https://') && page.includes('>status.example.org</b>') &&
  page.includes(address.slice(address.indexOf('/aaa'))) && page.indexOf('?region=west') < page.indexOf('every hour') &&
  page.includes('extra text after the ?'));
t('an untried page has no reading', !page.includes('What it saw') &&
  page.includes('mecha has not visited this page yet. It will when you accept'));
const both = 'This chat has read private things and outside content, so the address waits for you.';
const unknown = 'mecha cannot tell what this chat has read, so the address waits for you.';
t('a sampled watch explains why both kinds of content require a decision',
  draw({ ...untried, reading: 'open', address_hold: both }).includes(both));
t('an unknown stamp explains the hold without claiming the chat read outside content',
  draw({ ...untried, address_hold: unknown }).includes(unknown) &&
  !draw({ ...untried, address_hold: unknown }).includes('This conversation read outside content.'));
t('outside content alone does not display the two-part hold', !draw({ ...untried, reading: 'open' }).includes(both));
t('edits show and send the same normalized destination',
  watchDecision(untried, { ...untried.edit, address: 'HTTPS://EXAMPLE.org:443/a/../café?q=x' }, true).body.edit.address === 'https://example.org/caf%C3%A9?q=x');
t('accept binds the address on the card and sends an explicit change or removal',
  ['', address, address + '2'].every(a =>
    watchDecision(untried, { ...untried.edit, address: a }, true).body.edit.address === a));
const form = source('JobForm.svelte');
t('page precedes required program and changing it hides the last preview',
  form.indexOf('Web page (optional)') < form.indexOf('Check program') &&
  form.includes('sample.request.check.address') && form.includes('program.trim()') && form.includes("in page_text else"));
t('web checks explain both forms of the same response',
  form.includes('<code>page</code>') && form.includes('including HTML and links') &&
  form.includes('<code>page_text</code>') && form.includes('extracted text'));
console.log(`\n${pass} passed, ${fail} failed`);
if (fail) process.exit(1);
