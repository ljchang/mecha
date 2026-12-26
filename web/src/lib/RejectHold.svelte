<script module>
  export const lateFailures = $state([]);
</script>

<script>
  import { onDestroy } from 'svelte';
  import { HOLD_MS } from './keymap.js';
  import { REJECT_REASONS } from './outbox-view.js';

  let { item, label, onreject, children, disabled, draft = false, wide = false,
    show = true, explain = true, active = true, pending = () => true } = $props();
  let phase = $state('');
  let reason = $state('');
  let error = $state('');
  let timer, decision;
  let mounted = true;
  const verb = $derived(draft ? 'Discard' : 'Reject');

  export function running() { return !!phase; }
  export function holding() { return phase === 'hold'; }

  export function start() {
    if (disabled || phase) return;
    error = '';
    // A parent can select a different item before teardown.
    decision = { item, label, onreject, pending };
    phase = 'hold';
    timer = setTimeout(flush, HOLD_MS);
  }

  export function undo() {
    if (phase !== 'hold') return false;
    clearTimeout(timer);
    phase = '';
    return true;
  }

  export function back() {
    if (phase !== 'reason') return undo();
    phase = '';
    return true;
  }

  function focus(node) { node.focus({ preventScroll: true }); }

  function sayWhy() {
    if (!undo()) return;
    reason = '';
    phase = 'reason';
  }

  export async function submit(words, keepalive = false) {
    if (!back()) return;
    const { item, label, onreject, pending } = decision;
    if (item.pending === false || !pending(item)) return;
    phase = 'sending';
    try {
      await onreject(words.trim(), keepalive, item);
    } catch (e) {
      error = String(e?.message ?? e);
      if (!mounted || !active) lateFailures.push(`Could not ${verb.toLowerCase()} “${label}”. ${error}`);
    } finally {
      phase = '';
    }
  }

  // Reject was already pressed: only Undo and Back take it back.
  function flush(keepalive = false) {
    if (phase === 'hold') submit('', keepalive);
    else if (phase === 'reason') submit(reason, keepalive);
  }

  $effect(() => {
    if (!active) flush();
  });
  onDestroy(() => {
    mounted = false;
    flush();
  });
</script>

<svelte:window onpagehide={() => flush(true)} />

{#if phase === 'sending'}
  <span role="status">{draft ? 'Discarding…' : 'Rejecting…'}</span>
{:else if phase === 'hold'}
  <span role="status">{draft ? 'Discarding' : 'Rejecting'} in {HOLD_MS / 1000} seconds.</span>
  <button onclick={undo}>Undo{#if wide} <kbd>z</kbd>{/if}</button>
  {#if explain}<button onclick={sayWhy}>Say why</button>{/if}
  {#if wide}
    <small>Discard now · {REJECT_REASONS.map((choice, i) => `${i + 1} ${choice}`).join(' · ')}</small>
  {/if}
{:else if phase === 'reason'}
  {#if draft}
    {#each REJECT_REASONS as choice, i}
      <button onclick={() => submit(choice)}>{choice}{#if wide} <kbd>{i + 1}</kbd>{/if}</button>
    {/each}
  {/if}
  <form onsubmit={e => { e.preventDefault(); submit(reason); }}>
    <input use:focus bind:value={reason} aria-label="Reason for declining" placeholder="Reason (optional)" />
    <button type="button" onclick={back}>Back</button>
    <button>{verb}</button>
  </form>
{:else}
  {#if error}<span role="alert">{error}</span>{/if}
  {@render children()}
  {#if show}<button {disabled} onclick={start}>{verb}{#if wide} <kbd>a</kbd>{/if}</button>{/if}
{/if}

<style>
  form { display: flex; gap: 8px; flex-wrap: wrap; width: 100%; }
  input, button { min-height: 44px; max-width: 100%; box-sizing: border-box; border: 1px solid var(--accent-700); border-radius: var(--radius); color: var(--text); background: var(--surface); padding: 6px 12px; font: 14px var(--sans); }
  input { flex: 1 1 180px; min-width: 0; font-size: 16px; }
  button { cursor: pointer; }
  kbd { margin-left: 6px; font: 11px var(--mono); color: var(--accent-400); }
  button:disabled { opacity: .5; }
  span, small { font-size: 13px; overflow-wrap: anywhere; }
  [role=alert] { width: 100%; color: var(--hazard); }
</style>
