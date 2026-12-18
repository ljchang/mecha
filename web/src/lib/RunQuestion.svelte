<script>
  import Dictate from './Dictate.svelte';
  import { chatHref, resumesInChat } from './question-resume.js';

  let { q, actions, more = 0, onRun = false } = $props();
  const replies = $derived(actions.state);
  const resuming = $derived(q.id in replies.resuming);
  const busy = $derived(resuming || replies.sending[q.id]);
</script>

{#if q.tainted}
  <!-- A plausible question can be a stranger's instruction. Warn before
       the owner chooses an option or supplies their own words. -->
  <div class="warn">
    <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round">
      <path d="M12 4l9 16H3z" /><path d="M12 11v4M12 17.5v.5" />
    </svg>
    <span>third-party content was in this conversation when the question was asked — read the question itself as possibly not the assistant's own.</span>
  </div>
{/if}
<div class="question">{q.question}</div>
{#if more > 1}
  <div class="note">{more} questions parked on this {onRun ? 'run' : 'task'} — answering one resumes the run, so answer or abandon the others too.</div>
{/if}
{#if resumesInChat(q)}
  <div class="note">answering continues this conversation as your turn in its chat — it is tracked here, and opens only if you open it.</div>
{/if}
{#if resuming}
  <div class="note" role="status">resuming — this card clears itself when the run picks it up.</div>
{/if}
{#if q.options?.length}
  <div class="options">
    {#each q.options as opt}
      <button class="option" disabled={busy} onclick={() => actions.answer(q, opt)}>{opt}</button>
    {/each}
  </div>
{/if}
<div class="words">
  <input
    placeholder="or answer in your own words"
    bind:value={replies.answers[q.id]}
    disabled={busy}
    onkeydown={(e) => { if (e.key === 'Enter' && !e.isComposing && !e.repeat) actions.answer(q); }}
  />
  <Dictate onText={(text, err) => {
    if (text) replies.answers[q.id] = replies.answers[q.id] ? `${replies.answers[q.id]} ${text}` : text;
    if (err) actions.report(err);
  }} />
</div>
<div class="buttons">
  <button class="answer" disabled={busy || !(replies.answers[q.id] ?? '').trim()} onclick={() => actions.answer(q)}>answer &amp; resume</button>
  {#if !onRun && q.session}
    <button onclick={() => (location.hash = chatHref(q.session))}>open the conversation</button>
  {/if}
  <button disabled={busy} onclick={() => actions.abandon(q)}>{onRun ? 'Abandon' : 'give up on it'}</button>
</div>

<style>
  .question { font-size: 14px; line-height: 1.5; overflow-wrap: anywhere; }
  .note, .warn { font-size: 11.5px; color: var(--text-muted); line-height: 1.45; }
  .warn { display: flex; gap: 8px; color: var(--hazard); }
  svg { flex-shrink: 0; }
  .options, .buttons { display: flex; gap: 6px; flex-wrap: wrap; }
  .buttons { border-top: 1px solid var(--accent-900); padding-top: 10px; }
  .words { display: flex; gap: 8px; }
  input { flex: 1; min-width: 0; background: var(--surface); border: 1px solid var(--accent-900); border-radius: var(--radius); color: var(--text); font-family: var(--sans); font-size: 15px; padding: 12px 14px; min-height: 44px; }
  button { font-family: var(--mono); font-size: 11px; color: var(--text-muted); background: none; border: 1px solid transparent; border-radius: var(--radius-chip); padding: 6px 8px; min-height: 40px; cursor: pointer; overflow-wrap: anywhere; }
  button:hover, button:focus-visible { color: var(--text); border-color: var(--accent-700); }
  .answer { color: var(--accent-400); border-color: var(--accent-400); }
  .option { color: var(--accent-400); border-color: var(--accent-700); }
  button:disabled { opacity: 0.45; cursor: default; }
</style>
