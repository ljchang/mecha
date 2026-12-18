<script>
  import { untrack } from 'svelte';
  import { apiFetch as fetch } from './api.js';
  import { scheduleAction } from './run-actions.js';
  import { lastOutcome } from './autopilot.js';
  import { openChatHref, when } from './background.js';
  import { atIn, nextWords, OUTSIDE_WORDS, permissionWords, proposedChip, proposedWords, readoutLine, scheduleWords } from './jobs.js';
  import { takeJobDraft } from './job-handoff.js';
  import JobForm from './JobForm.svelte';
  // Tasks → Jobs → Scheduled (`#jobs`): what is set up to run on its own
  // (ASSISTANT-FOLLOW-THROUGH-DESIGN.md §Jobs from the web, step 2, J4).
  //
  // Each job is a trigger file; this page lists them with when each runs
  // next, how its last run went, and what you made of its results (step
  // 1's verdicts, per job), and lets you make one, edit it, run it now,
  // pause it, stop a run, or delete it. What a run came back with is read
  // in Review → Results, never here: one door per act.
  //
  // `sub` is `new` when a link opens the form (`#jobs/new`).
  let { sub = null, navigate = () => {}, autopilot = false, triggers = null } = $props();
  const noun = $derived(autopilot ? 'schedule' : 'job');

  let body = $state(null);
  let error = $state('');
  let now = $state(Date.now());
  // null: the list; {job: null}: New job; {job}: editing that job. A New
  // job opened by a link takes the draft a chat left for it, if one did
  // (step 3: a reply's *Schedule*); the page's own button starts blank.
  let editing = $state(untrack(() => sub) === 'new' ? { job: null, draft: takeJobDraft() } : null);
  // A link to `#jobs/new` while the page is already open opens the form too.
  $effect(() => {
    if (sub === 'new') untrack(() => !editing && (editing = { job: null, draft: takeJobDraft() }));
  });
  let busy = $state('');
  let note = $state('');
  let failed = $state('');
  // The job whose Delete was tapped once: a second tap deletes. No browser
  // dialog — those freeze the page on a phone.
  let confirmDelete = $state('');

  async function load() {
    try {
      const r = await fetch('/api/jobs');
      if (!r.ok) throw new Error((await r.text()).trim() || `HTTP ${r.status}`);
      const b = await r.json();
      if (b.error) throw new Error(b.error);
      body = b;
      error = '';
    } catch (e) {
      error = String(e?.message ?? e);
    }
    now = Date.now();
  }

  $effect(() => {
    load();
    const seen = () => document.visibilityState === 'visible';
    // Not while the form is open: a reload under it would change nothing it
    // shows, and the save's version check is what guards an edit.
    const poll = setInterval(() => seen() && !editing && load(), 30_000);
    const onShow = () => seen() && !editing && load();
    document.addEventListener('visibilitychange', onShow);
    return () => {
      clearInterval(poll);
      document.removeEventListener('visibilitychange', onShow);
    };
  });

  async function act(job, path, extra = {}, done = '') {
    busy = job.name;
    failed = '';
    note = '';
    try {
      const b = await scheduleAction(job, path, extra);
      note = autopilot && path === 'run' ? `Requested a run of “${job.name}”.` :
        b?.note ? `“${job.name}”: ${b.note}` : done;
    } catch (e) {
      failed = `“${job.name}”: ${e?.message ?? e}`;
    }
    // The buttons come back only with the reloaded list: until then the
    // rows hold the versions from before this act, and a second tap would
    // be refused as an edit made since.
    await load();
    busy = '';
    confirmDelete = '';
  }

  // An armed Delete disarms after a few seconds: two taps means two
  // deliberate taps, not two taps a minute apart.
  let disarm = null;
  $effect(() => () => clearTimeout(disarm));

  function remove(job) {
    if (confirmDelete !== job.name) {
      confirmDelete = job.name;
      clearTimeout(disarm);
      disarm = setTimeout(() => confirmDelete === job.name && (confirmDelete = ''), 5000);
      return;
    }
    clearTimeout(disarm);
    act(job, 'delete', {}, `“${job.name}” deleted — its past runs stay in the record`);
  }

  function closeForm() {
    editing = null;
    if (sub === 'new') navigate('jobs');
  }

  async function saved(name) {
    note = `“${name}” saved.`;
    closeForm();
    await load();
  }

  const jobs = $derived(body?.jobs ?? []);
</script>

