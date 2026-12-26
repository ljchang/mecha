<script>
  import { lateFailures } from './lib/RejectHold.svelte';
  import LinkedThread from './lib/LinkedThread.svelte';
  import { onMount } from 'svelte';
  import Home from './lib/Home.svelte';
  import Chat from './lib/Chat.svelte';
  import Nav from './lib/Nav.svelte';
  import Notifications from './lib/Notifications.svelte';
  import Mail from './lib/Mail.svelte';
  import MailDesk from './lib/MailDesk.svelte';
  import MailRules from './lib/MailRules.svelte';
  import Outbox from './lib/Outbox.svelte';
  import { askCount, readAsks } from './lib/asks.js';
  import Work from './lib/Work.svelte';
  import Library from './lib/Library.svelte';
  import Personas from './lib/Personas.svelte';
  import Graph from './lib/Graph.svelte';
  import Settings from './lib/Settings.svelte';
  import Hud from './lib/Hud.svelte';
  import Factory from './lib/Factory.svelte';
  import Calendar from './lib/Calendar.svelte';
  import { refreshDraftCount } from './lib/draft-count.svelte.js';
  import { features, loadFeatures } from './lib/features.svelte.js';
  import { movedRoute, workView } from './lib/work-tabs.js';
  import { draftsRoute, isDrafts, featureFor, isShown, banner, hiddenLine, bounceFor } from './lib/features.js';

  // Hash routing keeps back/forward and reload honest with zero machinery.
  // A hash may carry a sub-view after a slash (#review/frontdoor), which the
  // view's component interprets. Drafts also carries a card id. Resolve
  // the alias before the feature check, even when the switches change.
  const views = ['home', 'chat', 'mail', 'drafts', 'calendar', 'review', 'tasks', 'autopilot', 'graph', 'personas', 'library', 'factory', 'settings', 'hud'];
  let bell = $state();
  let listing = $state(null);
  let origin = $state(null);
  let from = $state(null);
  let path = $state(location.hash.slice(1));
  // The Jobs sub-tab's hashes (`#jobs`, `#tasks/background`, …) still reach
  // their views inside Tasks.
  const destination = $derived(movedRoute(draftsRoute(features.rows, path)));
  const route = $derived.by(() => {
    let [h, s, id] = destination.split('/');
    // The notes tab folded into graph (NOTES-GRAPH-DESIGN.md D1); the old
    // hash keeps working so bookmarks and habits do.
    if (h === 'notes') h = 'graph';
    if (isDrafts(h, s)) return { view: h, sub: h === 'mail' ? s : null, draft: (h === 'mail' ? id : s) ?? null };
    return views.includes(h) ? { view: h, sub: s ?? null, item: id ?? null } : { view: 'home', sub: null, item: null };
  });
  const view = $derived(route.view);

  // Mail is the one view with a separate desktop build: triage at a desk is
  // a keyboard job, and the phone's one-thread-at-a-time sheets are the
  // opposite of that. Read once and then followed, so a window dragged
  // across the line swaps the reader live.
  //
  // **Not the rail's 900px.** The desk's rail, lanes and list are fixed at
  // about 820px together, so at 900–1000px the thread pane was 80–200px wide.
  // 1200px leaves it at least 380; below that the phone page, which is fine
  // at any width, is the better reader — a half-screen window on a 1920
  // display, or a tablet in landscape.
  const WIDE = '(min-width: 1200px)';
  let wide = $state(typeof matchMedia === 'function' && matchMedia(WIDE).matches);
  $effect(() => {
    if (typeof matchMedia !== 'function') return;
    const mq = matchMedia(WIDE);
    const follow = (e) => (wide = e.matches);
    mq.addEventListener('change', follow);
    return () => mq.removeEventListener('change', follow);
  });

  // Entries are pushed with a depth stamped on them, which is what lets a
  // back gesture know whether there is anywhere to go back *to*. Rewriting
  // the current entry instead (the obvious fix) leaves two entries with the
  // same fragment, and the first Back then moves between them without
  // changing the URL — no event, no re-render, a dead button press.
  function navigate(to, { replace = false } = {}) {
    to = movedRoute(draftsRoute(features.rows, to));
    const [v] = to.split('/');
    // The hash reader falls back to home for an unknown hash on purpose — a person
    // can type anything into the URL bar. `navigate` must not inherit that
    // leniency: it is only ever called with the app's own constants, so an
    // unknown view here is a bug, and silently honouring it is what makes a
    // dead button look live — the card keeps its chevron, the URL says
    // `#reviw/outbox`, and no nav tab lights. The build-time guard in
    // `review.rs` catches the home page's table; this catches every other
    // caller, and says so where someone can see it.
    if (!views.includes(v)) console.error(`navigate(): no view named "${v}" (from "${to}")`);
    if (!replace && path !== to) from = path || 'home';
    path = to;
    const url = `${location.pathname}${location.search}${to === 'home' ? '' : `#${to}`}`;
    const depth = history.state?.mechaDepth ?? 0;
    // Navigating to where you already are must not add an entry. Assigning
    // `location.hash` used to dedup this for free; `pushState` does not, and
    // the nav bar fires on the active tab while the gear falls through to
    // here on the settings index — so without this, one tap on either buys a
    // dead Back press, the very thing this function's depth exists to avoid.
    const here = `${location.pathname}${location.search}${location.hash}`;
    if (replace || url === here) history.replaceState({ mechaDepth: depth }, '', url);
    else history.pushState({ mechaDepth: depth + 1 }, '', url);
  }

  // A bookmark or a feature change can move Drafts. Keep the current
  // history entry and its depth, so Back never visits an alias first.
  $effect(() => {
    if (path !== destination) navigate(destination, { replace: true });
  });

  /// Undo a navigation. Inside the app that is a real `history.back()`, so the
  /// entry is popped rather than duplicated; on a cold deep link there is
  /// nothing behind us, so rewrite the entry instead of stranding the owner
  /// on a Back that leaves the site.
  function backTo(to) {
    if ((history.state?.mechaDepth ?? 0) > 0) history.back();
    else navigate(to, { replace: true });
  }

  // Which optional parts are on (FEATURES-DESIGN.md §4.2 item 3): read when
  // the app opens and each time it comes back into view, since the route
  // re-reads the owner's config per request.
  loadFeatures();
  // Share each ask read with the badge. A late answer must not restore
  // a question the owner just answered.
  let asks = $state.raw();
  let request = 0;
  async function refreshAsks() {
    const mine = ++request;
    const next = await readAsks().catch(() => null);
    if (mine === request) asks = next;
  }
  const inWork = $derived(workView(view));
  $effect(() => {
    inWork;
    refreshAsks();
  });
  // Only a cold link needs a count of its own. The other four pages
  // already read the backlog or the list when they open.
  onMount(() => {
    if (!['home', 'chat', 'calendar'].includes(view) && !isDrafts(view, route.sub)) refreshDraftCount();
    const onShow = () => {
      if (document.visibilityState !== 'visible') return;
      loadFeatures();
      refreshAsks();
      if (view !== 'home') refreshDraftCount(); // Home refreshes its summary.
    };
    document.addEventListener('visibilitychange', onShow);
    return () => document.removeEventListener('visibilitychange', onShow);
  });

  // A link to a view that is switched off — a bookmark, a Home card from
  // before the flip — lands on Home with one line saying so and what turns
  // it on, rather than on a page whose every read fails. Only once the
  // answer is in: before it, and when it failed, nothing is hidden.
  let hiddenNotice = $state(null);
  $effect(() => {
    // A hidden view goes home (step 2), and so does a feature's pane whose
    // routes refuse — either one, never the pane's standing in for the
    // view's (review of #451).
    const f = bounceFor(features.rows, view, route.sub);
    if (f) {
      hiddenNotice = hiddenLine(features.rows, f);
      navigate('home', { replace: true });
    } else if (view !== 'home') {
      // Said once, on the Home it landed on; gone as soon as you move on.
      hiddenNotice = null;
    }
  });
  // Switched on and not working yet, or unreadable: the view stays, with
  // the reason and the fix above it — never hidden, never silent.
  const viewBanner = $derived(banner(features.rows, featureFor(features.rows, view, route.sub)));
  // A core pane opened inside a hidden feature's view (a run's question on
  // the board's page): it opens, and says the rest of the page is off.
  const openedHidden = $derived.by(() => {
    const f = featureFor(features.rows, view, route.sub);
    return f && !isShown(features.rows, f) ? hiddenLine(features.rows, f) : null;
  });

  $effect(() => {
    const onNav = () => {
      const next = location.hash.slice(1);
      if (next !== path) from = path || 'home';
      path = next;
    };
    window.addEventListener('popstate', onNav);
    window.addEventListener('hashchange', onNav);
    return () => {
      window.removeEventListener('popstate', onNav);
      window.removeEventListener('hashchange', onNav);
    };
  });
