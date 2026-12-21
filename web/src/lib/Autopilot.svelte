<script>
  import { tick, untrack } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import { apiFetch as fetch } from './api.js';
  import { features } from './features.svelte.js';
  import { isShown } from './features.js';
  import { runVerb } from './keymap.js';
  import {
    alertsClosedWith, emptyLine, finishedTitle, finishedView, hasMoreUnread,
    resultLine, runListUnread, runsOf, scheduleNames, starterLabel,
  } from './autopilot.js';
  import { KIND_WORDS, openChatHref, runBadge, taintBadge, when } from './background.js';
  import { startedBy } from './notifications.js';
  import {
    draftRoute, markResultRead, pauseSchedules, questionActions, questionState, readQuestions, scheduleAction,
  } from './run-actions.js';
  import { chatHref } from './question-resume.js';
  import Jobs from './Jobs.svelte';
  import RunCard from './RunCard.svelte';

  let { sub, navigate, listing, markRead } = $props();
  const schedules = $derived(sub === 'schedules');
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
    if (schedules || !hasMoreUnread(listing)) return;
    const ctl = new AbortController();
    fetch('/api/notifications?limit=200', { signal: ctl.signal })
      .then((res) => res.ok ? res.json() : null)
      .then((next) => { if (!ctl.signal.aborted && next?.items) longer = next; })
      .catch(() => {}); // The short list already says it is partial.
    return () => ctl.abort();
  });
  const notices = $derived(longer ?? listing);
  const runs = $derived(runsOf(body, questions, notices, boardOn));
  const quietLine = $derived(emptyLine(runs));
  let outcome = $state('All');
  let schedule = $state('');
  let query = $state('');
  const names = $derived(scheduleNames(runs.finished));
  const history = $derived(finishedView(runs.finished, { outcome, schedule, query, expanded }));
  const openRows = new SvelteSet();

  function clearFilters() {
    outcome = 'All';
    schedule = query = '';
  }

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
    const definitions = sub === 'schedules';
    const refresh = () => {
      if (document.visibilityState !== 'visible') return;
      reload();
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

  const target = $derived(schedules || !sub ? null : sub);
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
    if (destination === 'Finished') {
      expanded = true;
      // Only a new destination should override the owner's filters or folds.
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

  // Finished rows can move between groups on a poll. Keep action feedback
  // with the individual attempt, including while its group is folded.
  const feedback = $state({});
  function seenAlert(row) {
    if (row.notice?.read === false) markRead(row.notice.id);
  }

  function seen(row) {
    seenAlert(row);
    if (row.result?.unread) {
      markResultRead(row.result.id).then(reload).catch(() => {
        feedback[row.key] ??= {};
        feedback[row.key].error = 'Could not mark this result read.';
      });
    }
  }

  async function act(row, action) {
    if (feedback[row.key]?.busy) return;
    feedback[row.key] = { busy: true };
    const status = feedback[row.key];
    try {
      if (action === 'drafts') {
        const route = await draftRoute(row);
        seenAlert(row);
        if (route === 'drafts') status.note = 'No draft from this run is waiting. Open the run to see what it asked.';
        else navigate(route);
      } else {
        await scheduleAction(row, 'run');
        status.note = 'Requested another run.';
        seenAlert(row);
        await reload();
      }
    } catch {
      status.error = action === 'drafts' ? 'Could not find the draft. Check Drafts.' :
        'Could not start another run. Check the schedule in Schedules.';
    } finally {
      status.busy = false;
    }
  }

  function onKey(e) {
    if (schedules || document.querySelector('.bell[aria-expanded=true]')) return;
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
  <button class:on={!schedules} aria-pressed={!schedules} onclick={() => navigate('autopilot')}>Runs</button>
  <button class:on={schedules} aria-pressed={schedules} onclick={() => navigate('autopilot/schedules')}>Schedules</button>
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
    <Jobs autopilot paused={!!pause} triggers={body?.triggers} {navigate} />
  {:else if body === null || questions === undefined}
    <p>Reading the runs…</p>
  {:else}
    {#if runs.needs.length}
      <section aria-label="Needs you">
        {@render heading('Needs you', runs.needs.length)}
        <p class="lead">{runs.lead}</p>
        {@render warnings()}
        {@render cards(runs.needs)}
      </section>
    {:else}
      {@render warnings()}
    {/if}
    {#if quietLine}<p class="quiet">{quietLine}</p>{/if}
    {#if runs.running.length}
      <section aria-label="Running">
        {@render heading('Running', runs.running.length)}
        {@render cards(runs.running)}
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
                <span aria-hidden="true">{open ? '▾' : '▸'}</span>
                <span class="name">{finishedTitle(row)}</span>
                {#if !i && group.rows.length > 1}<span class="count">{group.rows.length} runs</span>{/if}
                {#if earlier}
                  <span class="chip broke prior">earlier {runBadge(group.worst).word}</span>
                {/if}
                <span class="chip {badge.cls}" class:latest={earlier}>{badge.word}</span>
                <span class="chip starter" title={startedBy(row.started_by)}>{starterLabel(row.started_by)}</span>
                {#if taint === 'outside'}
                  <span class="chip broke taint"><span aria-hidden="true">⚠</span><span>outside content</span></span>
                {:else if taint === 'unknown'}
                  <span class="chip taint"><span aria-hidden="true">?</span><span>taint unknown</span></span>
                {/if}
              </button>
              <div class="result">
                <span class="sentence">{resultLine(row)}</span>
                <span class="when">{stamp}</span>
              </div>
              <div class="actions">
                {#if href}<button class="open" onclick={() => { seen(row); navigate(href.slice(1)); }}>Open</button>{/if}
                {#if row.kind === 'trigger'}
                  <button disabled={status?.busy || !!status?.note} onclick={() => act(row, 'run')}>Run again</button>
                {/if}
                {#if row.conclusion === 'needs-you' && !row.question}
                  <button disabled={status?.busy} onclick={() => act(row, 'drafts')}>Drafts</button>
                {/if}
                {#if row.notice?.read === false || row.result?.unread}
                  <button onclick={() => seen(row)}>Mark read</button>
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
                  {#if row.mail_title}<p class="source">Mail title · {row.mail_title}</p>{/if}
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
{/snippet}

{#snippet cards(rows)}
  {#each rows as row (row.key)}
    <RunCard {row} {actions} {now} {reload} {navigate} {markRead} targeted={target === encodeURIComponent(row.key)} />
  {/each}
{/snippet}

<style>
  header { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; padding: 14px var(--gutter-gear) 12px var(--gutter); border-bottom: 1px solid var(--accent-900); }
  h1 { font-size: 17px; font-weight: 600; margin: 0 6px 0 0; }
  button { background: none; border: 1px solid var(--accent-900); color: var(--text-muted); border-radius: 999px; padding: 6px 12px; font: inherit; font-size: 13px; min-height: 40px; cursor: pointer; }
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
  .quiet { margin-bottom: 14px; }
  .finished { container-type: inline-size; }
  .controls, .layouts, .summary, .result, .actions { display: flex; align-items: center; gap: 6px; min-width: 0; }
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
    .summary { gap: 4px; }
    .chip { padding: 2px 4px; }
    .latest { display: none; }
    .prior, .starter { white-space: normal; text-align: center; }
    .prior { max-width: 12ch; }
    .starter { max-width: 11ch; }
    .taint span:first-child { display: inline; }
    .taint span:last-child { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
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
