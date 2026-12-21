<script>
  import { tick, untrack } from 'svelte';
  import { apiFetch as fetch } from './api.js';
  import { features } from './features.svelte.js';
  import { isShown } from './features.js';
  import { runVerb } from './keymap.js';
  import { RECENT, alertsClosedWith, hasMoreUnread, runListUnread, runsOf } from './autopilot.js';
  import { openChatHref, sectionOf } from './background.js';
  import { pauseSchedules, questionActions, questionState, readQuestions } from './run-actions.js';
  import { chatHref } from './question-resume.js';
  import Jobs from './Jobs.svelte';
  import RunCard from './RunCard.svelte';
  import SystemTimers from './SystemTimers.svelte';
  import Workflows from './Workflows.svelte';

  // Three views: Runs (`#autopilot`, and `#autopilot/<alert>` for a bell
  // target), Schedules and Follow-ups. The last two were the Tasks tab's
  // Jobs sub-tab until 2026-12-21; `item` is `new` when a link opens the
  // schedule form (`#autopilot/schedules/new`).
  let { sub, item = null, navigate, listing, markRead } = $props();
  const schedules = $derived(sub === 'schedules');
  const followups = $derived(sub === 'followups');
  const runsView = $derived(!schedules && !followups);
  const boardOn = $derived(isShown(features.rows, 'tasks'));
  let body = $state(null);
  let questions = $state();
  let now = $state(Date.now());
  let error = $state('');
  let expanded = $state(false);
  let page;
  // The stream carries the latest 30 alerts. Ask for the longer list
  // only when there are unread alerts beyond it.
  let longer = $state(null);
  $effect(() => {
    longer = null;
    if (!runsView || !hasMoreUnread(listing)) return;
    const ctl = new AbortController();
    fetch('/api/notifications?limit=200', { signal: ctl.signal })
      .then((res) => res.ok ? res.json() : null)
      .then((next) => { if (!ctl.signal.aborted && next?.items) longer = next; })
      .catch(() => {}); // The short list already says it is partial.
    return () => ctl.abort();
  });
  const notices = $derived(longer ?? listing);
  const runs = $derived(runsOf(body, questions, notices, boardOn));
  const replies = $state(questionState());
  $effect(() => actions.attach());
  const actions = questionActions(replies, {
    load: async () => { await refreshQuestions(); reload(); },
    report: (why) => (error = why),
    resolved: (id) => alertsClosedWith(notices, id).forEach((alert) => markRead(alert)),
  });

  let pause = $state();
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

  let request = 0;
  async function refreshQuestions() {
    const mine = ++request;
    try {
      const next = await readQuestions();
      if (request !== mine) return;
      actions.reconcile(next);
      questions = next;
    } catch {
      if (request === mine) questions = null;
    }
  }

  // The child gets the board's six five-second polls without starting
  // another board read for each one.
  const resuming = $derived(Object.keys(replies.resuming).length > 0);
  $effect(() => {
    if (!resuming) return;
    const timer = setInterval(async () => {
      if (document.visibilityState !== 'visible') return;
      await refreshQuestions();
      if (!resuming) reload();
    }, 5000);
    return () => clearInterval(timer);
  });

  $effect(() => {
    // A new bell target can arrive between polls while Runs is open.
    const definitions = !runsView;
    // Follow-ups draws nothing from the run feed but the pause banner, and
    // its list polls its own route: read the feed once there, not on a timer.
    const idle = followups;
    let first = true;
    const refresh = () => {
      if (document.visibilityState !== 'visible') return;
      if (first || !idle) reload();
      first = false;
      if (!definitions && !resuming) refreshQuestions();
    };
    untrack(refresh);
    const timer = setInterval(refresh, definitions ? 30_000 : 15_000);
    document.addEventListener('visibilitychange', refresh);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', refresh);
    };
  });

  const target = $derived(!runsView || !sub ? null : sub);
  const fallback = $derived(openChatHref(notices?.items?.find((n) => encodeURIComponent(n.id) === target)));
  const sections = $derived([
    ['Needs you', runs.needs],
    ['Running', runs.running],
    ['Finished', runs.finished],
  ]);
  const destination = $derived(target && sections.find(([, rows]) => rows.some((r) => encodeURIComponent(r.key) === target))?.[0]);

  // A bell tap can mark the alert read while the page is opening. Follow
  // the card into Finished once, without snapping back on every poll.
  $effect(() => {
    if (!target || !destination) return;
    const id = `run-${target}`;
    if (destination === 'Finished') expanded = true;
    tick().then(() => document.getElementById(id)?.scrollIntoView({ block: 'center' }));
  });

  function onKey(e) {
    if (!runsView || document.querySelector('.bell[aria-expanded=true]')) return;
    const verb = runVerb(e);
    if (!verb) return;
    const cards = [...page.querySelectorAll('article')];
    const current = cards.indexOf(document.activeElement?.closest('article'));
    if (verb === 'primary') {
      if (current >= 0) (cards[current].querySelector('.open') ?? cards[current].querySelector('.summary'))?.click();
      return;
    }
    if (!cards.length) return;
    e.preventDefault();
    const index = Math.max(0, Math.min(cards.length - 1, current + (verb === 'next' ? 1 : -1)));
    cards[index].focus();
  }