</script>

<div class="screen">
  <!-- One element per view, whatever a view is made of. Views do not all
       have a single root — Home and Settings are a `<header>` beside a
       `<main>` — and on a phone that never showed, because the shell was a
       column and two stacked children stack. The moment the shell becomes a
       row for the desktop rail, every root element of a view becomes its own
       column: Home laid its header out *beside* its content. So the shell
       owns the frame and the views keep their shape inside it. -->
  <div class="viewport">
    {#each lateFailures as line, i}
      <div class="featurebar warn" role="alert">
        <span>{line}</span>
        <button class="dismiss" aria-label="Dismiss error" onclick={() => lateFailures.splice(i, 1)}>×</button>
      </div>
    {/each}
    {#if hiddenNotice && view === 'home'}
      <div class="featurebar">
        <span>{hiddenNotice.text}{#if hiddenNotice.next}{' — '}<code>{hiddenNotice.next}</code>{/if}</span>
        <button class="dismiss" aria-label="dismiss" onclick={() => (hiddenNotice = null)}>×</button>
      </div>
    {:else if openedHidden}
      <div class="featurebar">
        <span>{openedHidden.text}{#if openedHidden.next}{' — '}<code>{openedHidden.next}</code>{/if}</span>
      </div>
    {:else if viewBanner}
      <div class="featurebar warn">
        <span>
          {viewBanner.label} {viewBanner.word === 'unknown' ? 'could not be read' : 'is not ready'}{#if viewBanner.reason}: {viewBanner.reason}{/if}{#if viewBanner.next}{' — '}<code>{viewBanner.next}</code>{/if}
        </span>
      </div>
    {/if}
    {#if view === 'chat'}
      <Chat resume={route.sub} />
    {:else if isDrafts(view, route.sub)}
      <Outbox bind:origin {from} wanted={route.draft} inbox={view === 'mail' ? () => navigate('mail') : null} />
    {:else if view === 'mail'}
      <!-- #mail/rules is one responsive page for both builds; the pane's
           feature (PANE_FEATURE) sends a link home while it refuses. -->
      {#if route.sub === 'thread'}{#key route.item}<LinkedThread pointer={route.item} phone={!wide} />{/key}{:else if route.sub === 'rules'}<MailRules {navigate} />{:else if wide}<MailDesk {navigate} />{:else}<Mail {navigate} />{/if}
    {:else if inWork}
      <Work {view} sub={route.sub} item={route.item} {navigate} {listing} {asks} {refreshAsks}
        markRead={(id) => bell.markRead({ id })} />
    {:else if view === 'graph'}
      <Graph initial={route.sub} />
    {:else if view === 'personas'}
      <Personas initial={route.sub} />
    {:else if view === 'library'}
      <Library initial={route.sub} {navigate} />
    {:else if view === 'settings'}
      <Settings initial={route.sub} {navigate} {backTo} />
    {:else if view === 'hud'}
      <Hud initial={route.sub} {navigate} />
    {:else if view === 'factory'}
      <Factory initial={route.sub} {navigate} />
    {:else if view === 'calendar'}
      <Calendar {navigate} />
    {:else}
      <Home {navigate} />
    {/if}
  </div>

  <!-- Settings is chrome, not a seventh place to be, so it does not take a
       slot in the nav — but it has to be reachable from wherever you are.
       One gear, owned by the shell, in the same corner on every view; each
       view's header leaves the corner clear. It sits *below* the app's
       scrims and sheets (z-index 4-6) and drawers (40+) on purpose: a
       button that floated over an open drawer would be a bug you only meet
       on a phone. From inside a settings pane it returns to the index. -->
  <button
    class="gear"
    class:active={view === 'settings'}
    title="settings"
    aria-label="settings"
    onclick={() => (view === 'settings' && route.sub ? backTo('settings') : navigate('settings'))}
  >
    <svg viewBox="0 0 24 24" width="19" height="19" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
      <circle cx="12" cy="12" r="3" />
      <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.01a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
    </svg>
  </button>

  <!-- The bell: in the shell, so it is there and listening on every page. -->
  <Notifications bind:this={bell} bind:listing {navigate} />

  <Nav needs={askCount(asks)} view={route.draft && origin || view} {navigate} />
</div>

<style>
  .screen {
    max-width: 560px;
    margin: 0 auto;
    height: 100dvh;
    display: flex;
    flex-direction: column;
    /* The frame the gear is positioned against — without this it would
       resolve to the viewport and drift off the centred column. */
    position: relative;
  }
  .viewport {
    flex: 1;
    min-height: 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  /* One line above the view: a hidden view's notice, or the banner of an
     unready one. Padded clear of the gear's corner, as every header is. */
  .featurebar {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 12px var(--gutter-gear) 12px var(--gutter);
    font-size: 12px;
    color: var(--text-muted);
    border-bottom: 1px solid var(--accent-900);
  }
  .featurebar span {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .featurebar.warn {
    color: var(--text);
  }
  .featurebar code {
    font-family: var(--mono);
    font-size: 11px;
    color: var(--accent-400);
  }
  .featurebar .dismiss {
    background: none;
    border: none;
    color: var(--text-muted);
    font: inherit;
    font-size: 16px;
    cursor: pointer;
    border-radius: var(--radius);
    min-width: 44px;
    min-height: 44px;
  }
  .gear {
    position: absolute;
    top: 17px;
    right: 14px;
    z-index: 3;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 34px;
    height: 34px;
    padding: 0;
    background: none;
    border: none;
    color: var(--text-muted);
    cursor: pointer;
  }
  .gear:hover {
    color: var(--accent-400);
  }
  .gear.active {
    color: var(--accent-400);
  }

  /* ---- the wide window ----
     Not a second design: the same views, laid out side by side instead of
     stacked, because a desktop has the width a phone did not. Two moves.
     The column stops being a column — `.screen` becomes a row, and `Nav`
     takes `order: -1` to sit on the left as a rail. And the gear leaves
     the floating corner it needs on a phone (where there is nowhere else
     to put it) and docks to the foot of that rail, which is why the rail
     reserves padding there. Views keep their own reading measure; see
     `--measure` in app.css. */
  @media (min-width: 900px) {
    .screen {
      max-width: none;
      flex-direction: row;
    }
    .gear {
      top: auto;
      bottom: 20px;
      left: 21px;
      right: auto;
      border-radius: var(--radius);
    }
    .gear:hover {
      background: var(--bg);
    }
  }
</style>
