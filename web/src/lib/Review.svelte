<script>
  // Review's queues inside the one Tasks tab: the graph pane (the sample
  // deck), the front door, and the proposal stores. Each pane is its own
  // component so no one's rules leak into another's.
  import Queue from './Queue.svelte';
  import Frontdoor from './Frontdoor.svelte';
  import Proposals from './Proposals.svelte';

  // Keep the literal list here. The Rust reachability test reads it.
  let { initial = null, navigate = () => {} } = $props();
  // Each proposal store has its own hash so Home can open it directly.
  const panes = ['graph', 'frontdoor', 'rules', 'entities', 'followups', 'proposedjobs', 'browses'];
  const ownPanes = ['graph', 'frontdoor'];
  const proposalStores = panes.filter((p) => !ownPanes.includes(p));
  // Derive the pane from the hash. Back changes props without a remount.
  const pane = $derived(panes.includes(initial) ? initial : 'graph');
  const inProposals = $derived(proposalStores.includes(pane));
</script>

<div class="review">
  {#if pane === 'frontdoor'}
    <Frontdoor />
  {:else if inProposals}
    <!-- The store selection is the route itself, so Back out of `entities`
         returns to the store before it instead of leaving the tab. -->
    <Proposals store={pane} onstore={(s) => navigate(`review/${s}`)} />
  {:else}
    <div class="scrollwrap"><Queue /></div>
  {/if}
</div>

<style>
  .review {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .scrollwrap {
    flex: 1;
    overflow-y: auto;
    padding: 14px var(--gutter);
  }
</style>
