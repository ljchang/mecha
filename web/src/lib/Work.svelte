<script>
  import { setContext, tick, untrack } from 'svelte';
  import { apiFetch as fetch } from './api.js';
  import { features } from './features.svelte.js';
  import { isShown, refuses, featureFor, VIEW_FEATURE } from './features.js';
  import { workRoute, REVIEW_CHIPS } from './work-tabs.js';
  import { askGaps, questionsOf, stillAsked, tasksById } from './asks.js';
  import { activityLine, alertsClosedWith, autopilotView, hasMoreUnread, runListUnread } from './autopilot.js';
  import { pauseSchedules, questionActions, questionState } from './run-actions.js';
  import { chatHref } from './question-resume.js';
  import { sectionOf } from './background.js';
  import Tasks from './Tasks.svelte';
  import Needs from './Needs.svelte';
  import Activity from './Activity.svelte';
  import Review from './Review.svelte';
  import AutoStarts from './AutoStarts.svelte';
  import Jobs from './Jobs.svelte';
  import SystemTimers from './SystemTimers.svelte';
  import Workflows from './Workflows.svelte';

  let { view, sub, item, navigate, listing, markRead, asks, refreshAsks } = $props();
  const boardOn = $derived(isShown(features.rows, VIEW_FEATURE.tasks));
  let board = $state();
  let available = $state(false);
  let data = $state(null);
  const tasks = $derived(tasksById(boardOn && data ? data.items : []));
  let body = $state.raw(null);
  let now = $state(Date.now());
  let error = $state('');
  let page;
  // The stream carries the latest 30 alerts. Ask for the longer list
  // only when there are unread alerts beyond it.
  let longer = $state(null);
  $effect(() => {
    longer = null;
    if (!hasMoreUnread(listing)) return;
    const ctl = new AbortController();
    fetch('/api/notifications?limit=200', { signal: ctl.signal })
      .then((res) => res.ok ? res.json() : null)
      .then((next) => { if (!ctl.signal.aborted && next?.items) longer = next; })
      .catch(() => {}); // The short list already says it is partial.
    return () => ctl.abort();
  });
  const notices = $derived(longer ?? listing);
  let projects = $state(null);
  const runs = $derived(autopilotView(body, asks, notices, boardOn, projects));

  let previous = $state.raw(null);
  const route = $derived(workRoute(view, sub, item, boardOn, runs, untrack(() => previous)));
  $effect(() => { previous = route.ask ? route : null; });
  const tab = $derived(route.tab);
  const list = $derived(tab === 'list');
  const activity = $derived(tab === 'activity');
  const schedules = $derived(tab === 'schedules');
  // Names refresh separately so a slow graph cannot hold up the runs.
  const labelled = $derived(body?.triggers?.rows?.some(r => r.project_id));
  $effect(() => {
    if (!boardOn || !(schedules || (activity && labelled))) return;
    let request;
    async function refresh() {
      if (document.hidden) return;
      request?.abort();
      const ctl = request = new AbortController();
      let list = null;
      try {
        const res = await fetch('/api/tasks/projects', { signal: ctl.signal });
        if (res.ok) list = await res.json();
      } catch { /* Show schedules without names. */ }
      if (!ctl.signal.aborted) projects = Array.isArray(list) ? list.filter(p =>
        p?.node_id && typeof p.name === 'string' && ['active', 'archived'].includes(p.status)) : null;
    }
    refresh();
    const timer = setInterval(refresh, 60_000);
    document.addEventListener('visibilitychange', refresh);
    return () => {
      request?.abort();
      clearInterval(timer);
      document.removeEventListener('visibilitychange', refresh);
      projects = null;
    };
  });
  function created(p) {
    projects = [p, ...(projects ?? []).filter(other => other.node_id !== p.node_id)];
  }
  const home = $derived(list || (!boardOn && activity));
  setContext('askReview', { get active() { return home; }, pending: ask => stillAsked(asks, ask) });
  const chips = $derived(REVIEW_CHIPS.filter(([, path]) => {
    const [v, s] = path.split('/');
    const feature = featureFor(features.rows, v, s);
    return !feature || isShown(features.rows, feature) || (route.chip === path && !refuses(features.rows, feature));
  }));

  const replies = $state(questionState());
  const actions = questionActions(replies, {
    load: async () => { await Promise.all([refreshAsks(), board?.load(), reload()]); },
    watch: () => board?.watch(),
    report: why => error = why,
    resolved: id => {
      alertsClosedWith(notices, id).forEach(alert => markRead(alert));
      // Keep the continuation in view when answering from a bell link.
      if (page?.isConnected && route.ask === 'question:' + id) navigate('tasks', { replace: true });
    },
  });
  $effect(() => actions.attach());
  $effect(() => {
    if (asks && !asks.gaps.includes('questions')) {
      const questions = questionsOf(asks);
      untrack(() => actions.reconcile(questions));
    }
  });

  let pause = $state();
  const line = $derived(activityLine(body && asks !== undefined ? runs : null, pause, now));
  let changing = $state(false);
  let pauseError = $state('');
  let pauseVersion = 0;

  async function changePause(paused) {
    if (changing) return;
    changing = true;
    pauseError = '';
    try {
      const reply = await pauseSchedules(paused);
      if (reply?.pause === undefined) throw new Error();
      ++pauseVersion;
      pause = reply.pause;
    } catch {
      pauseError = 'Could not confirm the change. Check the schedule status before trying again.';
    } finally {
      changing = false;
      reload();
    }
  }

  let reading = false;
  let again = false;
  async function reload() {
    // An action during a poll needs a fresh read after that poll returns.
    if (reading) {
      again = true;
      return;
    }
    reading = true;
    const version = pauseVersion;
    try {
      const res = await fetch('/api/background');
      if (!res.ok) throw new Error();
      body = (await res.json()) ?? {};
      // A poll that began before the owner's change cannot undo it.
      if (version === pauseVersion) pause = body.pause;
    } catch {
      body = {};
    } finally {
      reading = false;
      now = Date.now();
      if (again) {
        again = false;
        reload();
      }
    }
  }

  // One poll for both views. The shell reads asks on entry and visibility.
  const resuming = $derived(Object.keys(replies.resuming).length > 0);
  $effect(() => {
    const every = resuming ? 5000 : 15000;
    const timer = setInterval(() => {
      if (!document.hidden) refreshAsks();
    }, every);
    return () => clearInterval(timer);
  });
  $effect(() => {
    const refresh = () => { if (!document.hidden) reload(); };
    const timer = setInterval(refresh, schedules ? 30000 : 15000);
    untrack(refresh);
    document.addEventListener('visibilitychange', refresh);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', refresh);
    };
  });

  const loaded = $derived(body !== null);
  const followups = $derived(route.schedule === 'followups');
  let follow;
  let jobsReady = $state(false);
  $effect(() => {
    tab;
    const atEnd = followups;
    page.scrollTop = 0;
    // Wait for the lists above Follow-ups to occupy their space.
    if (atEnd && jobsReady && loaded) {
      tick().then(() => follow?.scrollIntoView({ block: 'start' }));
    }
  });
