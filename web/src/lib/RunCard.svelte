<script>
  import { KIND_WORDS, openChatHref, runBadge, taintBadge, when } from './background.js';
  import { resultLine, runTitle, verdictChoices } from './autopilot.js';
  import { draftRoute, scheduleAction, stopTask, saveVerdict, markResultRead } from './run-actions.js';
  import { verdictStatus } from './results.js';
  import RunQuestion from './RunQuestion.svelte';

  let { row, now, actions, reload, navigate, markRead, targeted = false } = $props();
  const badge = $derived(runBadge(row));
  const taint = $derived(taintBadge(row));
  const href = $derived(openChatHref(row));
  const live = $derived(row.state === 'running');
  const choices = $derived(verdictChoices(row));
  const status = $derived(choices.length ? verdictStatus(row.result.verdict) : null);
  const unread = $derived(row.notice?.read === false || row.result?.unread);
  const at = $derived(row.questions[0]?.asked_at ?? row.finished_at ?? row.started_at);
  let busy = $state(false);
  let note = $state('');
  let error = $state('');

  function seenAlert() {
    if (row.notice?.read === false) markRead(row.notice.id);
  }

  function seen() {
    seenAlert();
    if (row.result?.unread) {
      markResultRead(row.result.id).then(reload).catch(() => {
        error = 'Could not mark this result read.';
      });
    }
  }

  async function judge(choice) {
    if (busy || choice.pressed) return;
    busy = true;
    error = '';
    try {
      await saveVerdict(row.result.id, choice.word);
      await reload();
    } catch {
      error = 'Could not save your verdict. Try again.';
    } finally {
      busy = false;
    }
  }

  async function act(action) {
    if (busy) return;
    busy = true;
    error = note = '';
    try {
      if (action === 'drafts') {
        const route = await draftRoute(row);
        seenAlert();
        // No draft matched: the run may have ended on a question since
        // closed. Say so here; an empty list would say nothing.
        if (route === 'drafts') note = 'No draft from this run is waiting. Open the run to see what it asked.';
        else navigate(route);
        return;
      }
      if (row.kind === 'task') await stopTask(row.task);
      else await scheduleAction(row, action);
      note = action === 'run' ? 'Requested another run.' : 'Asked to stop at the next safe point.';
      seenAlert();
      await reload();
    } catch {
      // A child process can return prose from the run in its diagnostic.
      error = action === 'drafts' ? 'Could not find the draft. Check Drafts.' :
        action === 'stop' ? 'Could not stop this run. Check whether it is still running.' :
        'Could not start another run. Check the schedule in Schedules.';
    } finally {
      busy = false;
    }
  }
</script>

<article class="card" class:targeted tabindex="-1" id={`run-${encodeURIComponent(row.key)}`}>
  <div class="head">
    <span class="chip">{KIND_WORDS[row.kind] ?? 'run'}</span>
    <span class="chip {badge.cls}">{badge.word}</span>
    {#if taint === 'outside'}
      <span class="chip broke">outside content</span>
    {:else if taint === 'unknown'}
      <span class="chip">taint unknown</span>
    {/if}
  </div>
  <h3>{runTitle(row)}</h3>
  <p>{resultLine(row)}</p>
  <p class="when">{at ? `${row.questions[0]?.asked_at ? 'asked' : row.finished_at ? 'ended' : 'started'} ${when(at, now)}` : live ? 'start time unknown' : 'no time recorded'}</p>
  {#each row.questions as q (q.id)}
    <RunQuestion {q} {actions} more={row.questions.length} onRun />
  {/each}
  <div class="actions">
    {#if href}<button class="open" onclick={() => { seen(); navigate(href.slice(1)); }}>Open</button>{/if}
    {#if live && (row.kind === 'trigger' || row.task)}
      <button disabled={busy || !!note} onclick={() => act('stop')}>Stop</button>
    {:else if !live && row.kind === 'trigger'}
      <button disabled={busy || !!note} onclick={() => act('run')}>Run again</button>
    {/if}
    {#if row.conclusion === 'needs-you' && !row.question && !row.questions.length}
      <button disabled={busy} onclick={() => act('drafts')}>Drafts</button>
    {/if}
    {#if unread && !row.questions.length}<button onclick={seen}>Mark read</button>{/if}
    {#if status}<span class="when">{status}</span>{/if}
    {#each choices as choice (choice.word)}
      <button class="verdict" aria-pressed={choice.pressed} disabled={busy} onclick={() => judge(choice)}>{choice.label}</button>
    {/each}
  </div>
  {#if note}<p role="status">{note}</p>{/if}
  {#if error}<p class="broke" role="alert">{error}</p>{/if}
</article>

<style>
  article { display: flex; flex-direction: column; gap: 8px; padding: 13px 14px; overflow-wrap: anywhere; }
  article.targeted, article:focus { border-color: var(--accent-400); }
  .head, .actions { display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }
  .actions:empty { display: none; }
  h3 { font-size: 14px; margin: 0; font-weight: 500; line-height: 1.4; }
  p { margin: 0; font-size: 12.5px; color: var(--text-muted); line-height: 1.5; }
  .when { font-family: var(--mono); font-size: 10.5px; }
  button { font-family: var(--mono); font-size: 11px; color: var(--text); background: var(--surface); border: 1px solid var(--accent-700); border-radius: var(--radius-chip); min-height: 40px; padding: 8px 12px; cursor: pointer; }
  .verdict { padding: 5px 9px; min-height: 32px; }
  .verdict[aria-pressed="true"] { background: var(--accent-900); color: var(--accent-400); border-color: var(--accent-400); font-weight: 600; }
  button:disabled { opacity: 0.5; cursor: default; }
  .agent { color: var(--accent-400); border-color: var(--accent-700); }
  .needs, .open { color: var(--accent-400); border-color: var(--accent-400); }
  .broke { color: var(--hazard); border-color: var(--hazard); }
  .ready { color: var(--text); border-color: var(--accent-700); }
</style>
