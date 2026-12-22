<script>
  // The one Tasks tab: To do · Review (owner's ruling, 2026-12-01).
  //
  // Before this, the board (your tasks *and* every delegated run) and the
  // review queues (Outbox, graph, front door, proposals) were two tabs, and
  // the board mixed your own to-dos with agent jobs, so neither said what to
  // do with it. Review holds results and requests for your attention.
  // Drafts moved to Mail (D4, 2026-12-14). A third sub-tab, Jobs (J4,
  // 2026-12-02), held the schedules, the runs in flight and the workflows
  // until 2026-12-21: Autopilot shows all three, and their old hashes land
  // there (`movedRoute`).
  //
  // Both `#tasks/…` and `#review/…` land here and keep their meanings
  // (`work-tabs.js`), except the old outbox address, redirected in App.
  import Tasks from './Tasks.svelte';
  import Review from './Review.svelte';
  import { features } from './features.svelte.js';
  import { isShown, refuses, opens, featureFor, VIEW_FEATURE } from './features.js';
  import { workTab, reviewChip, REVIEW_CHIPS } from './work-tabs.js';

  let { view, sub = null, navigate = () => {} } = $props();

  const tab = $derived(workTab(view, sub));
  // With the board switched off there is no To do; Review stays. A Review
  // chip whose feature is off is not offered, unless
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
  const lit = $derived(reviewChip(view, sub));
</script>

<div class="work">
  <div class="worktabs" role="tablist">
    {#if boardOn}
      <button role="tab" class="wtab" class:on={tab === 'todo'} aria-selected={tab === 'todo'} onclick={() => navigate('tasks')}>To do</button>
    {/if}
    <button role="tab" class="wtab" class:on={tab === 'review'} aria-selected={tab === 'review'} onclick={() => navigate('tasks/jobs')}>Review</button>
  </div>

  {#if tab === 'review'}
    <div class="rchips">
      {#each chips as [label, route] (route)}
        <button class="rchip" class:on={lit === route} onclick={() => navigate(route)}>{label}</button>
      {/each}
    </div>
  {/if}

  <div class="body">
    {#if tab === 'review' && view === 'review' && lit !== 'tasks/jobs'}
      <Review initial={sub} {navigate} />
    {:else}
      <!-- One instantiation site, so To do ↔ Review is a prop change, never
           a remount: a remount dropped typed answers and leaked the board's
           run-watching poll loop (found in review of #934). -->
      <Tasks initial={tab === 'review' ? 'jobs' : sub} scope={tab === 'review' ? 'jobs' : 'todo'} {navigate} />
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
</style>