</script>

<svelte:window onkeydown={onKey} />

<header>
  <h1>Autopilot</h1>
  <button class:on={runsView} aria-pressed={runsView} onclick={() => navigate('autopilot')}>Runs</button>
  <button class:on={schedules} aria-pressed={schedules} onclick={() => navigate('autopilot/schedules')}>Schedules</button>
  <button class:on={followups} aria-pressed={followups} onclick={() => navigate('autopilot/followups')}>Follow-ups</button>
  {#if pause}
    <div class="pause" role="status">
      <span>{pause.since ? `Schedules are paused since ${new Date(pause.since).toLocaleString()}` : `Schedules are paused. Cannot read the pause file. ${pause.error}`}</span>
      <button disabled={changing} onclick={() => changePause(false)}>Resume</button>
    </div>
  {:else if pause === null}
    <button disabled={changing} onclick={() => changePause(true)}>Pause all</button>
  {:else if body}
    <p class="warn">Could not check whether schedules are paused.</p>
  {/if}
  {#if pauseError}<p class="warn" role="alert">{pauseError}</p>{/if}
</header>
<main bind:this={page}>
  {#if schedules}
    {#if runListUnread(body)}<p class="warn">The run list could not be read, so a schedule's last outcome shows only what its ledger recorded.</p>{/if}
    <Jobs sub={item} paused={!!pause} triggers={body?.triggers} {navigate} />
    <SystemTimers jobs={body ? sectionOf(body, 'jobs') : null} {now} />
  {:else if followups}
    <p class="lead">What mecha said it would follow up on, and where each stands.</p>
    <Workflows {navigate} />
  {:else if body === null || questions === undefined}
    <p>Reading the runs…</p>
  {:else}
    {#each sections as [name, rows] (name)}
      {@const history = name === 'Finished'}
      <section aria-label={name}>
        <h2>{name} <span>{runs.gaps.length ? (rows.length ? `${rows.length}+` : '—') : rows.length}</span></h2>
        {#if name === 'Needs you'}
          <p class="lead">{runs.lead}</p>
          {#each runs.gaps as gap}<p class="warn">{gap}</p>{/each}
          {#if !boardOn}<p>The task board is off. Only open questions from tasks appear here.</p>{/if}
          {#if target && !destination}
            <p class="warn">This alert’s run is outside the available list.
              {#if fallback}<button onclick={() => navigate(fallback.slice(1))}>Open chat</button>{/if}
            </p>
          {/if}
          {#if error}<p class="warn" role="alert">{error}</p>{/if}
          {#each replies.continued as c (c.id)}
            <p role="status">Your answer continues in the chat. <button onclick={() => navigate(chatHref(c.session).slice(1))}>Open chat</button></p>
          {/each}
        {/if}
        {#each history && !expanded ? rows.slice(0, RECENT) : rows as row (row.key)}
          <RunCard {row} {actions} {now} {reload} {navigate} {markRead} targeted={target === encodeURIComponent(row.key)} />
        {/each}
        {#if history && rows.length > RECENT}
          <button class="more" aria-expanded={expanded} onclick={() => (expanded = !expanded)}>
            {expanded ? 'Hide' : 'Show'} {rows.length - RECENT} older {rows.length - RECENT === 1 ? 'run' : 'runs'}
          </button>
        {/if}
      </section>
    {/each}
  {/if}
</main>

<style>
  header { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; padding: 14px var(--gutter-gear) 12px var(--gutter); border-bottom: 1px solid var(--accent-900); }
  h1 { font-size: 17px; font-weight: 600; margin: 0 6px 0 0; }
  button { background: none; border: 1px solid var(--accent-900); color: var(--text-muted); border-radius: var(--radius); padding: 6px 12px; font: inherit; font-size: 13px; min-height: 40px; cursor: pointer; }
  .pause { display: flex; gap: 10px; width: 100%; align-items: center; justify-content: space-between; padding: 6px 12px; background: var(--accent-900); border-radius: var(--radius); font-size: 14px; overflow-wrap: anywhere; }
  .pause button { color: var(--text); border-color: var(--accent-400); }
  button.on, button:hover { background: var(--accent-900); border-color: var(--accent-500); color: var(--text); }
  main { flex: 1; min-height: 0; overflow-y: auto; padding: 16px var(--gutter) 40px; }
  section { display: flex; flex-direction: column; gap: 8px; margin-bottom: 22px; }
  h2 { font-size: 15px; font-weight: 600; margin: 0; }
  h2 span { font: 12px var(--mono); color: var(--text-muted); margin-left: 4px; }
  p { margin: 0; font-size: 13px; line-height: 1.5; color: var(--text-muted); overflow-wrap: anywhere; }
  .lead { margin-bottom: 4px; }
  .warn { color: var(--hazard); }
  .more { align-self: center; color: var(--accent-400); }
</style>
