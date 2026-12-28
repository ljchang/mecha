<script>
  import { threadHref } from './work-brief.js';
  import { KIND_WORDS, openChatHref, runBadge, taintBadge, when } from './background.js';
  import { resultLine, finishedTitle, starterLabel } from './autopilot.js';
  import { startedBy } from './notifications.js';
  import { openTaskCard } from './question-resume.js';
  import { draftLine, earlierLine, pendingDraft } from './results.js';
  import BrowserView from './BrowserView.svelte';
  import ChatProse from './ChatProse.svelte';

  let { row, now, controls, status, navigate, targeted, browses = [], browseEnded,
    task, group, child, open, toggle, result: c, hold, held } = $props();
  const project = $derived(row.kind === 'trigger' ? row.project : task?.project);
  const badge = $derived(runBadge(row));
  // Show the stronger warning if the two reads disagree.
  const taint = $derived(row.taint?.untrusted || c?.taint?.untrusted ? 'outside' : taintBadge(row) ?? (c && taintBadge(c)));
  const href = $derived(openChatHref(row));
  const live = $derived(row.state === 'running');
  const unread = $derived(row.notice?.read === false || row.result?.unread);
  const at = $derived(row.questions[0]?.asked_at ?? row.finished_at ?? row.started_at);
</script>

