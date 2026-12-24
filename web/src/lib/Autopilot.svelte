<script>
  import { threadHref } from './work-brief.js';
  import AskRow from './AskRow.svelte';
  import { askKey, readAsks, questionsOf } from './asks.js';
  import { tick, untrack } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import { apiFetch as fetch } from './api.js';
  import { features } from './features.svelte.js';
  import { isShown } from './features.js';
  import { runVerb } from './keymap.js';
  import {
    alertsClosedWith, bellTargetTracker, autopilotView, finishedTitle, finishedView, hasMoreUnread, pruneOpenRows,
    resultLine, runListUnread, scheduleNames, starterLabel,
  } from './autopilot.js';
  import { browsesOfRun } from './browser-view.js';
  import { KIND_WORDS, openChatHref, runBadge, sectionOf, taintBadge, when } from './background.js';
  import { startedBy } from './notifications.js';
  import {
    pauseSchedules, questionActions, questionState, runActions,
  } from './run-actions.js';
  import { chatHref } from './question-resume.js';
  import Jobs from './Jobs.svelte';
  import BrowserView from './BrowserView.svelte';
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
  let asks = $state();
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
  const runs = $derived(autopilotView(body, asks, notices, boardOn));

  let outcome = $state('All');
  let schedule = $state('');
  let query = $state('');
  const names = $derived(scheduleNames(runs.finished));
  const history = $derived(finishedView(runs.finished, { outcome, schedule, query, expanded }));
  const openRows = new SvelteSet();
  $effect(() => {
    // A failed poll says nothing about which runs have left the feed.
    if (!body || !Object.keys(body).length) return;
    const finished = runs.finished;
    untrack(() => pruneOpenRows(openRows, finished));
  });

  function clearFilters() {
    outcome = 'All';
    schedule = query = '';
  }

  const replies = $state(questionState());
  $effect(() => actions.attach());
  const actions = questionActions(replies, {
    load: async () => { await refreshAsks(); reload(); },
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

  // The browses behind the runs. A read that fails keeps the last: a card
  // without its browser says nothing untrue, and the next poll asks again.
  let browses = $state([]);
  async function readBrowses() {
    try {
      const res = await fetch('/api/browser-runs');
      if (res.ok) browses = (await res.json()).rows ?? [];
    } catch { /* the next poll */ }
  }
  // A browse is over in a minute or two, so a run under way is followed more
  // closely than the feed.
  const browsing = $derived(runs.running.length > 0 || browses.some((b) => b.running));
  $effect(() => {
    if (!browsing || !runsView) return;
    const timer = setInterval(() => {
      if (document.visibilityState === 'visible') readBrowses();
    }, 4000);
    return () => clearInterval(timer);
  });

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
  async function refreshAsks() {
    const mine = ++request;
    try {
      const next = await readAsks();
      if (request !== mine) return;
      if (!next.gaps.includes('questions')) actions.reconcile(questionsOf(next));
      asks = next;
    } catch {
      if (request === mine) asks = null;
    }
  }

  // Keep the detached child’s six five-second polls.
  const resuming = $derived(Object.keys(replies.resuming).length > 0);
  $effect(() => {
    if (!resuming) return;
    const timer = setInterval(async () => {
      if (document.visibilityState !== 'visible') return;
      await refreshAsks();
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
      if (!definitions) readBrowses();
      first = false;
      if (!definitions && !resuming) refreshAsks();
    };
    untrack(refresh);
    const timer = setInterval(refresh, definitions ? 30_000 : 15_000);
    document.addEventListener('visibilitychange', refresh);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', refresh);
    };
  });

  const sections = $derived([
    ['Needs you', runs.checks],
    ['Running', runs.running],
    ['Waiting', runs.waits],
    ['Finished', runs.finished],
  ]);
  const target = $derived.by(() => {
    if (!runsView || !sub) return null;
    if (!['session','run'].includes(sub)) return sub;
    const field = sub === 'session' ? 'session' : 'run_id';
    const match = sections.flatMap(([,rows]) => rows).find(r => r[field] && encodeURIComponent(r[field]) === item);
    return encodeURIComponent(match?.key ?? item);
  });
  const fallback = $derived(openChatHref(notices?.items?.find((n) => encodeURIComponent(n.id) === target)));
  const askTarget = $derived(target && [...runs.targets].find(([key]) => encodeURIComponent(key) === target)?.[1]);
  const destination = $derived(askTarget ? 'Needs you' : target && sections.find(([, rows]) => rows.some((r) => encodeURIComponent(r.key) === target))?.[0]);

  const newBellTarget = bellTargetTracker();
  $effect(() => {
    if (body === null || asks === undefined || !newBellTarget(target, destination)) return;
    const id = askTarget ? `ask-${encodeURIComponent(askTarget)}` : `run-${target}`;
    if (destination === 'Finished') {
      expanded = true;
      untrack(() => {
        const containsTarget = r => encodeURIComponent(r.key) === target;
        const findGroup = () => history.groups.find(g => g.rows.some(containsTarget));
        let group = findGroup();
        if (!group) {
          clearFilters();
          group = findGroup();
        }
        if (group && !containsTarget(group.rows[0])) openRows.add(group.key);
      });
    }
    tick().then(() => document.getElementById(id)?.scrollIntoView({ block: 'center' }));
  });

  const feedback = $state({});
  const controls = runActions(feedback, {
    markRead: id => markRead(id),
    navigate: route => navigate(route),
    reload,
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
  {:else if body === null || asks === undefined}
    <p>Reading the runs…</p>
  {:else}
    <section aria-label="Needs you">
      {@render heading('Needs you', runs.count)}
      <p class="lead">{runs.lead}</p>
      {@render warnings()}
      {#each runs.groups as group (group.key)}
        <div class="card asks">
          {#if group.task}
            <h3>Task</h3>
            <div class="task-name"><bdi>{group.name ?? group.task}</bdi></div>
          {/if}
          {#each group.rows as ask (askKey(ask))}
            <article tabindex="-1" class:targeted={askTarget === askKey(ask)} id={'ask-' + encodeURIComponent(askKey(ask))}>
              <AskRow {ask} {actions} {now} refresh={refreshAsks} />
            </article>
          {/each}
        </div>
      {/each}
      {#if runs.checks.length}
        <h3>Runs to check</h3>
        {@render cards(runs.checks)}
      {/if}
    </section>
    {#if runs.running.length}
      <section aria-label="Running">
        {@render heading('Running', runs.running.length)}
        {@render cards(runs.running)}
      </section>
    {/if}
    {#if runs.waits.length}
      <section aria-label="Waiting">
        {@render heading('Waiting', runs.waits.length)}
        {@render cards(runs.waits)}
      </section>
    {/if}

    <section class="finished" aria-label="Finished">
      {@render heading('Finished', history.count)}
      {#if runs.finished.length || history.active}
        <div class="controls">
          <div class="layouts" role="group" aria-label="Outcome">
            {#each ['All', 'Problems', 'Done'] as label}
              <button class:on={outcome === label} aria-pressed={outcome === label} onclick={() => outcome = label}>{label}</button>
            {/each}
          </div>
          <select aria-label="Filter by schedule" bind:value={schedule}>
            <option value="">All schedules</option>
            {#each names as name}<option value={name}>{name}</option>{/each}
            {#if schedule && !names.includes(schedule)}<option value={schedule}>{schedule}</option>{/if}
          </select>
          <input class="search" type="search" aria-label="Search schedule and task names" placeholder="Search run names" bind:value={query} />
        </div>
      {/if}
      {#if !history.count}
        {#if history.active}
          <p>No finished runs match. <button onclick={clearFilters}>Clear filters</button></p>
        {:else}
          <p>{runs.gaps.length ? 'No finished runs in the available records.' : 'No finished runs yet.'}</p>
        {/if}
      {/if}
      <div class="rows">
        {#each history.groups as group (group.key)}
          {#each openRows.has(group.key) ? group.rows : group.rows.slice(0, 1) as row, i (row.key)}
            {@const key = i ? row.key : group.key}
            {@const open = openRows.has(key)}
            {@const badge = runBadge(row)}
            {@const earlier = !i && group.worst && group.worst !== row}
            {@const taint = taintBadge(row)}
            {@const href = openChatHref(row)}
            {@const stamp = row.finished_at ? 'ended ' + when(row.finished_at, now) : row.started_at ? 'started ' + when(row.started_at, now) : 'no time recorded'}
            {@const status = feedback[row.key]}
            <article class="row" class:child={i > 0} class:targeted={target === encodeURIComponent(row.key)}
              tabindex="-1" id={`run-${encodeURIComponent(row.key)}`}>
              <button class="summary" aria-expanded={open} onclick={() => open ? openRows.delete(key) : openRows.add(key)}>
                <span class="identity">
                  <span aria-hidden="true">{open ? '▾' : '▸'}</span>
                  <span class="name">{finishedTitle(row)}</span>
                  {#if !i && group.rows.length > 1}<span class="count">{group.rows.length} runs</span>{/if}
                </span>
                {#if earlier}
                  <span class="chip broke prior">earlier {runBadge(group.worst).word}</span>
                {/if}
                <span class="chip {badge.cls}">{badge.word}</span>
                <span class="chip starter" title={startedBy(row.started_by)}>{starterLabel(row.started_by)}</span>
                {#if taint}
                  {@const label = taint === 'outside' ? 'outside content' : 'taint unknown'}
                  <span class="chip taint" class:broke={taint === 'outside'} role="img" title={label} aria-label={label}>
                    <span aria-hidden="true">{taint === 'outside' ? '⚠' : '?'}</span><span>{label}</span>
                  </span>
                {/if}
              </button>
              <div class="result">
                <span class="sentence">{resultLine(row)}</span>
                <span class="when">{stamp}</span>
              </div>
              <div class="actions">
                {#if threadHref(row.mail_thread)}<a href={threadHref(row.mail_thread)}>Open thread</a>{/if}
                {#if href}<button class="open" onclick={() => { controls.seen(row); navigate(href.slice(1)); }}>Open</button>{/if}
                {#if row.kind === 'trigger'}
                  <button disabled={status?.busy || status?.requested === 'run'} onclick={() => controls.act(row, 'run')}>Run again</button>
                {/if}
                {#if row.conclusion === 'needs-you' && !row.question}
                  <button disabled={status?.busy} onclick={() => controls.act(row, 'drafts')}>Drafts</button>
                {/if}
                {#if row.notice?.read === false || row.result?.unread}
                  <button onclick={() => controls.seen(row)}>Mark read</button>
                {/if}
              </div>
              {#if status?.note}<p role="status">{status.note}</p>{/if}
              {#if status?.error}<p class="warn" role="alert">{status.error}</p>{/if}
              {#if open}
                <div class="detail">
                  <p><strong>{finishedTitle(row)}</strong> · {KIND_WORDS[row.kind] ?? 'run'} · {startedBy(row.started_by)} · {stamp}</p>
                  <p><span class="chip {badge.cls}">{badge.word}</span> {resultLine(row)}</p>
                  {#if taint === 'outside'}<p class="warn">This run read outside content.</p>
                  {:else if taint === 'unknown'}<p>Taint unknown.</p>{/if}
                  {#if row.kind === 'follow_up' && row.name}<p class="source">Follow-up proposed by mecha · {row.name}</p>{/if}
                  {#if row.ask_briefing}<p class="briefing">{row.ask_briefing}</p>{/if}
                  {#if row.mail_title}<p class="source">Mail title · {row.mail_title}</p>{/if}
                  {#each browsesOfRun(browses, row.session) as run (run.id)}
                    <BrowserView {run} ended={readBrowses} />
                  {/each}
                </div>
              {/if}
            </article>
          {/each}
        {/each}
      </div>
      {#if history.older}
        <button class="more" aria-expanded={expanded} onclick={() => (expanded = !expanded)}>
          {expanded ? 'Hide' : 'Show'} {history.older} older {history.older === 1 ? 'run' : 'runs'}
        </button>
      {/if}
    </section>
  {/if}
</main>

{#snippet heading(name, count)}
  <h2>{name} <span>{runs.gaps.length ? (count ? `${count}+` : '—') : count}</span></h2>
{/snippet}

{#snippet warnings()}
  {#each runs.gaps as gap}<p class="warn">{gap}</p>{/each}
  {#if !boardOn}<p>The task board is off. Task names and dates may be missing.</p>{/if}
  {#if target && !destination}
    <p class="warn">This alert’s run is outside the available list.
      {#if fallback}<button onclick={() => navigate(fallback.slice(1))}>Open chat</button>{/if}
    </p>
  {/if}
  {#if error}<p class="warn" role="alert">{error}</p>{/if}
  {#each replies.continued as c (c.id)}
    <p role="status">Your answer continues in the chat. <button onclick={() => navigate(chatHref(c.session).slice(1))}>Open chat</button></p>
  {/each}
{/snippet}

{#snippet cards(rows)}
  {#each rows as row (row.key)}
    <RunCard {row} {actions} {now} {controls} {navigate} status={feedback[row.key]} targeted={target === encodeURIComponent(row.key)} browses={browsesOfRun(browses, row.session)} browseEnded={readBrowses} />
  {/each}
{/snippet}

<style>
  .briefing { white-space: pre-wrap; overflow-wrap: anywhere; }
  .asks { padding: 12px 14px; overflow-wrap: anywhere; }
  .asks article + article { margin-top: 14px; padding-top: 14px; border-top: 1px solid var(--accent-900); }
  .asks article:focus, .asks article.targeted { outline: 1px solid var(--accent-400); outline-offset: 5px; }
  h3 { font-size: 14px; margin: 6px 0; }
  .task-name { margin-bottom: 10px; }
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
  .finished { container-type: inline-size; }
  .controls, .layouts, .summary, .identity, .result, .actions { display: flex; align-items: center; gap: 6px; min-width: 0; }
  .controls { flex-wrap: wrap; }
  .layouts { gap: 0; }
  .finished button, select, .search { min-height: 44px; min-width: 44px; }
  .layouts button { border-radius: 0; padding: 6px 10px; }
  .layouts button:first-child { border-radius: var(--radius) 0 0 var(--radius); }
  .layouts button:last-child { border-radius: 0 var(--radius) var(--radius) 0; }
  select, .search { font: 13px var(--sans); background: var(--bg); color: var(--text); border: 1px solid var(--accent-700); border-radius: var(--radius-chip); padding: 0 10px; }
  select { flex: 0 1 180px; color: var(--text-muted); cursor: pointer; }
  .search { flex: 1 1 170px; }
  .row { display: grid; grid-template-columns: minmax(0, auto) minmax(130px, 1fr) auto; align-items: center; gap: 0 10px; padding: 4px 0; border-bottom: 1px solid var(--accent-900); }
  .row.child { border-left: 2px solid var(--accent-700); padding-left: 10px; background: var(--bg); }
  .row.targeted, .row:focus { outline: 1px solid var(--accent-400); }
  .summary { padding: 0; border: none; border-radius: var(--radius-chip); white-space: nowrap; text-align: left; }
  .identity { flex-grow: 1; }
  .name, .sentence, .when { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .when { flex-shrink: 0; max-width: 100%; }
  .name { color: var(--text); font-weight: 500; max-width: 16ch; margin-right: auto; }
  .count, .when { font: 10.5px var(--mono); color: var(--text-muted); white-space: nowrap; }
  .result { justify-content: space-between; color: var(--text-muted); font-size: 12.5px; }
  .chip { padding: 2px 5px; }
  .taint span:first-child { display: none; }
  .ready { color: var(--text); border-color: var(--accent-700); }
  .needs { color: var(--accent-400); }
  .broke { color: var(--hazard); border-color: var(--hazard); }
  .actions { gap: 4px; }
  .actions button { padding: 4px 8px; border-radius: var(--radius-chip); border-color: var(--accent-700); color: var(--text); font: 11px var(--mono); white-space: nowrap; }
  .actions .open { color: var(--accent-400); border-color: var(--accent-400); }
  .actions button:disabled { opacity: .5; cursor: default; }
  .detail, .row > p { grid-column: 1 / -1; padding: 4px 12px 10px; }
  .detail strong { color: var(--text); font-weight: 500; }
  .detail p + p { margin-top: 6px; }
  .source { border-left: 2px solid var(--accent-700); padding-left: 8px; }

  @container (max-width: 800px) {
    .row { grid-template-columns: minmax(0, 1fr) auto; padding: 0 0 6px; }
    .summary { grid-column: 1 / -1; }
    .name { max-width: none; }
    .actions button { padding: 4px 6px; }
  }
  @container (max-width: 520px) {
    .layouts { flex: 1 1 100%; }
    .layouts button { flex: 1; }
    select, .search { flex: 1 1 0; }
    .search { font-size: 16px; }
    .summary, .identity { gap: 4px; }
    .summary:has(.prior) { flex-wrap: wrap; padding: 4px 0; }
    .summary:has(.prior) .identity { flex-basis: 100%; }
    .chip { padding: 2px 4px; }
    .summary .chip { white-space: normal; text-align: center; }
    .starter { max-width: 11ch; }
    .taint span:first-child { display: inline; }
    .taint span:last-child { display: none; }
    .actions { gap: 2px; }
    .actions button { padding: 4px; }
    .result { gap: 4px; }
  }
  @container (max-width: 405px) {
    .row { column-gap: 6px; }
    .row:has(.actions button:nth-child(3)) .result { flex-direction: column; align-items: start; }
    .sentence { max-width: 100%; }
    .actions button { white-space: normal; max-width: 50px; }
    .when { font-size: 10px; }
  }
</style>
