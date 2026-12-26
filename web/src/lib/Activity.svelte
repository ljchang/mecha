<script>
  import { tick, untrack, onDestroy } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import { apiFetch as fetch } from './api.js';
  import { runVerb, verbOf, HOLD_MS } from './keymap.js';
  import { activityView, dayOf, bellTargetTracker, scheduleNames, pruneOpenRows, finishedTitle } from './autopilot.js';
  import { openChatHref } from './background.js';
  import { resultIndex } from './results.js';
  import { browsesOfRun } from './browser-view.js';
  import { runActions } from './run-actions.js';
  import RunCard from './RunCard.svelte';

  let { active, ready, route, runs, tasks, now, navigate, markRead, reload, notices } = $props();
  let page;
  let outcome = $state('All');
  let schedule = $state('');
  let query = $state('');
  // By day: showing more of one day must not unfold the others.
  const expanded = new SvelteSet();
  const rows = $derived([...runs.checks, ...runs.running, ...runs.waits, ...runs.finished]);
  const names = $derived(scheduleNames(rows));
  const feed = $derived(activityView(runs, { outcome, schedule, query, expanded }, now));
  const openRows = new SvelteSet();
  const fallback = $derived(openChatHref(notices?.items?.find(n => n.id === route.target)));

  $effect(() => {
    if (!active || !ready || runs.gaps.length) return;
    const all = rows;
    untrack(() => pruneOpenRows(openRows, all));
  });
  function clearFilters() {
    outcome = 'All';
    schedule = query = '';
  }

  // The browses behind the runs. A read that fails keeps the last: a card
  // without its browser says nothing untrue, and the next poll asks again.
  let browses = $state([]);
  async function readBrowses() {
    try {
      const res = await fetch('/api/browser-runs');
      if (res.ok) browses = (await res.json()).rows ?? [];
    } catch { /* the next poll */ }
  }
  // A browse is over in a minute or two, so a run under way is followed more
  // closely than the feed.
  const browsing = $derived(runs.running.length > 0 || browses.some((b) => b.running));
  $effect(() => {
    if (!browsing || !active) return;
    const timer = setInterval(() => {
      if (document.visibilityState === 'visible') readBrowses();
    }, 4000);
    return () => clearInterval(timer);
  });

  $effect(() => { if (active) readBrowses(); });

  // Background owns unread state. Fetch the answers only when that set
  // changes or Activity opens, never with another results timer.
  let results = $state.raw(null);
  let error = $state('');
  const unread = $derived(JSON.stringify(rows.filter(r => r.result?.unread).map(r => r.result.id).sort()));
  const cards = $derived(resultIndex(results?.cards));
  $effect(() => {
    if (!active || !ready) return;
    unread;
    const ctl = new AbortController();
    fetch('/api/results', { signal: ctl.signal })
      .then(res => res.ok ? res.json() : null)
      .then(next => {
        if (ctl.signal.aborted) return;
        if (!Array.isArray(next?.cards) || next.error) throw new Error();
        results = next;
        error = '';
      }).catch(() => {
        if (!ctl.signal.aborted) error = 'Unread results could not be read.';
      });
    return () => ctl.abort();
  });

  const target = $derived.by(() => {
    if (route.ask) return null;
    if (route.results) return rows.find(r => r.result?.unread && cards.has(r.result.id))?.key;
    return route.target;
  });
  const arriving = bellTargetTracker();
  $effect(() => {
    const key = active && target;
    if (!arriving(key, ready && rows.some(r => r.key === key))) return;
    clearFilters();
    expanded.add(dayOf(rows.find(r => r.key === key)));
    openRows.add(key);
    tick().then(() => document.getElementById('run-' + encodeURIComponent(key))?.scrollIntoView({ block: 'center' }));
  });

  const feedback = $state({});
  const controls = runActions(feedback, {
    markRead: id => markRead(id),
    navigate: path => navigate(path),
    reload: () => reload(),
  });
  let held = $state.raw(null);
  function hold(row) {
    if (held) commit();
    held = row;
  }
  function undo() {
    held = null;
  }
  function commit() {
    if (held) controls.seen(held);
    undo();
  }
  // Count down only while Undo is on screen.
  $effect(() => {
    if (!held || !active) return;
    const timer = setTimeout(commit, HOLD_MS);
    return () => clearTimeout(timer);
  });
  onDestroy(commit);

  function onKey(e) {
    if (e.defaultPrevented || !active || e.target?.closest?.('.needs') || document.querySelector('.bell[aria-expanded=true]')) return;
    if (held && verbOf(e) === 'undo' && !e.target?.closest?.('input, textarea, select, [contenteditable]')) {
      e.preventDefault();
      undo();
      return;
    }
    const verb = runVerb(e);
    if (!verb) return;
    const articles = [...page.querySelectorAll('article[id^=run-]')];
    const current = articles.indexOf(document.activeElement?.closest('article'));
    if (verb === 'primary') {
      if (current < 0) return;
      const row = rows.find(r => articles[current].id === 'run-' + encodeURIComponent(r.key));
      const href = row && openChatHref(row);
      if (href) {
        controls.seen(row);
        navigate(href.slice(1));
      } else {
        articles[current].querySelector('.summary')?.click();
      }
      return;
    }
    if (!articles.length) return;
    e.preventDefault();
    const index = Math.max(0, Math.min(articles.length - 1, current + (verb === 'next' ? 1 : -1)));
    articles[index].focus();
  }