<article class:targeted class:child tabindex="-1" id={'run-' + encodeURIComponent(row.key)}>
  <button class="summary" aria-expanded={open} onclick={toggle}>
    <span class="dot {badge.cls}"></span>
    <span class="title"><bdi>{finishedTitle(row)}</bdi>
      {#if group?.rows.length > 1}{' · '}{group.rows.length} runs{/if}
      {#if group?.worst && group.worst !== row}<span class="broke">{' · '}earlier {runBadge(group.worst).word}</span>{/if}
    </span>
    <span class="when">{live ? 'now' : at ? new Date(at).toLocaleTimeString([], {hour: 'numeric', minute: '2-digit'}) : ''}</span>
    <span class="line {badge.cls}">{resultLine(row)}{#if row.started_by === 'manager'} · {starterLabel(row.started_by)}{/if}{#if project}{' · '}<bdi>{project}</bdi>{/if}</span>
    {#if unread || taint || group?.rows.some(r => r.result?.unread)}
      <span class="flags">
        {#if unread}Unread{:else if group?.rows.some(r => r.result?.unread)}Earlier unread{/if}
        {#if taint}<span class:broke={taint === 'outside'} title={taint === 'outside' ? 'This run read outside content.' : 'This run’s taint was not recorded.'}>{taint === 'outside' ? 'outside content' : 'taint unknown'}</span>{/if}
      </span>
    {/if}
  </button>
  {#if open}
    <div class="detail">
      <p>{KIND_WORDS[row.kind] ?? 'run'} · {badge.word} · <span title={startedBy(row.started_by)}>{starterLabel(row.started_by)}</span> · {at ? when(at, now) : 'no time recorded'}</p>
      {#if row.kind === 'follow_up' && row.name}<p>Follow-up proposed by mecha · <bdi>{row.name}</bdi></p>{/if}
      {#if row.mail_title}<p>Mail title · <bdi>{row.mail_title}</bdi></p>{/if}
      {#if c}
        {@const earlier = earlierLine(c)}
        {#if c.detail}<p class:broke={c.state === 'failed'}>{c.detail}</p>{/if}
        {#if c.answer}
          <div class="answer"><ChatProse text={c.answer} actions="mecha" hidePictureRefs download /></div>
          {#if c.answer_cut}<p class="note">the answer is longer than this. The rest is in its chat.</p>{/if}
        {:else if c.kind === 'follow_up'}
          <p>its answer is in the chat it was proposed in.</p>
        {:else if c.resumed}
          <p>it asked you a question and went on as your turn in its chat. The answer and any drafts are there.</p>
        {:else if c.state !== 'failed' && !c.ask_briefing}
          <p class="note">no answer could be read from this run's transcript.</p>
        {/if}
        {#if c.ask_briefing}<div class="briefing">{c.ask_briefing}</div>{/if}
        {#if c.drafts_error}
          <p class="broke">its drafts could not be read: {c.drafts_error}</p>
        {/if}
        {#if c.drafts?.length}
          <div class="drafts">
            <span class="dlabel">drafts it staged</span>
            {#each c.drafts as d (d.id)}<span class="draft">{draftLine(d)}</span>{/each}
          </div>
        {/if}
        {#if earlier}<p class="note">{earlier}</p>{/if}
      {:else if row.ask_briefing}<div class="briefing">{row.ask_briefing}</div>{/if}
      {#each browses as run (run.id)}
        <BrowserView {run} ended={browseEnded} />
      {/each}
      <div class="actions">
        {#if task}<button onclick={() => openTaskCard(task.id)}>Open task</button>{/if}
        {#if threadHref(row.mail_thread)}<a href={threadHref(row.mail_thread)}>Open thread</a>{/if}
        {#if href}<button class="open" onclick={() => { controls.seen(row); navigate(href.slice(1)); }}>Open</button>{/if}
        {#if live && (row.kind === 'trigger' || row.task)}
          <button disabled={status?.busy || status?.requested === 'stop'} onclick={() => controls.act(row, 'stop')}>Stop</button>
        {:else if !live && row.kind === 'trigger'}
          <button disabled={status?.busy || status?.requested === 'run'} onclick={() => controls.act(row, 'run')}>Run again</button>
        {/if}
        {#if pendingDraft(c?.drafts)}
          <button onclick={() => navigate('drafts/' + encodeURIComponent(pendingDraft(c.drafts)))}>Drafts</button>
        {:else if row.conclusion === 'needs-you' && !row.question && !row.questions.length}
          <button disabled={status?.busy} onclick={() => controls.act(row, 'drafts')}>Drafts</button>
        {/if}
        {#if unread && !row.questions.length}
          <button disabled={held} onclick={() => row.result?.unread ? hold(row) : controls.seen(row)}>Mark read</button>
        {/if}
      </div>
    </div>
  {/if}
  {#if status?.note}<p role="status">{status.note}</p>{/if}
  {#if status?.error}<p class="broke" role="alert">{status.error}</p>{/if}
</article>

<style>
  article { overflow-wrap: anywhere; }
  :global(article) + article { border-top: 1px solid var(--accent-900); }
  article.targeted, article:focus { outline: 2px solid var(--accent-400); outline-offset: 2px; }
  .child { margin-left: 14px; }
  .detail { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; padding: 4px 0 14px; }
  .actions, .flags { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
  .summary { display: grid; grid-template-columns: auto minmax(0, 1fr) auto; align-items: center; gap: 4px 10px; width: 100%; border: none; padding: 12px 0; text-align: left; }
  .dot { width: 9px; height: 9px; border: 1px solid currentColor; border-radius: 50%; }
  .dot.broke, .dot.agent, .dot.needs { background: currentColor; }
  .title { font-size: 15px; font-weight: 500; }
  .line, .flags { grid-column: 2 / -1; color: var(--text-muted); }
  .flags, .when { color: var(--text-muted); font-size: 12px; }
  p { margin: 0; font-size: 13px; color: var(--text-muted); line-height: 1.5; }
  button, a { display: inline-flex; align-items: center; font: 13px/1.4 var(--sans); color: var(--text); background: none; border: 1px solid var(--accent-700); border-radius: var(--radius); min-height: 44px; padding: 8px 12px; cursor: pointer; }
  button:disabled { opacity: .5; cursor: default; }
  .agent, .needs, .open { color: var(--accent-400); }
  .broke { color: var(--hazard); }
  .briefing { white-space: pre-wrap; overflow-wrap: anywhere; font-size: 14px; }
  .answer { font-size: 14px; line-height: 1.55; border-left: 2px solid var(--accent-900); padding-left: 12px; overflow-wrap: anywhere; }
  .drafts { display: flex; flex-direction: column; gap: 3px; font-family: var(--mono); font-size: 11px; color: var(--text); }
  .dlabel { color: var(--text-muted); }
  .draft { overflow-wrap: anywhere; }
</style>
