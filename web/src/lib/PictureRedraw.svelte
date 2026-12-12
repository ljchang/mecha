<script>
  // Redraw on a picture card (IMAGE-LEARNING-DESIGN.md §4, IL10): what
  // Regenerate is while image learning is on. One press offers the reasons,
  // a second tap draws: a fault says what was wrong with the version
  // showing, `another` says nothing was, and "no reason" draws again
  // without saying. The card sends the redraw and reports it
  // (`verdicts.redrew`); this only asks.
  import { REDRAW_REASONS } from './verdict.js';

  // `of` is the version showing: the row is open only on the version it
  // was opened on, so a chip never faults a picture that came into view
  // after the question was asked (a step between versions, or a new one
  // landing).
  let { of, disabled = false, title = '', onredraw } = $props();

  let askedOf = $state(null);
  // Closed, not merely hidden, while a reply runs or once another version
  // shows: the redraw would be refused, and a question the owner left is
  // not asked again for them when the reply ends or they step back
  // (review of #1009).
  $effect(() => {
    if (disabled || (askedOf !== null && askedOf !== of)) askedOf = null;
  });
  const asking = $derived(askedOf !== null && askedOf === of && !disabled);

  function draw(reason) {
    askedOf = null;
    onredraw(reason);
  }
</script>

<button class="redraw" class:on={asking} aria-expanded={asking} {disabled} {title} onclick={() => (askedOf = asking ? null : of)}>Redraw</button>
{#if asking}
  <span class="reasons" role="group" aria-label="Why draw it again">
    {#each REDRAW_REASONS as [id, label] (id)}
      <button class="reason" onclick={() => draw(id)}>{label}</button>
    {/each}
    <button class="reason" title="Draw it again without saying why" onclick={() => draw(null)}>no reason</button>
    <button class="reason skip" aria-label="Do not redraw" title="Do not redraw" onclick={() => (askedOf = null)}><svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18" /></svg></button>
  </span>
{/if}

<style>
  /* The card's own pill (`.genedit` in the two chat pages), which a child
     component cannot borrow: scoped styles stop at the component. The two
     pages space their pills differently, so the margin is theirs to give. */
  .redraw {
    align-self: flex-start;
    margin: var(--pill-margin, -4px 0 10px 18px);
    padding: 4px 12px;
    font-family: var(--mono);
    font-size: 12px;
    color: var(--accent-400);
    background: none;
    border: 1px solid var(--accent-400);
    border-radius: 999px;
    cursor: pointer;
  }
  .redraw:disabled { opacity: 0.4; cursor: default; }
  .redraw.on { background: var(--accent-900); }
  .reasons { display: flex; align-self: flex-start; flex-wrap: wrap; gap: 6px; margin: var(--pill-margin, -4px 0 10px 18px); }
  .reason {
    min-height: 36px; padding: 4px 12px;
    font-family: var(--mono); font-size: 12px; color: var(--text);
    background: none; border: 1px solid var(--accent-700); border-radius: 999px; cursor: pointer;
  }
  .reason.skip { display: inline-flex; align-items: center; color: var(--text-muted); }
</style>
