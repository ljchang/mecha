<script>
  import { threadHref } from './work-brief.js';
  import { KIND_WORDS, openChatHref, runBadge, taintBadge, when } from './background.js';
  import { resultLine, runTitle } from './autopilot.js';
  import BrowserView from './BrowserView.svelte';
  import RunQuestion from './RunQuestion.svelte';

  let { row, now, actions, controls, status, navigate, targeted = false, browses = [], browseEnded } = $props();
  const badge = $derived(runBadge(row));
  const taint = $derived(taintBadge(row));
  const href = $derived(openChatHref(row));
  const live = $derived(row.state === 'running');
  const unread = $derived(row.notice?.read === false || row.result?.unread);
  const at = $derived(row.questions[0]?.asked_at ?? row.finished_at ?? row.started_at);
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
  <h3>{row.mail_title ?? runTitle(row)}</h3>
  {#if row.mail_title}<p class="when">{row.name}</p>{/if}
  <p>{resultLine(row)}</p>
  <p class="when">{at ? `${row.questions[0]?.asked_at ? 'asked' : row.finished_at ? 'ended' : 'started'} ${when(at, now)}` : live ? 'start time unknown' : 'no time recorded'}</p>
  {#each row.questions as q (q.id)}
    <RunQuestion {q} {actions} more={row.questions.length} onRun />
  {/each}
  {#each browses as run (run.id)}
    <BrowserView {run} ended={browseEnded} />
  {/each}
  <div class="actions">
    {#if threadHref(row.mail_thread)}<a href={threadHref(row.mail_thread)}>Open thread</a>{/if}
    {#if href}<button class="open" onclick={() => { controls.seen(row); navigate(href.slice(1)); }}>Open</button>{/if}
    {#if live && (row.kind === 'trigger' || row.task)}
      <button disabled={status?.busy || status?.requested === 'stop'} onclick={() => controls.act(row, 'stop')}>Stop</button>
    {:else if !live && row.kind === 'trigger'}
      <button disabled={status?.busy || status?.requested === 'run'} onclick={() => controls.act(row, 'run')}>Run again</button>
    {/if}
    {#if row.conclusion === 'needs-you' && !row.question && !row.questions.length}
      <button disabled={status?.busy} onclick={() => controls.act(row, 'drafts')}>Drafts</button>
    {/if}
    {#if unread && !row.questions.length}<button onclick={() => controls.seen(row)}>Mark read</button>{/if}
  </div>
  {#if status?.note}<p role="status">{status.note}</p>{/if}
  {#if status?.error}<p class="broke" role="alert">{status.error}</p>{/if}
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
  button:disabled { opacity: 0.5; cursor: default; }
  .agent { color: var(--accent-400); border-color: var(--accent-700); }
  .needs, .open { color: var(--accent-400); border-color: var(--accent-400); }
  .broke { color: var(--hazard); border-color: var(--hazard); }
  .ready { color: var(--text); border-color: var(--accent-700); }
</style>
