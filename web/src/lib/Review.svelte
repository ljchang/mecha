<script>
  // Review's queues inside the one Tasks tab: the graph pane (the sample
  // deck), the front door, and the proposal stores. Each pane is its own
  // component so no one's rules leak into another's.
  import Queue from './Queue.svelte';
  import Frontdoor from './Frontdoor.svelte';
  import Proposals from './Proposals.svelte';

  // Rendered only inside the one Tasks tab (Work.svelte), whose Review chips
  // are the tab row and whose Outbox tab owns the outbox pane — so this file
  // keeps the panes' list (read by the Rust reachability test) and draws the
  // non-outbox panes, nothing else.
  let { initial = null, navigate = () => {} } = $props();
  // The five proposal stores are panes in their own right rather than one
  // `proposals` pane with hidden state: each is a card on the home page, and
  // a card has to land on the store it names. They share one component and
  // one tab — six tabs on a phone is a scroller nobody reads.
  // One literal, read by `every_queue_the_backlog_reports_is_named_and_\
  // reachable_from_the_web_home` in Rust — which parses it as a string array
  // and failed loudly on a `...spread`, which is the guard working. The
  // proposal stores are what is left after the panes that own their own
  // component, so the two lists cannot drift.
  const panes = ['outbox', 'graph', 'frontdoor', 'harness', 'rules', 'entities', 'followups', 'proposedjobs'];
  const ownPanes = ['outbox', 'graph', 'frontdoor'];
  const proposalStores = panes.filter((p) => !ownPanes.includes(p));
  // Derived, never copied into state — `Settings.svelte` records this trap
  // verbatim: App does not remount this component on a hash change, it only
  // passes a new `initial`, so a `$state` snapshot ignores back/forward. A
  // first pass here synced the snapshot from an effect, which cured the dead
  // Back press but left the other half: the tabs assigned `pane` without
  // navigating, so the URL could name one pane while another was on screen.
  // One direction of truth instead — the route names the pane, every tab and
  // chip navigates, and the two cannot disagree because there is only one.
  // Never 'outbox' here: the Outbox is Work.svelte's own tab, and an unknown
  // pane never reaches this file (`workTab`). The fallback names the pane the
  // markup below actually draws for it, the graph queue.
  const pane = $derived(panes.includes(initial) && initial !== 'outbox' ? initial : 'graph');
  const inProposals = $derived(proposalStores.includes(pane));
</script>

<div class="review">
  {#if pane === 'frontdoor'}
    <Frontdoor />
  {:else if inProposals}
    <!-- The store selection is the route itself, so Back out of `entities`
         returns to `harness` instead of leaving the tab. -->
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
