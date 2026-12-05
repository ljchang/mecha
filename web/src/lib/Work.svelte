<script>
  // The one Tasks tab: To do · Review · Outbox (owner's ruling, 2026-12-01),
  // and Jobs (J4, 2026-12-02): what is set up to run on its own — the
  // scheduled jobs, the runs in flight, the workflows mecha is carrying.
  //
  // Before this, the board (your tasks *and* every delegated run) and the
  // review queues (Outbox, graph, front door, proposals) were two tabs, and
  // the board mixed your own to-dos with agent jobs, so neither said what to
  // do with it. Now the split is by who acts next: To do is yours, Review is
  // what mecha needs a verdict on, Outbox is what is ready to send.
  //
  // Both `#tasks/…` and `#review/…` land here and keep their meanings
  // (`work-tabs.js`), so no link anywhere had to change.
  import Tasks from './Tasks.svelte';
  import Review from './Review.svelte';
  import Outbox from './Outbox.svelte';
  import Jobs from './Jobs.svelte';
  import { features } from './features.svelte.js';
  import { isShown, refuses, opens, featureFor, VIEW_FEATURE } from './features.js';
  import { workTab, reviewChip, jobsChip, REVIEW_CHIPS, JOBS_CHIPS } from './work-tabs.js';

  let { view, sub = null, navigate = () => {} } = $props();

  const tab = $derived(workTab(view, sub));
  // With the board switched off there is no To do; Review and Outbox are
  // core and stay. A Review chip whose feature is off is not offered, unless
  // a link already opened its pane and its routes still answer (Review.svelte's
  // own rule).
  const boardOn = $derived(isShown(features.rows, VIEW_FEATURE.tasks));
  const chips = $derived(
    REVIEW_CHIPS.filter(([, route]) => {
      const [v, s] = route.split('/');
      if (v === 'tasks') return opens(features.rows, v, s);
      const feature = featureFor(features.rows, v, s);
      return !feature || isShown(features.rows, feature) || (reviewChip(view, sub) === route && !refuses(features.rows, feature));
    }),
  );
  const lit = $derived(tab === 'jobs' ? jobsChip(view, sub) : reviewChip(view, sub));
  // Running now and Workflows read the board's runs, so they open as the
  // board does even with it off (OPENS_ANYWAY); Scheduled is core.
  const jobChips = $derived(
    JOBS_CHIPS.filter(([, route]) => {
      const [v, s] = route.split('/');
      return v !== 'tasks' || opens(features.rows, v, s);
    }),
  );
</script>

<div class="work">
  <div class="worktabs" role="tablist">
    {#if boardOn}
      <button role="tab" class="wtab" class:on={tab === 'todo'} aria-selected={tab === 'todo'} onclick={() => navigate('tasks')}>To do</button>
    {/if}
    <button role="tab" class="wtab" class:on={tab === 'review'} aria-selected={tab === 'review'} onclick={() => navigate('tasks/jobs')}>Review</button>
    <button role="tab" class="wtab" class:on={tab === 'outbox'} aria-selected={tab === 'outbox'} onclick={() => navigate('review/outbox')}>Outbox</button>
    <button role="tab" class="wtab" class:on={tab === 'jobs'} aria-selected={tab === 'jobs'} onclick={() => navigate('jobs')}>Jobs</button>
  </div>

  {#if tab === 'review' || tab === 'jobs'}
    <div class="rchips">
      {#each tab === 'jobs' ? jobChips : chips as [label, route] (route)}
        <button class="rchip" class:on={lit === route} onclick={() => navigate(route)}>{label}</button>
      {/each}
    </div>
  {/if}

  <div class="body">
    {#if tab === 'outbox'}
      <Outbox />
    {:else if view === 'jobs'}
      <div class="jobspage"><Jobs {sub} {navigate} /></div>
    {:else if tab === 'review' && view === 'review'}
      <Review initial={sub} {navigate} />
    {:else}
      <!-- One instantiation site, so To do ↔ Review is a prop change, never
           a remount: a remount dropped typed answers and leaked the board's
           run-watching poll loop (found in review of #934). -->
      <Tasks initial={sub} scope={tab === 'review' ? 'jobs' : 'todo'} {navigate} />
    {/if}
  </div>
</div>

<style>
  .work { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .worktabs { display: flex; gap: 4px; padding: 14px var(--gutter-gear) 0 var(--gutter); border-bottom: 1px solid var(--accent-900); }
  .wtab { font: inherit; font-size: 15px; font-weight: 500; color: var(--text-muted); background: none; border: none; border-bottom: 2px solid transparent; padding: 8px 14px 10px; cursor: pointer; }
  .wtab.on { color: var(--text); border-bottom-color: var(--accent-500); }
  .rchips { display: flex; gap: 6px; flex-wrap: wrap; padding: 12px var(--gutter-gear) 0 var(--gutter); }
  .rchip { font: inherit; font-size: 13px; color: var(--text-muted); background: none; border: 1px solid var(--accent-900); border-radius: 999px; padding: 5px 12px; cursor: pointer; }
  .rchip.on { color: var(--text); border-color: var(--accent-500); background: var(--accent-900); }
  .body { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .jobspage { flex: 1; min-height: 0; overflow-y: auto; padding: 14px var(--gutter-gear) 40px var(--gutter); }
</style>