</script>

<svelte:window onkeydown={onKey} onpagehide={commit} />

<div bind:this={page}>
  <div class="controls">
    <div role="group" aria-label="Outcome">
      {#each ['All', 'Problems'] as label}
        <button aria-pressed={outcome === label} onclick={() => outcome = label}>{label}</button>
      {/each}
    </div>
    <select aria-label="Filter by schedule" bind:value={schedule}>
      <option value="">All schedules</option>
      {#each names as name}<option value={name}>{name}</option>{/each}
      {#if schedule && !names.includes(schedule)}<option value={schedule}>{schedule}</option>{/if}
    </select>
    <input type="search" aria-label="Search schedule and task names" placeholder="Search run names" bind:value={query} />
  </div>
  {#if !ready}
    <p>Reading the runs…</p>
  {:else}
    {#each runs.gaps as gap}<p class="warn">{gap}</p>{/each}
    {#if runs.strays.length}<p>Some unread alerts have no matching run here. Check the bell.</p>{/if}
    {#if route.missing && !route.ask}
      <p class="warn">This run is outside the available list.
        {#if fallback}<button onclick={() => navigate(fallback.slice(1))}>Open chat</button>{/if}
      </p>
    {/if}
    {#if error}<p class="warn" role="alert">{error}</p>{/if}
    {#if results?.unreadable}<p class="warn">Some records could not be read. A result may be missing or already read.</p>{/if}
    {#if results?.truncated}<p class="warn">Only the newest scheduled runs were read. Earlier runs may be missing.</p>{/if}
    {#if held}
      <div class="holding" role="status">
        Marking “{finishedTitle(held)}” read in {HOLD_MS / 1000} seconds
        <button onclick={undo}>Undo <kbd>z</kbd></button>
      </div>
    {/if}
    {#each [['Runs to check', feed.checks], ['Running', feed.running], ['Waiting', feed.waits]] as [label, section]}
      {#if section.length}
        <h2>{label}</h2>
        <div class="rows">
          {#each section as row (row.key)}{@render card(row)}{/each}
        </div>
      {/if}
    {/each}
    {#if feed.days.length}<h2>Finished</h2>{/if}
    {#each feed.days as day (day.day)}
      <h3>{day.label}</h3>
      <div class="rows">
        {#each day.groups as group (group.key)}
          {@const unfolded = group.rows.some(r => openRows.has(r.key))}
          {#each unfolded ? group.rows : group.rows.slice(0, 1) as row, i (row.key)}
            {@render card(row, i ? null : group, i > 0)}
          {/each}
        {/each}
      </div>
      {#if day.older}
        <button class="more" aria-expanded={expanded.has(day.day)}
          onclick={() => expanded.has(day.day) ? expanded.delete(day.day) : expanded.add(day.day)}>
          {expanded.has(day.day) ? 'Hide' : 'Show'} {day.older} older {day.older === 1 ? 'run' : 'runs'}
        </button>
      {/if}
    {/each}
    {#if !feed.count}
      {#if outcome !== 'All' || schedule || query}
        <p>No runs match. <button onclick={clearFilters}>Clear filters</button></p>
      {:else}
        <p>{runs.gaps.length ? 'No runs in the available records.' : 'No runs yet.'}</p>
      {/if}
    {/if}
  {/if}
</div>

{#snippet card(row, group = null, child = false)}
  <RunCard {row} {now} {controls} {navigate} {group} {child} task={tasks.get(row.task)}
    open={openRows.has(row.key)} toggle={() => openRows.has(row.key) ? openRows.delete(row.key) : openRows.add(row.key)}
    status={feedback[row.key]} targeted={target === row.key} browses={browsesOfRun(browses, row.session)} browseEnded={readBrowses}
    result={cards.get(row.result?.id)} held={held?.key === row.key} {hold} />
{/snippet}

<style>
  .controls, .controls div, .holding { display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }
  button, input, select { min-width: 44px; min-height: 44px; background: var(--bg); padding: 6px 10px; border-radius: var(--radius); font: 500 14px var(--sans); border: 1px solid var(--accent-700); color: var(--text); cursor: pointer; }
  input, select { flex: 1 1 135px; font-size: 16px; }
  input { cursor: text; }
  button[aria-pressed=true], button:hover { background: var(--accent-900); border-color: var(--accent-400); }
  h2 { font-size: 16px; margin: 20px 0 8px; }
  h3, p { font-size: 14px; font-weight: 500; margin: 14px 0 8px; color: var(--text-muted); }
  .rows, .holding { background: var(--surface); padding: 0 14px; border-radius: var(--radius); }
  .holding { position: sticky; top: 0; z-index: 1; padding: 8px; border: 1px solid var(--accent-500); }
  .warn { color: var(--hazard); }
  .more { margin-top: 8px; }
</style>
