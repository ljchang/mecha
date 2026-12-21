// Behaviour checks for the merged Tasks tab's routing (src/lib/work-tabs.js).
//
// `npm test` in web/. What is worth pinning: every link that existed before
// the merge still lands somewhere sensible, including the old default.
import fs from 'node:fs';
import { workTab, reviewChip, jobsChip, REVIEW_CHIPS, JOBS_CHIPS, REVIEW_PANES, PROPOSAL_STORES, REVIEW_TASK_SUBS, JOBS_TASK_SUBS } from '../src/lib/work-tabs.js';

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

t('#tasks is To do', workTab('tasks', null) === 'todo');
t('the board views are To do', ['actionable', 'scheduled', 'waiting', 'done'].every((s) => workTab('tasks', s) === 'todo'));
t('#tasks/jobs is Review', workTab('tasks', 'jobs') === 'review');
t('workflows and background are Jobs, their old hashes kept', workTab('tasks', 'workflows') === 'jobs' && workTab('tasks', 'background') === 'jobs');
t('#jobs and #jobs/new are Jobs', workTab('jobs', null) === 'jobs' && workTab('jobs', 'new') === 'jobs');
for (const sub of [null, 'xyz', 'workflows']) {
  t(`#review${sub ? '/' + sub : ''} opens Review and lights Results`,
    workTab('review', sub) === 'review' && reviewChip('review', sub) === REVIEW_CHIPS[0][1]);
}
const work = fs.readFileSync(new URL('../src/lib/Work.svelte', import.meta.url), 'utf8');
t('Drafts has left the Tasks tab', !work.includes('<Outbox') && !REVIEW_PANES.includes('outbox') && !REVIEW_CHIPS.some(([, path]) => path === 'review/outbox'));
t('every other review pane is Review', ['graph', 'frontdoor', 'rules', 'entities', 'followups', 'proposedjobs', 'browses'].every((s) => workTab('review', s) === 'review'));
t('a proposal store lights Proposals', reviewChip('review', 'rules') === 'review/rules' && reviewChip('review', 'entities') === 'review/rules' && reviewChip('review', 'followups') === 'review/rules' && reviewChip('review', 'proposedjobs') === 'review/rules');
t('each Jobs chip lights itself', JOBS_CHIPS.every(([, route]) => jobsChip(...route.split('/')) === route));
t('every Jobs chip route lands on Jobs', JOBS_CHIPS.every(([, route]) => workTab(...route.split('/')) === 'jobs'));
t('#jobs/new lights Scheduled', jobsChip('jobs', 'new') === 'jobs');
t('each chip lights itself', REVIEW_CHIPS.every(([, route]) => reviewChip(...route.split('/')) === route));
t('every chip route lands on Review', REVIEW_CHIPS.every(([, route]) => workTab(...route.split('/')) === 'review'));

// One list of Review's panes, read off Review.svelte so the two cannot drift.
{
  const src = fs.readFileSync(new URL('../src/lib/Review.svelte', import.meta.url), 'utf8');
  const panes = JSON.parse(src.match(/const panes = (\[[^\]]*\]);/)[1].replace(/'/g, '"'));
  t('REVIEW_PANES is Review.svelte\'s panes', JSON.stringify(panes) === JSON.stringify(REVIEW_PANES));
  const own = JSON.parse(src.match(/const ownPanes = (\[[^\]]*\]);/)[1].replace(/'/g, '"'));
  t('PROPOSAL_STORES is Review.svelte\'s proposal stores', JSON.stringify(panes.filter((p) => !own.includes(p))) === JSON.stringify(PROPOSAL_STORES));
}

{
  const board = fs.readFileSync(new URL('../src/lib/Tasks.svelte', import.meta.url), 'utf8');
  const sub = (c) => board.match(new RegExp(`const ${c} = '(\\w+)'`))[1];
  t('REVIEW_TASK_SUBS is Tasks.svelte\'s own Review view', JSON.stringify([sub('JOBS')]) === JSON.stringify(REVIEW_TASK_SUBS));
  t('JOBS_TASK_SUBS is Tasks.svelte\'s own views', JSON.stringify([sub('WORKFLOWS'), sub('BACKGROUND')].sort()) === JSON.stringify([...JOBS_TASK_SUBS].sort()));
}

console.log(`\n${pass} passed, ${fail} failed`);
if (fail) process.exit(1);