</script>

<div class="work">
  <header>
    <h1>Tasks</h1>
    {#if list}
      {#if available}<button onclick={() => board.newProject()}>New project</button>{/if}
      <button class="primary" onclick={() => board.newTask()}>New task</button>
    {/if}
  </header>
  <div class="tabs" role="group" aria-label="Tasks views">
    {#if boardOn}<button aria-pressed={list} onclick={() => navigate('tasks')}>List</button>{/if}
    <button aria-pressed={activity} onclick={() => navigate('autopilot')}>Activity</button>
    <button aria-pressed={schedules} onclick={() => navigate('autopilot/schedules')}>Schedules</button>
  </div>

  <!-- An answer can fail after the owner has moved to another view. -->
  {#if error || replies.continued.length}
    <div class="notes">
      {#if error}<p class="warn" role="alert">{error}</p>{/if}
      {#each replies.continued as c (c.id)}
        <p role="status">Your answer continues in the chat. <button onclick={() => navigate(chatHref(c.session).slice(1))}>Open chat</button></p>
      {/each}
    </div>
  {/if}
  {#if tab === 'review'}
    <div class="back">
      <button onclick={() => navigate('tasks')}>‹ Back to {boardOn ? 'List' : 'Activity'}</button>
      {@render queues()}
    </div>
    <Review initial={sub} {navigate} />
  {/if}
  <!-- Keep one instance per view. Hiding a view preserves edits and lets its
       effects release timers without creating a second board watcher. -->
  <main hidden={tab === 'review'} bind:this={page} data-work-scroll>
    <div hidden={!home}>
      {#if asks !== undefined}
        {#each askGaps(asks) as gap}<p class="warn">{gap}</p>{/each}
      {/if}
      <Needs {asks} {actions} {tasks} {now} refresh={refreshAsks} target={route.ask} active={home} />
    </div>
    {#if boardOn}
      <div hidden={!list}>
        <button class="line" onclick={() => navigate('autopilot')}>
          <span class="dot" class:hazard={line.warning}></span>
          <span>{line.text}</span>
          <span aria-hidden="true">›</span>
        </button>
        <Tasks bind:this={board} bind:data bind:available initial={list && view === 'tasks' ? sub : null}
          active={list} status={route.status} {navigate} {asks} {actions} {refreshAsks} />
      </div>
    {/if}
    <div hidden={!activity}>
      <Activity active={activity} {route} {runs} {tasks} {now} {navigate} {markRead} {reload}
        {notices} ready={body !== null && asks !== undefined} />
    </div>
    <div hidden={!schedules}>
      <div class="pause">
        {#if pause}
          <div class="paused" role="status">
            <span>{pause.since ? `Schedules are paused since ${new Date(pause.since).toLocaleString()}` : `Schedules are paused. Cannot read the pause file. ${pause.error}`}</span>
            <button disabled={changing} onclick={() => changePause(false)}>Resume</button>
          </div>
        {:else if pause === null}
          <button disabled={changing} onclick={() => changePause(true)}>Pause all</button>
        {:else if body}
          <p class="warn">Could not check whether schedules are paused.</p>
        {/if}
        {#if pauseError}<p class="warn" role="alert">{pauseError}</p>{/if}
      </div>
      {#if runListUnread(body)}<p class="warn">The run list could not be read. Only ledger entries are available.</p>{/if}
      <Jobs {projects} {created} bind:ready={jobsReady} active={schedules} sub={route.schedule} paused={!!pause} triggers={body?.triggers} {navigate} />
      {#if schedules && boardOn}<AutoStarts />{/if}
      <SystemTimers jobs={body ? sectionOf(body, 'jobs') : null} {now} />
      <section bind:this={follow} class:targeted={followups}>
        <h2>Follow-ups</h2>
        <p>What mecha said it would follow up on, and where each stands.</p>
        {#if schedules}<Workflows {navigate} />{/if}
      </section>
    </div>
    {#if home}{@render queues()}{/if}
  </main>
</div>

{#snippet queues()}
  <div class="queues">
    <span>Review queues</span>
    {#each chips as [label, path]}
      <button aria-pressed={route.chip === path} onclick={() => navigate(path)}>{label}</button>
    {/each}
  </div>
{/snippet}

<style>
  .work { flex: 1; min-height: 0; display: flex; flex-direction: column; overflow-wrap: anywhere; }
  .work :global(:focus-visible), .targeted { outline: 2px solid var(--accent-400); outline-offset: 2px; }
  header, .tabs, .queues, .pause, .paused, .back { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
  header { padding: 14px var(--gutter-gear) 8px var(--gutter); }
  h1 { margin: 0 auto 0 0; font-size: 26px; font-weight: 600; line-height: 44px; }
  button { background: none; color: var(--text); font: 500 14px var(--sans); border: 1px solid var(--accent-700); border-radius: var(--radius); padding: 8px 12px; min-height: 44px; min-width: 44px; cursor: pointer; }
  button:hover, button[aria-pressed=true] { border-color: var(--accent-500); }
  .primary { background: var(--accent-300); color: var(--bg); font-weight: 600; }
  .tabs { padding: 0 var(--gutter); gap: 18px; border-bottom: 1px solid var(--accent-900); }
  .tabs button { font-size: 15px; text-align: left; padding: 0; color: var(--text-muted); border: none; border-radius: 0; border-bottom: 2px solid transparent; }
  .tabs button[aria-pressed=true] { border-color: var(--accent-400); color: var(--text); }
  main { flex: 1; min-height: 0; overflow-y: auto; padding: 16px var(--gutter) 80px; }
  /* The list behind an open sheet stays still. */
  main:has(:global(dialog[open])) { overflow: hidden; }
  .notes { padding: 0 var(--gutter); }
  .line { width: 100%; display: grid; grid-template-columns: auto 1fr auto; align-items: center; gap: 10px; text-align: left; margin-bottom: 6px; }
  .dot { width: 9px; height: 9px; border-radius: 50%; background: var(--accent-400); }
  .hazard { background: var(--hazard); }
  .pause { margin-bottom: 12px; }
  .paused { background: var(--accent-900); border-radius: var(--radius); padding: 10px; font-size: 14px; }
  section { margin-top: 24px; }
  h2 { font-size: 17px; }
  .queues, p, .back button { font-size: 13px; color: var(--text-muted); }
  .queues { gap: 6px; }
  main > .queues { margin-top: 22px; border-top: 1px solid var(--accent-900); padding-top: 14px; }
  .queues button { padding: 6px 8px; font-size: 13px; color: var(--text-muted); }
  .back { padding: 12px var(--gutter); }
  .warn { color: var(--hazard); }
  @media (max-width: 440px) {
    header { gap: 4px; }
    h1 { font-size: 22px; }
    header button { padding-inline: 6px; font-size: 13px; }
  }
</style>
