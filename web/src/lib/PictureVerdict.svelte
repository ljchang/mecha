<script>
  // 👍 and 👎 on a picture card, and the fault chips a 👎 offers
  // (IMAGE-LEARNING-DESIGN.md §4.1, IL10). A 👎 records at once and never
  // redraws; the chips are a second, optional tap the owner can skip, and
  // appear only on their own 👎, never as a question in the chat. The same
  // thumb again takes the tap back. The page records (`verdicts.svelte.js`);
  // this only shows what stands and says what was pressed.
  import { FAULTS, faultLabel } from './verdict.js';

  let { standing = null, note = '', onpress, onreason } = $props();

  // Open after the owner's own 👎 here, until a chip or the ✕; a 👎 found
  // standing on a page opened later shows its reason and no row of chips.
  let asking = $state(false);
  const down = $derived(standing?.tap === 'down');
  $effect(() => {
    if (!down) asking = false;
  });

  async function press(thumb) {
    const taking = standing?.tap === thumb;
    await onpress(thumb);
    // Only once the 👎 stands: one that was not recorded offers no chips.
    asking = thumb === 'down' && !taking && standing?.tap === 'down';
  }
  async function pick(reason) {
    asking = false;
    await onreason(reason);
  }
</script>

<span class="verdict">
  <button class="thumb" class:on={standing?.tap === 'up'} aria-pressed={standing?.tap === 'up'} aria-label="Good picture" title={standing?.tap === 'up' ? 'Take the 👍 back' : 'Good picture'} onclick={() => press('up')}>👍</button>
  <button class="thumb" class:on={down} aria-pressed={down} aria-label="Bad picture" title={down ? 'Take the 👎 back' : 'Bad picture'} onclick={() => press('down')}>👎</button>
  {#if down && !asking}
    <button class="why" title="Say what was wrong" onclick={() => (asking = true)}>{faultLabel(standing.reason) ?? 'what was wrong?'}</button>
  {/if}
</span>
{#if down && asking}
  <span class="faults" role="group" aria-label="What was wrong with it">
    {#each FAULTS as [id, label] (id)}
      <button class="fault" class:on={standing.reason === id} aria-pressed={standing.reason === id} onclick={() => pick(id)}>{label}</button>
    {/each}
    <button class="fault skip" aria-label="Skip the reason" title="Skip" onclick={() => (asking = false)}>✕</button>
  </span>
{/if}
{#if note}<span class="vnote">{note}</span>{/if}

<style>
  .verdict { display: inline-flex; align-self: flex-start; align-items: center; gap: 4px; margin: -4px 0 10px 18px; }
  /* 44px targets, as the version stepper beside them: a thumb aims here. */
  .thumb {
    min-width: 44px; min-height: 44px; padding: 0 8px;
    font-size: 16px; line-height: 1;
    background: none; border: 1px solid transparent; border-radius: 999px;
    cursor: pointer; opacity: 0.55;
  }
  .thumb:hover { opacity: 1; }
  .thumb.on { opacity: 1; border-color: var(--accent-400); background: var(--accent-900); }
  .why {
    font-family: var(--mono); font-size: 12px; color: var(--text-muted);
    background: none; border: none; padding: 4px 6px; cursor: pointer; text-decoration: underline dotted;
  }
  .faults { display: flex; align-self: flex-start; flex-wrap: wrap; gap: 6px; margin: -4px 0 10px 18px; }
  .fault {
    min-height: 36px; padding: 4px 12px;
    font-family: var(--mono); font-size: 12px; color: var(--text);
    background: none; border: 1px solid var(--accent-700); border-radius: 999px; cursor: pointer;
  }
  .fault.on { background: var(--accent-900); border-color: var(--accent-400); }
  .fault.skip { color: var(--text-muted); }
  .vnote { display: block; margin: -4px 0 10px 18px; font-size: 12px; color: var(--hazard); }
</style>
