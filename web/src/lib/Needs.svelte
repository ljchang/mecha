<script>
  import { tick, untrack } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import AskRow from './AskRow.svelte';
  import DraftCard from './DraftCard.svelte';
  import { refreshDraftCount } from './draft-count.svelte.js';
  import { apiFetch } from './api.js';
  import { askHeading, askKey, retainedAsks, stillAsked } from './asks.js';
  import { bellTargetTracker } from './autopilot.js';

  let { asks, tasks, actions, refresh, target, now, active } = $props();
  const opened = new SvelteSet();
  const newTarget = bellTargetTracker();
  let last = $state.raw([]);
  let note = $state('');
  let noteEl = $state();

  // A failed poll cannot close an editor. Keep missing rows inert until
  // their store answers again.
  const rows = $derived(asks?.items ?? []);
  $effect(() => {
    last = retainedAsks(untrack(() => last), asks, opened);
  });
  const missing = $derived(last.filter(a => opened.has(askKey(a)) && !rows.some(b => askKey(b) === askKey(a))));
  $effect(() => {
    if (!newTarget(target, rows.some(a => askKey(a) === target))) return;
    opened.add(target);
    const id = 'ask-' + encodeURIComponent(target);
    tick().then(() => document.getElementById(id)?.scrollIntoView({ block: 'center' }));
  });

  // Load only a draft the owner opened. Its identity outlives poll objects.
  let drafts = $state({});
  async function readDraft(id) {
    if (drafts[id]) return;
    drafts[id] = { loading: true };
    try {
      const response = await apiFetch('/api/outbox/' + encodeURIComponent(id));
      const detail = response.ok && await response.json();
      if (!detail?.args || detail.id !== id || detail.status !== 'pending') throw new Error();
      drafts[id] = { detail };
    } catch {
      drafts[id] = { error: true };
    }
  }
  $effect(() => {
    for (const ask of rows) {
      if (active && ask.source === 'draft' && opened.has(askKey(ask))) readDraft(ask.id);
    }
  });

  $effect(() => {
    if (!note) return;
    const timer = setTimeout(() => { note = ''; }, 8000);
    return () => clearTimeout(timer);
  });
  // The decided card closes, which can leave the page far below the list. Say
  // what happened where the owner can see it.
  function decided(line) {
    note = line;
    tick().then(() => noteEl?.scrollIntoView({ block: 'center' }));
  }
  function changed(detail, message) {
    drafts[detail.id] = { detail };
    const line = message || (detail.status === 'sent' ? 'Sent.' : detail.status === 'rejected' ? 'Discarded.' : '');
    if (detail.status === 'pending') note = line;
    else {
      opened.delete('draft:' + detail.id);
      decided(line);
      refreshDraftCount();
      refresh();
    }
  }
</script>

{#if note}<p role="status" bind:this={noteEl}>{note}</p>{/if}
{#if rows.length || missing.length}
  <section class="needs" aria-label="Needs you">
    <h2>Needs you</h2>
    {#each [...rows, ...missing] as ask (askKey(ask))}
      {@const key = askKey(ask)}
      {@const heading = askHeading(ask, tasks)}
      {@const open = opened.has(key)}
      <article class:targeted={key === target} id={'ask-' + encodeURIComponent(key)} inert={missing.includes(ask)}>
        <button class="summary" aria-expanded={open} onclick={() => open ? opened.delete(key) : opened.add(key)}>
          <span><bdi>{heading.title}</bdi><small>{heading.subtitle}</small></span>
          <span aria-hidden="true">{open ? '⌄' : '›'}</span>
        </button>
        {#if open}
          <div class="content">
            <AskRow {ask} {actions} {refresh} {now} titled ondecided={decided} draftShown={!!drafts[ask.id]?.detail} />
            {#if ask.source === 'draft'}
              {@const draft = drafts[ask.id]}
              {#if draft?.detail}
                <DraftCard detail={draft.detail} onchange={changed} {active} {ask} pending={() => stillAsked(asks, ask)} />
              {:else if draft?.error}
                <p role="alert">Could not load this draft. Open Drafts to check it.</p>
              {:else}
                <p>Reading the draft…</p>
              {/if}
            {/if}
          </div>
        {/if}
      </article>
    {/each}
  </section>
{/if}

<style>
  .needs { border-radius: var(--radius); background: var(--surface); padding: 14px 14px 4px; margin-bottom: 16px; }
  h2 { font-size: 16px; margin: 0; }
  article + article { border-top: 1px solid var(--accent-700); }
  .targeted { outline: 2px solid var(--accent-400); outline-offset: 3px; }
  .summary { display: flex; justify-content: space-between; align-items: center; gap: 10px; background: none; border: 0; text-align: left; width: 100%; min-height: 44px; padding: 12px 0; color: var(--text); font: 500 15px/1.35 var(--sans); cursor: pointer; overflow-wrap: anywhere; }
  small, p { display: block; margin-top: 2px; color: var(--text-muted); font-size: 13px; font-weight: 400; }
  .content { padding-bottom: 14px; }
  .content :global(.pane.inline) { margin-top: 10px; }
  .content :global(.inline .scroll) { padding-inline: 12px; }
  .content :global(.inline .kpill) { border-radius: var(--radius); }
  .content :global(.inline button) { min-height: 44px; }
</style>