<div class="jobs" class:autopilot>
  <!-- The form waits for the list: it is seeded once, and New job takes
       its zone from `default_timezone`, so a form opened before the list
       answered would write UTC (review of #938). -->
  {#if editing && body}
    {#key editing.job?.name ?? '+new'}
      <JobForm {noun} job={editing.job} draft={editing.draft ?? null} defaultTimezone={body.default_timezone} onclose={closeForm} onsaved={saved} />
    {/key}
  {:else}
    <header>
      <p class="lede">Prompts mecha runs on a schedule, with nobody watching. {autopilot ? 'See what happened in Runs.' : 'What each one comes back with lands in Review → Results.'}</p>
      <button class="primary" disabled={!body} onclick={() => (editing = { job: null })}>New {noun}</button>
    </header>
  {/if}

  {#if error}<div class="err">the {noun}s could not be read: {error}</div>{/if}
  {#if body && body.scheduler === false}
    <!-- `mecha trigger add` says this after every add; the web form never
         printed it, so the page does. "next …" below is when each is due,
         not a promise anything will start it. -->
    <div class="err" role="alert">Nothing on this machine runs {autopilot ? 'schedules' : 'scheduled jobs'} yet, so these will not start on their own. Start the scheduler with <code>mecha trigger daemon</code> — <code>mecha trigger daemon --print-unit</code> prints a systemd unit for it.</div>
  {/if}
  {#if failed}<div class="err" role="alert">{failed}</div>{/if}
  {#if note}<div class="noteline" role="status">{note}</div>{/if}
  {#if body?.unreadable_runs}
    <div class="note">{body.unreadable_runs} run record{body.unreadable_runs === 1 ? '' : 's'} could not be read — a {noun}'s last run or its counts may be missing one.</div>
  {/if}
  {#if body?.unreadable_verdicts}
    <div class="note">{body.unreadable_verdicts} verdict{body.unreadable_verdicts === 1 ? '' : 's'} could not be read — a run counted as not judged may have been judged.</div>
  {/if}
  {#each body?.problems ?? [] as p}
    <div class="err">a {noun}'s file does not load, so it does not run: {p}</div>
  {/each}

  {#if body && !jobs.length && !editing}
    <div class="empty">
      No {autopilot ? 'schedules' : 'scheduled jobs'} yet. A {noun} is something you would ask mecha every morning, or every Friday — a briefing, replies drafted overnight, a sweep of what is overdue. <button class="link" onclick={() => (editing = { job: null })}>Make one</button>
    </div>
  {:else if body === null && !error}
    <div class="empty">reading the {noun}s…</div>
  {/if}

  {#if !editing}
    {#each jobs as j (j.name)}
      {@const readout = readoutLine(j.readout, body.readout_days)}
      <article class:paused={!j.enabled} class:live={j.running}>
        <div class="head">
          {#if j.running}<span class="chip agent">running</span>{:else if !j.enabled}<span class="chip">paused</span>{/if}
          {#if j.permission !== 'read_only'}<span class="chip broke" title={permissionWords(j.permission)}>{j.permission === 'allow' ? 'can write' : j.permission}</span>{/if}
          {#if j.proposed}<span class="chip" title={proposedWords(j.proposed, j.outside)}>{proposedChip(j.proposed, j.outside)}</span>{:else if j.outside}<span class="chip" title={OUTSIDE_WORDS}>read outside content</span>{/if}
          <span class="when">{scheduleWords(j.schedule)} · {j.timezone}</span>
        </div>
        <h3>{j.name}</h3>
        {#if j.description}<p>{j.description}</p>{/if}
        <p class="mono">
          {#if j.running}
            started {when(j.running.started_at, now)}{j.running.manual ? ' — run by hand' : ''}
            {#if autopilot} · {nextWords(j)}{/if}
          {:else}
            {nextWords(j)}
          {/if}
        </p>
        {#if j.running_unknown}<p class="hazard">could not tell whether it is running: {j.running_unknown}</p>{/if}
        {#if j.last && (!j.running || autopilot)}
          {@const outcome = autopilot ? lastOutcome(j, triggers) : j.last.status}
          <p class="mono" class:hazard={['failed', 'blocked', 'delivery failed', 'incomplete'].includes(outcome)}>
            last: {outcome} {when(j.last.at, now)}{j.last.manual ? ' (run by hand)' : ''} · {atIn(j.last.at, j.timezone)}
          </p>
          {#if j.last.status === 'failed' && j.last.detail}<p class="hazard">{j.last.detail}</p>{/if}
        {:else if !j.last && !j.running}
          <p class="mono">has not run yet</p>
        {/if}
        {#if readout}<p class="mono">{readout}</p>{/if}
        <div class="actions">
          {#if j.running}
            <button disabled={busy === j.name} onclick={() => act(j, 'stop')}>Stop</button>
            {#if openChatHref(j.running)}<button onclick={() => (location.hash = openChatHref(j.running))}>Watch</button>{/if}
          {:else}
            <button class="primary" disabled={busy === j.name} onclick={() => act(j, 'run')}>Run now</button>
          {/if}
          <button disabled={busy === j.name} onclick={() => act(j, 'enabled', { enabled: !j.enabled }, `“${j.name}” ${j.enabled ? 'paused' : 'back on its schedule'}.`)}>{j.enabled ? 'Pause' : 'Resume'}</button>
          <button onclick={() => (editing = { job: j })}>Edit</button>
          <!-- Always offered: the readout counts 30 days and Results holds the
               last seven, so a count is no promise of a card there. -->
          <button onclick={() => navigate(autopilot ? 'autopilot' : 'tasks/jobs')}>{autopilot ? 'Runs' : 'Results'}</button>
          {#if openChatHref(j.last) && !j.running}<button onclick={() => (location.hash = openChatHref(j.last))}>Last run’s chat</button>{/if}
          <span class="grow"></span>
          <button class="danger" class:armed={confirmDelete === j.name} disabled={busy === j.name || !!j.running} onclick={() => remove(j)}>{confirmDelete === j.name ? 'Tap again to delete' : 'Delete'}</button>
        </div>
      </article>
    {/each}
  {/if}
</div>

<style>
  .jobs { overflow-wrap: anywhere; display: flex; flex-direction: column; gap: 8px; }
  header { display: flex; gap: 12px; align-items: center; flex-wrap: wrap; margin-bottom: 4px; }
  .lede { flex: 1; min-width: 220px; margin: 0; font-size: 13px; color: var(--text-muted); line-height: 1.5; }
  article { background: var(--bg); border: 1px solid var(--accent-900); border-radius: var(--radius); padding: 13px 14px; display: flex; flex-direction: column; gap: 6px; }
  article.live { border-color: var(--accent-400); }
  article.paused h3 { color: var(--text-muted); }
  .head { display: flex; gap: 6px; flex-wrap: wrap; align-items: center; }
  .when { font-family: var(--mono); font-size: 10.5px; color: var(--text-muted); margin-left: auto; }
  h3 { font-size: 14px; margin: 0; font-weight: 500; line-height: 1.4; overflow-wrap: anywhere; }
  p { margin: 0; font-size: 12.5px; color: var(--text-muted); line-height: 1.5; overflow-wrap: anywhere; }
  p.mono { font-family: var(--mono); font-size: 11px; }
  .hazard { color: var(--hazard); }
  .actions { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; margin-top: 4px; }
  .grow { flex: 1; }
  button { font-family: var(--mono); font-size: 11px; color: var(--text); background: var(--surface); border: 1px solid var(--accent-700); border-radius: var(--radius-chip); min-height: 40px; padding: 8px 12px; cursor: pointer; }
  button.primary { color: var(--accent-400); border-color: var(--accent-400); }
  button.danger { color: var(--text-muted); border-color: var(--accent-900); }
  button.danger.armed { color: var(--hazard); border-color: var(--hazard); }
  button:disabled { opacity: 0.5; cursor: default; }
  button.link { background: none; border: none; color: var(--accent-400); padding: 0 2px; min-height: 0; font: inherit; text-decoration: underline; }
  .autopilot button.link { min-height: 40px; }
  .agent { color: var(--accent-400); border-color: var(--accent-700); }
  .chip.broke { color: var(--hazard); border-color: var(--hazard); }
  .note { font-family: var(--mono); font-size: 11px; color: var(--text-muted); line-height: 1.45; overflow-wrap: anywhere; }
  .noteline { font-size: 13px; color: var(--text); background: var(--surface); border: 1px solid var(--accent-700); border-radius: var(--radius); padding: 8px 12px; }
  .err { color: var(--hazard); font-size: 12.5px; line-height: 1.45; overflow-wrap: anywhere; }
  .empty { color: var(--text-muted); font-size: 14px; padding: 20px 0; text-align: center; line-height: 1.6; }
</style>
