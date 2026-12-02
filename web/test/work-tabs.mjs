// Behaviour checks for the merged Tasks tab's routing (src/lib/work-tabs.js).
//
// `npm test` in web/. What is worth pinning: every link that existed before
// the merge still lands somewhere sensible, because none of them changed.
import fs from 'node:fs';
import { workTab, reviewChip, REVIEW_CHIPS, REVIEW_PANES, PROPOSAL_STORES, REVIEW_TASK_SUBS } from '../src/lib/work-tabs.js';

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
t('workflows and background are Review', workTab('tasks', 'workflows') === 'review' && workTab('tasks', 'background') === 'review');
t('#review/outbox is Outbox', workTab('review', 'outbox') === 'outbox');
t('a bare #review is Outbox, its old default', workTab('review', null) === 'outbox');
t('an unknown review pane is the Outbox it renders', workTab('review', 'xyz') === 'outbox');
t('every other review pane is Review', ['graph', 'frontdoor', 'harness', 'rules', 'entities', 'followups'].every((s) => workTab('review', s) === 'review'));
t('a proposal store lights Proposals', reviewChip('review', 'rules') === 'review/harness' && reviewChip('review', 'followups') === 'review/harness');
t('workflows lights Running now', reviewChip('tasks', 'workflows') === 'tasks/background');
t('each chip lights itself', REVIEW_CHIPS.every(([, route]) => reviewChip(...route.split('/')) === route));
t('every chip route lands on Review', REVIEW_CHIPS.every(([, route]) => workTab(...route.split('/')) === 'review'));

// One list of Review's panes, read off Review.svelte so the two cannot drift.
{
  const src = fs.readFileSync(new URL('../src/lib/Review.svelte', import.meta.url), 'utf8');
  const panes = JSON.parse(src.match(/const panes = (\[[^\]]*\]);/)[1].replace(/'/g, '"'));
  t('REVIEW_PANES is Review.svelte\'s panes minus the outbox', JSON.stringify(panes.filter((p) => p !== 'outbox')) === JSON.stringify(REVIEW_PANES));
  const own = JSON.parse(src.match(/const ownPanes = (\[[^\]]*\]);/)[1].replace(/'/g, '"'));
  t('PROPOSAL_STORES is Review.svelte\'s proposal stores', JSON.stringify(panes.filter((p) => !own.includes(p))) === JSON.stringify(PROPOSAL_STORES));
}

{
  const board = fs.readFileSync(new URL('../src/lib/Tasks.svelte', import.meta.url), 'utf8');
  const subs = ['JOBS', 'WORKFLOWS', 'BACKGROUND'].map((c) => board.match(new RegExp(`const ${c} = '(\\w+)'`))[1]);
  t('REVIEW_TASK_SUBS is Tasks.svelte\'s own Review views', JSON.stringify(subs.sort()) === JSON.stringify([...REVIEW_TASK_SUBS].sort()));
}

console.log(`\n${pass} passed, ${fail} failed`);
if (fail) process.exit(1);
