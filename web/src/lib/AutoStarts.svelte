<script>
  import { onMount } from 'svelte';
  import { taskAuto } from './run-actions.js';

  const kinds = [
    ['look-up', 'Look something up', 'Find the answer and show where it came from.'],
    ['reach-someone', 'Contact someone', 'Find contact details or draft a message for you to send.'],
    ['assemble-and-draft', 'Gather and draft', 'Ask you to approve a plan before gathering material and writing a draft.'],
  ];
  let settings = $state(null);
  let busy = $state(false);
  let error = $state('');
  async function refresh(change) {
    busy = true;
    error = '';
    try {
      const next = await taskAuto(change);
      if (!kinds.every(([key]) => next[key] === null || typeof next[key] === 'string')) throw new Error();
      settings = next;
    } catch {
      settings = null;
      error = change ? 'Could not confirm the change.' : 'Could not read your choices.';
    } finally {
      busy = false;
    }
  }
  onMount(() => { refresh(); });
</script>

<section>
  <h2>Starts on its own</h2>
  <p>mecha can start one task every five minutes, oldest first. Only tasks you made yourself start, including ones already on your list.</p>
  {#if error}
    <p role="alert">{error} <button onclick={() => refresh()}>Try again</button></p>
  {:else}
    {#if !settings}<p>Reading your choices…</p>{/if}
    {#each kinds as [shape, label, help]}
      {@const on = !!settings?.[shape]}
      <button role="switch" aria-checked={on} aria-label={label} aria-describedby={'auto-' + shape}
        disabled={!settings || busy} onclick={() => refresh({ shape, on: !on })}>
        <span class="box" aria-hidden="true">{on ? '✓' : ''}</span>
        <span>{label}<small id={'auto-' + shape}>{help}</small></span>
      </button>
    {/each}
  {/if}
</section>

<style>
  section { margin: 22px 0; }
  h2 { margin: 0; font-size: 17px; }
  p, small { display: block; color: var(--text-muted); font-size: 13px; line-height: 1.5; }
  p { margin: 6px 0; }
  [role=alert] { color: var(--hazard); }
  button { background: none; border: none; color: var(--text); font: 500 14px var(--sans); cursor: pointer; }
  [role=switch] { display: flex; text-align: left; gap: 12px; padding: 9px 0; width: 100%; }
  .box { flex: none; width: 20px; height: 20px; text-align: center; border: 1px solid var(--accent-500); border-radius: 5px; }
  [aria-checked=true] .box { background: var(--accent-300); color: var(--bg); }
  button:disabled { cursor: wait; opacity: .7; }
</style>
